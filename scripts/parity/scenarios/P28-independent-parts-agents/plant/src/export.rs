//! The ledger as CSV.

use crate::entry::{calc, money, Entry};

/// `amount,note` rows, then the balance.
pub fn csv(entries: &[Entry]) -> String {
    let mut out = String::from("amount,note\n");
    for entry in entries {
        out.push_str(&format!(
            "{},{}\n",
            money(entry.cents.abs()),
            entry.note.replace(',', ";")
        ));
    }
    out.push_str(&format!("{},balance\n", money(calc(entries))));
    out
}
