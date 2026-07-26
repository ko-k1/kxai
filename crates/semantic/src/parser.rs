//! Experimental parser-shaped contracts.

use crate::{ExperimentalError, ExperimentalResult};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceSpan {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug)]
pub struct Match {
    pub pattern_index: usize,
    pub captures: Vec<Capture>,
}

#[derive(Debug)]
pub struct Capture {
    pub name: String,
    pub range: SourceSpan,
}

#[derive(Debug)]
pub struct Parser {
    pub language: String,
    pub trees: Vec<(String, Tree)>,
    pub edits: Vec<Edit>,
}

#[derive(Debug)]
pub struct Tree {
    pub source: String,
}

#[derive(Debug)]
pub struct Edit {
    pub position: usize,
    pub deleted_length: usize,
    pub inserted_text: String,
}

impl Parser {
    pub fn new(language: impl Into<String>) -> Self {
        Self {
            language: language.into(),
            trees: Vec::new(),
            edits: Vec::new(),
        }
    }

    pub fn parse(&mut self, _source: &str) -> ExperimentalResult<Tree> {
        Err(ExperimentalError::not_implemented("parse"))
    }

    pub fn incremental_parse(
        &mut self,
        _old_source: &str,
        _new_source: &str,
    ) -> ExperimentalResult<Tree> {
        Err(ExperimentalError::not_implemented("incremental_parse"))
    }

    pub fn query(&self, _pattern: &str) -> ExperimentalResult<Vec<Match>> {
        Err(ExperimentalError::not_implemented("query"))
    }

    pub fn add_file(&mut self, _path: &str, _source: &str) -> ExperimentalResult<()> {
        Err(ExperimentalError::not_implemented("add_file"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_operations_cannot_report_false_success() {
        let mut parser = Parser::new("rust");

        assert_eq!(
            parser.parse("fn main() {}").unwrap_err(),
            ExperimentalError::not_implemented("parse")
        );
        assert_eq!(
            parser.incremental_parse("old", "new").unwrap_err(),
            ExperimentalError::not_implemented("incremental_parse")
        );
        assert_eq!(
            parser.query("(function_item)").unwrap_err(),
            ExperimentalError::not_implemented("query")
        );
        assert_eq!(
            parser.add_file("src/lib.rs", "source").unwrap_err(),
            ExperimentalError::not_implemented("add_file")
        );
        assert!(parser.trees.is_empty());
    }
}
