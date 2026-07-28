use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    pub resource: ResourcePattern,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourcePattern(pub String);

impl ResourcePattern {
    pub fn matches(&self, path: &str) -> bool {
        if !self.0.contains('*') {
            return self.0 == path;
        }
        let path = path.replace('\\', "/");
        let pattern = self.0.replace('\\', "/");
        let parts: Vec<&str> = pattern.split('*').collect();
        let mut remaining = &path[..];
        for (i, part) in parts.iter().enumerate() {
            if part.is_empty() {
                continue;
            }
            if i == 0 {
                if !remaining.starts_with(part) {
                    return false;
                }
                remaining = &remaining[part.len()..];
            } else if i == parts.len() - 1 {
                if !remaining.ends_with(part) {
                    return false;
                }
            } else {
                match remaining.find(part) {
                    Some(pos) => remaining = &remaining[pos + part.len()..],
                    None => return false,
                }
            }
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Read,
    Write,
    Delete,
    Execute,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_normalizes_windows_path_separators() {
        let pattern = ResourcePattern("src/**".into());
        assert!(pattern.matches("src/lib.rs"));
        assert!(pattern.matches("src\\lib.rs"));
        assert!(pattern.matches("src\\sub\\mod.rs"));
        assert!(!pattern.matches("tests/lib.rs"));
    }

    #[test]
    fn matches_exact_path_without_wildcards() {
        let pattern = ResourcePattern("src/lib.rs".into());
        assert!(pattern.matches("src/lib.rs"));
        assert!(!pattern.matches("src\\lib.rs"));
    }

    #[test]
    fn matches_directory_wildcard() {
        let pattern = ResourcePattern("src/**".into());
        assert!(pattern.matches("src/lib.rs"));
        assert!(pattern.matches("src/sub/mod.rs"));
        assert!(!pattern.matches("other/lib.rs"));
    }
}
