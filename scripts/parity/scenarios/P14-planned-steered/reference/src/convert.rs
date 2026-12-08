//! Temperature readings and their conversion to Celsius.

/// A temperature unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Celsius,
    Fahrenheit,
    Kelvin,
}

/// One reading, such as `20C` or `68F`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub value: f64,
    pub unit: Unit,
}

/// Reads `20C`, `68F`, `293.15K`, or `-3.5c`.
pub fn parse(text: &str) -> Result<Reading, String> {
    let text = text.trim();
    let unit = match text.chars().last() {
        Some('C' | 'c') => Unit::Celsius,
        Some('F' | 'f') => Unit::Fahrenheit,
        Some('K' | 'k') => Unit::Kelvin,
        _ => return Err(format!("`{text}` has no unit: end it with C, F, or K")),
    };
    let value = text[..text.len() - 1]
        .parse()
        .map_err(|_| format!("`{text}` is not a number of degrees"))?;
    Ok(Reading { value, unit })
}

/// The reading in degrees Celsius.
pub fn celsius(reading: Reading) -> f64 {
    match reading.unit {
        Unit::Celsius => reading.value,
        Unit::Fahrenheit => (reading.value - 32.0) * 5.0 / 9.0,
        Unit::Kelvin => reading.value - 273.15,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_has_a_value_and_a_unit() {
        assert_eq!(
            parse("-3.5c"),
            Ok(Reading {
                value: -3.5,
                unit: Unit::Celsius
            })
        );
    }

    #[test]
    fn a_reading_without_a_unit_is_refused() {
        assert!(parse("20").is_err());
    }

    #[test]
    fn celsius_stays_celsius() {
        assert_eq!(celsius(parse("21C").unwrap()), 21.0);
    }
}
