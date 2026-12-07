//! Every entry, then the balance.

use crate::entry::{compute, money, Entry};

/// One entry to a line, amounts aligned, then the balance.
pub fn render(entries: &[Entry]) -> String {
    let mut out = String::new();
    for entry in entries {
        out.push_str(&format!("{:>10} {}\n", money(entry.cents), entry.note));
    }
    out.push_str(&format!("{:>10} balance\n", money(compute(entries))));
    out
}
