#![doc = "Experimental semantic-analysis contracts."]
#![doc = ""]
#![doc = "This crate is intentionally disconnected from production composition."]

pub mod error;
pub mod graph;
pub mod indexing;
pub mod parser;
pub mod symbols;

pub use error::{ExperimentalError, ExperimentalResult};
