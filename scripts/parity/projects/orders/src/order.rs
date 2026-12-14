use serde::Deserialize;

/// One order line, as a JSON object on its own line.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Order {
    pub id: String,
    pub sku: String,
    pub quantity: u32,
    pub unit_price: f64,
}

impl Order {
    pub fn total(&self) -> f64 {
        f64::from(self.quantity) * self.unit_price
    }
}

/// Read one order per non-empty line; a bad line names its number.
pub fn parse_lines(input: &str) -> Result<Vec<Order>, String> {
    input
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            serde_json::from_str(line).map_err(|error| format!("line {}: {error}", index + 1))
        })
        .collect()
}
