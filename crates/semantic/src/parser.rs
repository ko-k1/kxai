#[derive(Clone)]
pub struct SourceSpan {
    pub start: usize,
    pub end: usize,
}

pub struct Match {
    pub pattern_index: usize,
    pub captures: Vec<Capture>,
}

pub struct Capture {
    pub name: String,
    pub range: SourceSpan,
}

pub struct Parser {
    pub language: String,
    pub trees: Vec<(String, Tree)>,
    pub edits: Vec<Edit>,
}

pub struct Tree {
    pub source: String,
}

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

    pub fn parse(&mut self, source: &str) -> Tree {
        Tree {
            source: source.to_string(),
        }
    }

    pub fn incremental_parse(&mut self, _old_source: &str, new_source: &str) -> Tree {
        Tree {
            source: new_source.to_string(),
        }
    }

    pub fn query(&self, _pattern: &str) -> Vec<Match> {
        Vec::new()
    }

    pub fn add_file(&mut self, path: &str, source: &str) {
        self.trees.push((
            path.to_string(),
            Tree {
                source: source.to_string(),
            },
        ));
    }
}
