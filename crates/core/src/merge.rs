//! A line-level three-way merge, for a task's change whose written file
//! moved on before it could commit (I-036 R2).
//!
//! WHY written here: the [design decision](../../../docs/core/consistency-model.md#decisions-accepted-2026-11-19)
//! keeps the workspace free of a merge dependency; files are at most
//! [`crate::repository::MERGE_BASE_MAX_BYTES`], so a quadratic line match
//! over the part that differs is enough.

/// Most cells the line match may fill per side; past it the merge gives up
/// rather than spend memory, and the attempt retries instead.
const MATCH_CELLS_MAX: usize = 4_000_000;

/// `ours` and `theirs`, two edits of `base`, as one text when no region of
/// `base` was changed by both differently; `None` when they overlap, when
/// the sides disagree on line endings, or when the files are too different
/// to match within the bound.
///
/// Edits on adjacent lines overlap: with no unchanged line between them
/// the merge cannot tell their order, as `diff3` cannot.
pub fn merge3(base: &str, ours: &str, theirs: &str) -> Option<String> {
    // WHY refuse mixed endings: a side that rewrote every line ending
    // overlaps everything, and merging line by line would mix both styles.
    let crlf = base.contains("\r\n");
    if ours.contains("\r\n") != crlf || theirs.contains("\r\n") != crlf {
        return None;
    }
    let base: Vec<&str> = base.split_inclusive('\n').collect();
    let ours: Vec<&str> = ours.split_inclusive('\n').collect();
    let theirs: Vec<&str> = theirs.split_inclusive('\n').collect();
    let to_ours = matched(&base, &ours)?;
    let to_theirs = matched(&base, &theirs)?;

    let mut merged = String::new();
    let (mut b, mut o, mut t) = (0, 0, 0);
    loop {
        // A stable run: base lines both sides kept, at the same offsets.
        let mut run = 0;
        while b + run < base.len()
            && to_ours[b + run] == Some(o + run)
            && to_theirs[b + run] == Some(t + run)
        {
            run += 1;
        }
        if run > 0 {
            base[b..b + run]
                .iter()
                .for_each(|line| merged.push_str(line));
            (b, o, t) = (b + run, o + run, t + run);
            continue;
        }
        // An unstable chunk: up to the next base line both sides kept.
        let next = (b..base.len()).find_map(|i| Some((i, to_ours[i]?, to_theirs[i]?)));
        let (b_end, o_end, t_end) = next.unwrap_or((base.len(), ours.len(), theirs.len()));
        let (base_chunk, ours_chunk, theirs_chunk) =
            (&base[b..b_end], &ours[o..o_end], &theirs[t..t_end]);
        let taken = if ours_chunk == base_chunk || ours_chunk == theirs_chunk {
            theirs_chunk
        } else if theirs_chunk == base_chunk {
            ours_chunk
        } else {
            return None;
        };
        taken.iter().for_each(|line| merged.push_str(line));
        (b, o, t) = (b_end, o_end, t_end);
        if next.is_none() {
            return Some(merged);
        }
    }
}

