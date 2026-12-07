//! What was spent against a limit.

use crate::entry::{compute, money, Entry};

/// How much of `limit` (in cents) the entries' spending used.
pub fn check(entries: &[Entry], limit: i64) -> String {
    let spending: Vec<Entry> = entries.iter().filter(|e| e.cents < 0).cloned().collect();
    let spent = -compute(&spending);
    if spent > limit {
        format!("over budget by {}", money(spent - limit))
    } else {
        format!(
            "spent {} of {}, {} left",
            money(spent),
            money(limit),
            money(limit - spent)
        )
    }
}
