//! Ledger entries and the balance they come to.

/// One entry: an amount in cents, positive for money in, and what it was for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub cents: i64,
    pub note: String,
}

/// Reads entries such as `+12.50 salary`, one to a line; blank lines and
/// lines starting with `#` are skipped.
pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (amount, note) = line.split_once(' ').unwrap_or((line, ""));
        let cents = parse_cents(amount)
            .ok_or_else(|| format!("line {}: `{amount}` is not an amount", number + 1))?;
        entries.push(Entry {
            cents,
            note: note.trim().to_string(),
        });
    }
    Ok(entries)
}

/// Reads `+12.50`, `-3.2`, or `60` as cents.
pub fn parse_cents(text: &str) -> Option<i64> {
    let (sign, rest) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let (whole, fraction) = rest.split_once('.').unwrap_or((rest, "0"));
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(fraction) || fraction.len() > 2 {
        return None;
    }
    let fraction: i64 = format!("{fraction:0<2}").parse().ok()?;
    Some(sign * (whole.parse::<i64>().ok()? * 100 + fraction))
}

/// Cents as money: `-2.30`.
pub fn money(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", cents.abs() / 100, cents.abs() % 100)
}

/// The balance of `entries`, in cents.
pub fn compute(entries: &[Entry]) -> i64 {
    entries.iter().map(|entry| entry.cents).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_read_as_cents() {
        assert_eq!(parse_cents("+12.5"), Some(1250));
        assert_eq!(parse_cents("-3.20"), Some(-320));
        assert_eq!(parse_cents("12.345"), None);
    }

    #[test]
    fn money_is_printed_with_two_decimals() {
        assert_eq!(money(-230), "-2.30");
    }
}
