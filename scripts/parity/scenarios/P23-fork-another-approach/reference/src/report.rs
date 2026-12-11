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

/// `crest 21.5C`: the highest reading, in Celsius.
pub fn crest(readings: &[&str]) -> Result<String, String> {
    extreme(readings, f64::max).map(|value| format!("crest {value:.1}C"))
}

/// `trough 20.0C`: the lowest reading, in Celsius.
pub fn trough(readings: &[&str]) -> Result<String, String> {
    extreme(readings, f64::min).map(|value| format!("trough {value:.1}C"))
}

fn extreme(readings: &[&str], pick: fn(f64, f64) -> f64) -> Result<f64, String> {
    let mut values = readings.iter().map(|text| parse(text).map(celsius));
    let first = values.next().ok_or_else(|| "no readings".to_string())??;
    values.try_fold(first, |best, value| Ok(pick(best, value?)))
}
