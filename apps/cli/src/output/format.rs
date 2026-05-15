use std::collections::HashMap;

use serde::Serialize;

#[derive(Serialize)]
pub struct JsonOutput {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn print_json<T: Serialize>(value: &T) {
    match serde_json::to_string_pretty(value) {
        Ok(json) => println!("{json}"),
        Err(e) => eprintln!("error serializing output: {e}"),
    }
}

pub fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    if rows.is_empty() {
        println!("No results.");
        return;
    }
    let mut col_widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i < col_widths.len() {
                col_widths[i] = col_widths[i].max(cell.len());
            }
        }
    }

    let sep: String = col_widths
        .iter()
        .map(|w| "-".repeat(*w + 2))
        .collect::<Vec<_>>()
        .join("+");

    println!("{}", sep);
    for (i, h) in headers.iter().enumerate() {
        print!(" {} ", h);
        if i < headers.len() - 1 {
            print!("|");
        }
    }
    println!();
    println!("{}", sep);

    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            print!(" {:width$} ", cell, width = col_widths[i]);
            if i < row.len() - 1 {
                print!("|");
            }
        }
        println!();
    }
    println!("{}", sep);
}

pub fn print_key_value(items: &[(&str, String)]) {
    for (key, value) in items {
        println!("  {key}: {value}");
    }
}

pub struct SummaryBuilder {
    pairs: Vec<(&'static str, String)>,
}

impl SummaryBuilder {
    pub fn new() -> Self {
        Self { pairs: vec![] }
    }

    pub fn add(mut self, key: &'static str, value: impl std::fmt::Display) -> Self {
        self.pairs.push((key, value.to_string()));
        self
    }

    pub fn add_opt(
        mut self,
        key: &'static str,
        value: Option<impl std::fmt::Display>,
    ) -> Self {
        if let Some(v) = value {
            self.pairs.push((key, v.to_string()));
        }
        self
    }

    pub fn print(&self) {
        for (key, value) in &self.pairs {
            println!("  {key}: {value}");
        }
    }

    pub fn to_map(&self) -> HashMap<&'static str, String> {
        self.pairs.clone().into_iter().collect()
    }
}

impl Default for SummaryBuilder {
    fn default() -> Self {
        Self::new()
    }
}
