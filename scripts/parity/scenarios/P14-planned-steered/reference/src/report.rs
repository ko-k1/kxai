//! The summary of a set of readings.

use crate::convert::{celsius, parse};

/// How the mean is printed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    /// In Fahrenheit rather than Celsius.
    pub fahrenheit: bool,
    /// With two decimals rather than one.
    pub precise: bool,
}

/// `mean 20.0C over 2 readings`, from readings such as `20C` and `68F`.
pub fn summary(readings: &[&str]) -> Result<String, String> {
    summary_with(readings, Style::default())
}

/// The summary in `style`; an argument may hold several readings separated
/// by commas, such as `20C,68F`.
pub fn summary_with(readings: &[&str], style: Style) -> Result<String, String> {
    let readings: Vec<&str> = readings
        .iter()
        .flat_map(|text| text.split(','))
        .filter(|text| !text.trim().is_empty())
        .collect();
    if readings.is_empty() {
        return Err("no readings".to_string());
    }
    let mut total = 0.0;
    for text in &readings {
        total += celsius(parse(text)?);
    }
    let mean = total / readings.len() as f64;
    let (mean, unit) = if style.fahrenheit {
        (mean * 9.0 / 5.0 + 32.0, 'F')
    } else {
        (mean, 'C')
    };
    let digits = if style.precise { 2 } else { 1 };
    let plural = if readings.len() == 1 { "" } else { "s" };
    Ok(format!(
        "mean {mean:.digits$}{unit} over {} reading{plural}",
        readings.len()
    ))
}
