//! The Context Compiler's first projection (I-060): the optional sections of
//! an agent's context, filled in priority order under one byte budget, with
//! a header that says what was left out and why.
//!
//! Pure: callers gather the sections; this decides what fits.

/// Bytes a token is taken to hold when a window is turned into bytes.
pub const BYTES_PER_TOKEN: u64 = 4;
/// The share of the model's window the optional sections may use, in percent.
pub const WINDOW_SHARE_PERCENT: u64 = 25;
/// The budget when the model's window is not declared.
pub const DEFAULT_BUDGET_BYTES: usize = 64 * 1024;
/// The least budget, whatever the window.
pub const MIN_BUDGET_BYTES: usize = 16 * 1024;

/// The byte budget for the optional sections of a model with a
/// `context_window` of that many tokens.
pub fn budget(context_window: Option<u64>) -> usize {
    let budget = context_window.map_or(DEFAULT_BUDGET_BYTES, |tokens| {
        let bytes = tokens
            .saturating_mul(BYTES_PER_TOKEN)
            .saturating_mul(WINDOW_SHARE_PERCENT)
            / 100;
        usize::try_from(bytes).unwrap_or(usize::MAX)
    });
    budget.max(MIN_BUDGET_BYTES)
}

/// What a section holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionBody {
    /// Kept whole or left out.
    Whole(String),
    /// A first (preamble) line, then items one per line, kept while whole
    /// lines fit.
    Lines(String),
    /// The section's source could not be read, for this reason.
    Unknown(String),
}

/// One optional section, in priority order among the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// How the header names it, as "project memory".
    pub name: &'static str,
    pub body: SectionBody,
    /// Lines its source adds to the header (`STALE: …`, `UNKNOWN: …`),
    /// kept whether or not the section fits.
    pub notes: Vec<String>,
}

/// What the compiler kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiled {
    /// The first message of the compiled context.
    pub header: String,
    /// Each section's kept content, in the order given; `None` when it was
    /// left out or unknown.
    pub kept: Vec<Option<String>>,
    /// Bytes the kept sections use.
    pub used: usize,
}

/// Fill `sections` (in priority order) into `budget` bytes, at
/// `world_version` when the world is kept.
pub fn compile(world_version: Option<u64>, budget: usize, sections: Vec<Section>) -> Compiled {
    let mut used = 0usize;
    let mut kept = Vec::with_capacity(sections.len());
    let mut notes = Vec::new();
    let given: Vec<&'static str> = sections.iter().map(|section| section.name).collect();
    for section in sections {
        let left = budget.saturating_sub(used);
        let source_notes = section.notes;
        match section.body {
            SectionBody::Unknown(reason) => {
                notes.push(format!("UNKNOWN: {} ({reason})", section.name));
                kept.push(None);
            }
            SectionBody::Whole(text) if text.is_empty() => kept.push(None),
            SectionBody::Whole(text) => {
                if text.len() <= left {
                    used += text.len();
                    kept.push(Some(text));
                } else {
                    notes.push(format!("Omitted: {} (budget)", section.name));
                    kept.push(None);
                }
            }
            SectionBody::Lines(text) => {
                let mut lines = text.lines();
                let Some(preamble) = lines.next() else {
                    kept.push(None);
                    notes.extend(source_notes);
                    continue;
                };
                let items: Vec<&str> = lines.collect();
                if items.is_empty() {
                    kept.push(None);
                    notes.extend(source_notes);
                    continue;
                }
                let mut content = preamble.to_owned();
                let mut taken = 0;
                for item in &items {
                    if content.len() + 1 + item.len() > left {
                        break;
                    }
                    content.push('\n');
                    content.push_str(item);
                    taken += 1;
                }
                if taken == 0 {
                    notes.push(format!(
                        "Omitted: {} ({}; budget)",
                        section.name,
                        count_lines(items.len())
                    ));
                    kept.push(None);
                } else {
                    if taken < items.len() {
                        notes.push(format!(
                            "Omitted: {} ({} of {}; budget)",
                            section.name,
                            items.len() - taken,
                            count_lines(items.len())
                        ));
                    }
                    used += content.len();
                    kept.push(Some(content));
                }
            }
        }
        notes.extend(source_notes);
    }
    let at = world_version.map_or_else(
        || "world unknown".to_owned(),
        |version| format!("world v{version}"),
    );
    let mut header = format!("Compiled context at {at}: {used} of {budget} bytes for hints");
    if !given.is_empty() {
        header.push_str(&format!(" ({})", given.join(", ")));
    }
    header.push('.');
    for note in notes {
        header.push('\n');
        header.push_str(&note);
    }
    Compiled { header, kept, used }
}

fn count_lines(count: usize) -> String {
    if count == 1 {
        "1 line".into()
    } else {
        format!("{count} lines")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(name: &'static str, text: &str) -> Section {
        Section {
            name,
            body: SectionBody::Whole(text.into()),
            notes: Vec::new(),
        }
    }

    fn lines(name: &'static str, text: &str) -> Section {
        Section {
            name,
            body: SectionBody::Lines(text.into()),
            notes: Vec::new(),
        }
    }

    #[test]
    fn the_budget_is_a_share_of_the_window_with_a_default_and_a_floor() {
        assert_eq!(budget(Some(200_000)), 200_000);
        assert_eq!(budget(None), DEFAULT_BUDGET_BYTES);
        assert_eq!(budget(Some(1_000)), MIN_BUDGET_BYTES);
    }

    #[test]
    fn sections_fill_in_order_whole_or_by_line_and_the_header_says_what_was_left_out() {
        let compiled = compile(
            Some(12),
            40,
            vec![
                whole("project instructions", "0123456789"),
                whole("code map", &"m".repeat(100)),
                lines("project memory", "Memory:\nitem one\nitem two\nitem three"),
                Section {
                    name: "recent events",
                    body: SectionBody::Unknown("the journal could not be read".into()),
                    notes: vec!["STALE: recent events (a note of its own)".into()],
                },
                lines("nothing", "Preamble only"),
                whole("empty", ""),
            ],
        );

        assert_eq!(compiled.kept[0].as_deref(), Some("0123456789"));
        assert_eq!(compiled.kept[1], None);
        assert_eq!(
            compiled.kept[2].as_deref(),
            Some("Memory:\nitem one\nitem two")
        );
        assert_eq!(compiled.kept[3], None);
        assert_eq!(compiled.used, 10 + "Memory:\nitem one\nitem two".len());
        let header: Vec<&str> = compiled.header.lines().collect();
        assert!(
            header[0].starts_with(&format!(
                "Compiled context at world v12: {} of 40 bytes",
                compiled.used
            )),
            "{header:?}"
        );
        assert_eq!(
            &header[1..],
            [
                "Omitted: code map (budget)",
                "Omitted: project memory (1 of 3 lines; budget)",
                "UNKNOWN: recent events (the journal could not be read)",
                "STALE: recent events (a note of its own)",
            ]
        );
    }

    #[test]
    fn a_list_with_no_line_that_fits_is_left_out_and_a_missing_world_is_said() {
        let compiled = compile(
            None,
            5,
            vec![lines("recent events", "Events:\nfirst event line")],
        );
        assert_eq!(compiled.kept, [None]);
        assert!(
            compiled
                .header
                .starts_with("Compiled context at world unknown: 0 of 5 bytes")
        );
        assert!(
            compiled
                .header
                .ends_with("Omitted: recent events (1 line; budget)")
        );
    }
}
