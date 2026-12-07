//! An inventory: items and how many of each are in stock.

/// An item and the quantity in stock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub qty: u32,
}

impl Item {
    /// An item named `name` with `qty` in stock.
    pub fn new(name: &str, qty: u32) -> Self {
        Self {
            name: name.to_string(),
            qty,
        }
    }
}

/// How many items are in stock in all.
pub fn total(items: &[Item]) -> u32 {
    items.iter().map(|item| item.qty).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_adds_every_quantity() {
        assert_eq!(total(&[Item::new("bolt", 4), Item::new("nut", 6)]), 10);
    }
}
