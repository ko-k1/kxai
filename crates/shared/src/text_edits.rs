//! The replacements an `edit_file` call makes in one file. The tool that makes
//! them and the clients that draw them read a call's arguments here, so both
//! see the same edits.

use std::ops::Range;

use serde_json::Value;

/// One replacement: exact text of the file, and what takes its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub old_text: String,
    pub new_text: String,
}

/// The replacements `args` ask for: those in `edits`, or the one that the
/// call's own `old_text` and `new_text` make. An error says what is missing.
///
/// WHY both forms: the calls in conversations stored before I-103 S19 have the
/// second, and a model that reads them may write another like them.
pub fn requested_edits(args: &Value) -> Result<Vec<TextEdit>, String> {
    let Some(edits) = args.get("edits") else {
        return text_edit(args)
            .map(|edit| vec![edit])
            .map_err(|missing| format!("missing '{missing}' argument"));
    };
    // WHY a string too: some models write a list inside a call as JSON text.
    let parsed = match edits {
        Value::String(text) => serde_json::from_str(text).ok(),
        _ => None,
    };
    let Some(edits) = parsed.as_ref().unwrap_or(edits).as_array() else {
        return Err("'edits' must be a list of replacements".into());
    };
    if edits.is_empty() {
        return Err("'edits' must hold at least one replacement".into());
    }
    edits
        .iter()
        .enumerate()
        .map(|(index, edit)| {
            text_edit(edit).map_err(|missing| {
                format!(
                    "missing '{missing}' in edit {} of {}",
                    index + 1,
                    edits.len()
                )
            })
        })
        .collect()
}

fn text_edit(from: &Value) -> Result<TextEdit, &'static str> {
    let text = |key: &'static str| {
        from.get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(key)
    };
    Ok(TextEdit {
        old_text: text("old_text")?,
        new_text: text("new_text")?,
    })
}

/// Why edits do not fit a file. Each edit is named by its place in the call,
/// from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditMisfit {
    /// Its old text is empty.
    Empty { edit: usize },
    /// Its old text is not in the file.
    Missing { edit: usize },
    /// Its old text is in the file `times` times, and was to occur once.
    Ambiguous { edit: usize, times: usize },
    /// The two change some of the same text.
    Overlap { first: usize, second: usize },
    /// The text they make is longer than allowed.
    TooLong,
}

/// A file's text after its edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedText {
    pub text: String,
    /// The line, before the edits, at which each replacement starts, in the
    /// order of the edits.
    pub lines: Vec<usize>,
}

