//! Counting a text's lines, words, and characters.

use std::collections::HashMap;

/// What a text holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub lines: usize,
    pub words: usize,
    pub chars: usize,
}

/// Counts `text`'s lines, its words, and its characters.
pub fn count(text: &str) -> Counts {
    Counts {
        lines: text.lines().count(),
        words: words(text).count(),
        chars: text.chars().count(),
    }
}

/// The `n` most frequent words, case ignored, most frequent first and ties
/// in alphabetical order.
pub fn top(text: &str, n: usize) -> Vec<(String, usize)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for word in words(text) {
        *seen.entry(word.to_lowercase()).or_default() += 1;
    }
    let mut ranked: Vec<_> = seen.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(n);
    ranked
}

/// The words of `text`, line by line.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.lines().flat_map(|line| line.split(' '))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_counted() {
        assert_eq!(
            count("one two\nthree\n"),
            Counts {
                lines: 2,
                words: 3,
                chars: 14
            }
        );
    }

    #[test]
    fn the_top_words_come_first() {
        assert_eq!(
            top("b a B c a b", 2),
            vec![("b".to_string(), 3), ("a".to_string(), 2)]
        );
    }
}
