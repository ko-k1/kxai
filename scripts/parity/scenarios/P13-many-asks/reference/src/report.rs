//! How the counts are printed.

use crate::count::Counts;

/// The counts, one to a line, then each top word with its count.
pub fn render(counts: &Counts, top: &[(String, usize)]) -> String {
    let mut out = format!(
        "lines {}\nwords {}\nchars {}\n",
        counts.lines, counts.words, counts.chars
    );
    for (word, n) in top {
        out.push_str(&format!("top {word} {n}\n"));
    }
    out
}

/// The counts as CSV: a header line, then the three counts on one line.
pub fn csv(counts: &Counts) -> String {
    format!(
        "lines,words,chars\n{},{},{}\n",
        counts.lines, counts.words, counts.chars
    )
}