/// For each line of `base`, the line of `side` a longest common
/// subsequence matches it to; `None` past [`MATCH_CELLS_MAX`].
fn matched(base: &[&str], side: &[&str]) -> Option<Vec<Option<usize>>> {
    let mut to_side = vec![None; base.len()];
    // WHY trim first: edits are usually small, so the common prefix and
    // suffix leave a middle the quadratic match can afford.
    let prefix = base
        .iter()
        .zip(side)
        .take_while(|(left, right)| left == right)
        .count();
    let suffix = base[prefix..]
        .iter()
        .rev()
        .zip(side[prefix..].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    for (i, slot) in to_side.iter_mut().enumerate().take(prefix) {
        *slot = Some(i);
    }
    for k in 0..suffix {
        to_side[base.len() - 1 - k] = Some(side.len() - 1 - k);
    }
    let (rows, cols) = (base.len() - prefix - suffix, side.len() - prefix - suffix);
    if rows == 0 || cols == 0 {
        return Some(to_side);
    }
    if (rows + 1).saturating_mul(cols + 1) > MATCH_CELLS_MAX {
        return None;
    }
    let base_mid = &base[prefix..prefix + rows];
    let side_mid = &side[prefix..prefix + cols];
    // lengths[i][j]: the LCS of base_mid[i..] and side_mid[j..].
    let width = cols + 1;
    let mut lengths = vec![0u32; (rows + 1) * width];
    for i in (0..rows).rev() {
        for j in (0..cols).rev() {
            lengths[i * width + j] = if base_mid[i] == side_mid[j] {
                lengths[(i + 1) * width + j + 1] + 1
            } else {
                lengths[(i + 1) * width + j].max(lengths[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < rows && j < cols {
        if base_mid[i] == side_mid[j] {
            to_side[prefix + i] = Some(prefix + j);
            i += 1;
            j += 1;
        } else if lengths[(i + 1) * width + j] >= lengths[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    Some(to_side)
}

#[cfg(test)]
mod tests {
    use super::merge3;

    const BASE: &str = "fn a() {\n    1\n}\n\nfn b() {\n    2\n}\n\nfn c() {\n    3\n}\n";

    #[test]
    fn edits_to_different_regions_merge() {
        let ours = BASE.replace("    1\n", "    10\n");
        let theirs = BASE.replace("    3\n", "    30\n");
        let cases = [
            (
                "ours in a, theirs in c",
                ours.clone(),
                theirs.clone(),
                BASE.replace("    1\n", "    10\n")
                    .replace("    3\n", "    30\n"),
            ),
            (
                "theirs in a, ours in c",
                theirs.clone(),
                ours.clone(),
                BASE.replace("    1\n", "    10\n")
                    .replace("    3\n", "    30\n"),
            ),
            (
                "only ours changed",
                ours.clone(),
                BASE.to_owned(),
                ours.clone(),
            ),
            (
                "only theirs changed",
                BASE.to_owned(),
                theirs.clone(),
                theirs.clone(),
            ),
            (
                "both made the same edit",
                ours.clone(),
                ours.clone(),
                ours.clone(),
            ),
            (
                "theirs appended a function, ours edited the first",
                ours.clone(),
                format!("{BASE}\nfn d() {{\n    4\n}}\n"),
                format!("{}\nfn d() {{\n    4\n}}\n", ours),
            ),
            (
                "ours deleted b, theirs edited c",
                BASE.replace("fn b() {\n    2\n}\n\n", ""),
                theirs.clone(),
                BASE.replace("fn b() {\n    2\n}\n\n", "")
                    .replace("    3\n", "    30\n"),
            ),
            (
                "theirs inserted at the top, ours appended",
                format!("{BASE}// end\n"),
                format!("use std::fmt;\n\n{BASE}"),
                format!("use std::fmt;\n\n{BASE}// end\n"),
            ),
            (
                "no final newline is kept",
                "x\ny\nz".to_owned(),
                "x2\ny\nz".to_owned(),
                "x2\ny\nz".to_owned(),
            ),
        ];
        for (name, ours, theirs, expected) in cases {
            let base = if name == "no final newline is kept" {
                "x\ny\nz"
            } else {
                BASE
            };
            assert_eq!(
                merge3(base, &ours, &theirs).as_deref(),
                Some(expected.as_str()),
                "{name}"
            );
        }
    }

    #[test]
    fn overlapping_edits_do_not_merge() {
        let cases = [
            (
                "the same line, differently",
                BASE.replace("    2\n", "    20\n"),
                BASE.replace("    2\n", "    21\n"),
            ),
            (
                "adjacent lines",
                BASE.replace("fn b() {\n", "fn bb() {\n"),
                BASE.replace("    2\n", "    22\n"),
            ),
            (
                "inserts at one place",
                BASE.replace("fn c()", "fn x() {}\n\nfn c()"),
                BASE.replace("fn c()", "fn y() {}\n\nfn c()"),
            ),
            (
                "ours deleted what theirs edited",
                BASE.replace("fn b() {\n    2\n}\n\n", ""),
                BASE.replace("    2\n", "    20\n"),
            ),
            (
                "line endings disagree",
                BASE.replace("    1\n", "    10\n"),
                BASE.replace('\n', "\r\n")
                    .replace("    3\r\n", "    30\r\n"),
            ),
        ];
        for (name, ours, theirs) in cases {
            assert_eq!(merge3(BASE, &ours, &theirs), None, "{name}");
        }
    }

    #[test]
    fn crlf_files_merge_when_every_side_uses_crlf() {
        let base = BASE.replace('\n', "\r\n");
        let ours = base.replace("    1\r\n", "    10\r\n");
        let theirs = base.replace("    3\r\n", "    30\r\n");
        assert_eq!(
            merge3(&base, &ours, &theirs).as_deref(),
            Some(
                base.replace("    1\r\n", "    10\r\n")
                    .replace("    3\r\n", "    30\r\n")
                    .as_str()
            )
        );
    }
}