/// `content` with every edit made at once, or with none when one does not
/// fit. Each old text is looked for in `content` as it is, never in what
/// another edit wrote, so the edits' order means nothing. An old text must
/// occur exactly once, unless `replace_all`. The text made is at most
/// `max_bytes` long.
pub fn apply_edits(
    content: &str,
    edits: &[TextEdit],
    replace_all: bool,
    max_bytes: usize,
) -> Result<EditedText, EditMisfit> {
    let mut places: Vec<(Range<usize>, usize)> = Vec::new();
    for (edit, TextEdit { old_text, .. }) in edits.iter().enumerate() {
        if old_text.is_empty() {
            return Err(EditMisfit::Empty { edit });
        }
        let found = places.len();
        places.extend(
            content
                .match_indices(old_text.as_str())
                .map(|(start, _)| (start..start + old_text.len(), edit)),
        );
        match places.len() - found {
            0 => return Err(EditMisfit::Missing { edit }),
            1 => {}
            _ if replace_all => {}
            times => return Err(EditMisfit::Ambiguous { edit, times }),
        }
    }
    let lines = places
        .iter()
        .map(|(range, _)| content[..range.start].matches('\n').count() + 1)
        .collect();
    places.sort_by_key(|(range, _)| range.start);
    if let Some(pair) = places
        .windows(2)
        .find(|pair| pair[0].0.end > pair[1].0.start)
    {
        return Err(EditMisfit::Overlap {
            first: pair[0].1.min(pair[1].1),
            second: pair[0].1.max(pair[1].1),
        });
    }
    // WHY before the text is made: a short text replaced everywhere by a long
    // one makes more than memory holds.
    let removed: usize = places.iter().map(|(range, _)| range.len()).sum();
    let bytes = places
        .iter()
        .try_fold(content.len() - removed, |bytes, (_, edit)| {
            bytes.checked_add(edits[*edit].new_text.len())
        })
        .filter(|bytes| *bytes <= max_bytes)
        .ok_or(EditMisfit::TooLong)?;
    let mut text = String::with_capacity(bytes);
    let mut kept = 0;
    for (range, edit) in &places {
        text.push_str(&content[kept..range.start]);
        text.push_str(&edits[*edit].new_text);
        kept = range.end;
    }
    text.push_str(&content[kept..]);
    Ok(EditedText { text, lines })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn edit(old_text: &str, new_text: &str) -> TextEdit {
        TextEdit {
            old_text: old_text.into(),
            new_text: new_text.into(),
        }
    }

    #[test]
    fn a_call_asks_for_one_replacement_or_for_several() {
        let several =
            json!([{"old_text": "a", "new_text": "b"}, {"old_text": "c", "new_text": ""}]);
        let both = vec![edit("a", "b"), edit("c", "")];
        for (args, asked) in [
            (json!({"edits": several}), both.clone()),
            (json!({"edits": several.to_string()}), both),
            (
                json!({"old_text": "a", "new_text": "b"}),
                vec![edit("a", "b")],
            ),
        ] {
            assert_eq!(requested_edits(&args), Ok(asked), "{args}");
        }
        for (args, says) in [
            (json!({"new_text": "b"}), "missing 'old_text' argument"),
            (json!({"old_text": "a"}), "missing 'new_text' argument"),
            (
                json!({"edits": []}),
                "'edits' must hold at least one replacement",
            ),
            (
                json!({"edits": "a"}),
                "'edits' must be a list of replacements",
            ),
            (
                json!({"edits": {"old_text": "a"}}),
                "'edits' must be a list of replacements",
            ),
            (
                json!({"edits": [{"old_text": "a", "new_text": "b"}, {"old_text": "a"}]}),
                "missing 'new_text' in edit 2 of 2",
            ),
        ] {
            assert_eq!(requested_edits(&args), Err(says.to_owned()), "{args}");
        }
    }

    /// Each text is looked for in the file as it was, so neither the order of
    /// the edits nor what another one writes changes what they do.
    #[test]
    fn several_edits_are_made_at_once_on_the_text_as_it_was() {
        let content = "one\ntwo\nthree\n";
        for edits in [
            [edit("one", "two"), edit("two", "one"), edit("three\n", "")],
            [edit("three\n", ""), edit("two", "one"), edit("one", "two")],
        ] {
            let made = apply_edits(content, &edits, false, 100).unwrap();
            assert_eq!(made.text, "two\none\n");
            let expected = edits.iter().map(|edit| match edit.old_text.trim() {
                "one" => 1,
                "two" => 2,
                _ => 3,
            });
            assert_eq!(made.lines, expected.collect::<Vec<usize>>());
        }
        // Two that touch, and share nothing, are two edits.
        let touching = [edit("one\n", "1\n"), edit("two\n", "2\n")];
        assert_eq!(
            apply_edits(content, &touching, false, 100).unwrap().text,
            "1\n2\nthree\n"
        );
    }

    #[test]
    fn every_occurrence_is_replaced_only_when_asked() {
        let content = "a b a\na";
        let edits = [edit("a", "aa")];
        assert_eq!(
            apply_edits(content, &edits, true, 100),
            Ok(EditedText {
                text: "aa b aa\naa".into(),
                lines: vec![1, 1, 2],
            })
        );
        assert_eq!(
            apply_edits(content, &edits, false, 100),
            Err(EditMisfit::Ambiguous { edit: 0, times: 3 })
        );
    }

    /// The length is known before the text is made: a small call could ask for
    /// more than memory holds.
    #[test]
    fn a_text_longer_than_allowed_is_not_made() {
        let content = "a".repeat(100_000);
        let edits = [edit("a", &"b".repeat(100_000_000))];
        assert_eq!(
            apply_edits(&content, &edits, true, 1 << 20),
            Err(EditMisfit::TooLong)
        );
        let edits = [edit("one", "1234")];
        assert!(apply_edits("one two", &edits, false, 8).is_ok());
        assert_eq!(
            apply_edits("one two", &edits, false, 7),
            Err(EditMisfit::TooLong)
        );
    }

    #[test]
    fn an_edit_that_does_not_fit_is_named_and_none_is_made() {
        let content = "one\ntwo\nthree\n";
        let fits = edit("one", "1");
        for (edits, misfit) in [
            (
                vec![fits.clone(), edit("", "x")],
                EditMisfit::Empty { edit: 1 },
            ),
            (
                vec![fits.clone(), edit("four", "4")],
                EditMisfit::Missing { edit: 1 },
            ),
            (
                vec![fits.clone(), edit("t", "T")],
                EditMisfit::Ambiguous { edit: 1, times: 2 },
            ),
            (
                vec![edit("two\nthree", "x"), fits.clone(), edit("three\n", "y")],
                EditMisfit::Overlap {
                    first: 0,
                    second: 2,
                },
            ),
            // The same text twice is one place asked to become two things.
            (
                vec![fits.clone(), edit("one", "I")],
                EditMisfit::Overlap {
                    first: 0,
                    second: 1,
                },
            ),
        ] {
            assert_eq!(
                apply_edits(content, &edits, false, 100),
                Err(misfit),
                "{edits:?}"
            );
        }
    }
}
