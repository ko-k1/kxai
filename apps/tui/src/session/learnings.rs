use uuid::Uuid;

use super::{LearningEntry, SessionStore};

impl SessionStore {
    pub fn load_learnings(&self) -> Vec<LearningEntry> {
        let contents = match std::fs::read_to_string(&self.learnings_file) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        contents
            .lines()
            .filter_map(|line| serde_json::from_str::<LearningEntry>(line).ok())
            .collect()
    }

    pub fn add_learning(&self, content: &str, tags: &[String]) -> Result<Uuid, String> {
        let entries = self.load_learnings();
        if entries.len() >= 100 {
            return Err("Learnings at capacity (100). Run consolidate to make room.".into());
        }
        let total_chars: usize = entries.iter().map(|e| e.content.len()).sum();
        if total_chars + content.len() > 2000 {
            return Err(
                "Learnings content at capacity (~2000 chars). Run consolidate to make room.".into(),
            );
        }

        let id = Uuid::now_v7();
        let entry = LearningEntry {
            id,
            tags: tags.to_vec(),
            content: content.to_string(),
            ts: Self::now_ts(),
            strength: 1,
        };

        if let Ok(line) = serde_json::to_string(&entry) {
            if let Some(parent) = self.learnings_file.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.learnings_file)
                .and_then(|mut f| {
                    use std::io::Write;
                    writeln!(&mut f, "{line}")
                });
        }
        Ok(id)
    }

    pub fn search_learnings(&self, query: &str) -> Vec<LearningEntry> {
        let entries = self.load_learnings();
        if entries.is_empty() {
            return Vec::new();
        }
        let query_lower = query.to_lowercase();
        let keywords: Vec<&str> = query_lower.split_whitespace().collect();

        let mut scored: Vec<(i64, &LearningEntry)> = entries
            .iter()
            .map(|e| {
                let content_lower = e.content.to_lowercase();
                let tags_lower: Vec<String> = e.tags.iter().map(|t| t.to_lowercase()).collect();

                let match_count = keywords
                    .iter()
                    .filter(|kw| {
                        content_lower.contains(*kw) || tags_lower.iter().any(|t| t.contains(*kw))
                    })
                    .count();

                let score = match_count as i64 + std::cmp::min(e.strength as i64, 5);
                (score, e)
            })
            .collect();

        scored.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        scored
            .into_iter()
            .filter(|(s, _)| *s > 0)
            .take(5)
            .map(|(_, e)| e.clone())
            .collect()
    }

    pub fn get_topic_summary(&self) -> String {
        let entries = self.load_learnings();
        if entries.is_empty() {
            return String::new();
        }
        let mut all_tags: Vec<String> = entries.iter().flat_map(|e| e.tags.clone()).collect();
        all_tags.sort();
        all_tags.dedup();

        let tag_summary = if all_tags.len() > 12 {
            format!(
                "{} topics including: {}",
                all_tags.len(),
                all_tags[..12].join(", ")
            )
        } else if !all_tags.is_empty() {
            all_tags.join(", ")
        } else {
            String::new()
        };

        format!(
            "You have {} learnings across {}{}",
            entries.len(),
            if tag_summary.is_empty() {
                "your experience".into()
            } else {
                tag_summary
            },
            if entries.len() >= 90 {
                ". Consider consolidating soon."
            } else {
                "."
            }
        )
    }

    pub fn consolidate_learnings(&self) -> usize {
        let entries = self.load_learnings();
        if entries.is_empty() {
            return 0;
        }

        let survived: Vec<LearningEntry> = entries
            .into_iter()
            .filter_map(|e| {
                let new_strength = e.strength.saturating_sub(1);
                if new_strength == 0 {
                    None
                } else {
                    Some(LearningEntry {
                        strength: new_strength,
                        ..e
                    })
                }
            })
            .collect();

        let lines: Vec<String> = survived
            .iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .collect();
        let _ = std::fs::write(&self.learnings_file, lines.join("\n"));

        survived.len()
    }
}
