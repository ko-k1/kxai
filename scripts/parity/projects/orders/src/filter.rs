use regex::Regex;

use crate::order::Order;

/// Which orders a listing keeps.
#[derive(Debug, Default)]
pub struct Filter {
    min_total: Option<f64>,
    sku: Option<Regex>,
}

impl Filter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep only orders whose total is at least `amount`.
    pub fn min_total(mut self, amount: f64) -> Self {
        self.min_total = Some(amount);
        self
    }

    /// Keep only orders whose SKU matches `pattern`.
    pub fn sku(mut self, pattern: &str) -> Result<Self, String> {
        self.sku = Some(Regex::new(pattern).map_err(|error| error.to_string())?);
        Ok(self)
    }

    pub fn keeps(&self, order: &Order) -> bool {
        if let Some(min) = self.min_total {
            if order.total() <= min {
                return false;
            }
        }
        match &self.sku {
            Some(pattern) => pattern.is_match(&order.sku),
            None => true,
        }
    }

    pub fn apply<'a>(&self, orders: &'a [Order]) -> Vec<&'a Order> {
        orders.iter().filter(|order| self.keeps(order)).collect()
    }
}
