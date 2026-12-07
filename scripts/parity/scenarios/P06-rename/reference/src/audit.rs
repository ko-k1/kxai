//! Finding where the balance first went below zero.

use crate::entry::{compute, Entry};

/// The index of the first entry after which the balance is below zero.
pub fn first_overdraft(entries: &[Entry]) -> Option<usize> {
    (1..=entries.len())
        .find(|&n| compute(&entries[..n]) < 0)
        .map(|n| n - 1)
}
