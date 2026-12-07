//! The summary of a set of readings.

use crate::convert::{celsius, parse};

/// `mean 20.0C over 2 readings`, from readings such as `20C` and `68F`.
pub fn summary(readings: &[&str]) -> Result<String, String> {
    if readings.is_empty() {
        return Err("no readings".to_string());
    }
    let mut total = 0.0;
    for text in readings {
        total += celsius(parse(text)?);
    }
    let mean = total / readings.len() as f64;
    let plural = if readings.len() == 1 { "" } else { "s" };
    Ok(format!(
        "mean {mean:.1}C over {} reading{plural}",
        readings.len()
    ))
}
