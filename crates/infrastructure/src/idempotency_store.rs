//! `idempotency.jsonl`: the answers to requests that carried an
//! idempotency key, so a repeat is answered without running again, also
//! after a restart (I-059 S4a).

use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// The file under a project's runtime directory.
pub const IDEMPOTENCY_FILE: &str = "idempotency.jsonl";
/// How long an answer is kept.
pub const IDEMPOTENCY_HOURS: i64 = 24;
/// The most answers kept.
pub const IDEMPOTENCY_ENTRIES: usize = 2000;

/// One kept answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IdempotentAnswer {
    /// Who sent it: a client token's label, or `daemon` for the per-start
    /// token.
    pub scope: String,
    pub method: String,
    pub key: String,
    pub answered_at: DateTime<Utc>,
    /// The response's `result`.
    pub result: serde_json::Value,
}

/// Reads and appends `idempotency.jsonl` (0600).
#[derive(Debug, Clone)]
pub struct IdempotencyStore {
    path: PathBuf,
}

impl IdempotencyStore {
    /// The store in the project runtime directory `runtime_dir`.
    pub fn in_dir(runtime_dir: &Path) -> Self {
        Self {
            path: runtime_dir.join(IDEMPOTENCY_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The answers still kept at `now`, oldest first, the newest
    /// [`IDEMPOTENCY_ENTRIES`] at most; the file is rewritten with only
    /// them. A line that does not parse is skipped and logged.
    pub fn load_and_compact(&self, now: DateTime<Utc>) -> Result<Vec<IdempotentAnswer>, String> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("{}: {error}", self.path.display())),
        };
        let mut answers: Vec<IdempotentAnswer> = Vec::new();
        for (index, line) in text
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
        {
            match serde_json::from_str::<IdempotentAnswer>(line) {
                Ok(answer) => answers.push(answer),
                // WHY skipped: a torn last line after a crash must not cost
                // the other answers.
                Err(error) => {
                    tracing::warn!(path = %self.path.display(), line = index + 1, %error, "an idempotency answer was unreadable and is dropped")
                }
            }
        }
        let kept = kept(answers, now);
        self.rewrite(&kept)?;
        Ok(kept)
    }

    /// Append `answer`, synced, before it is answered to a repeat.
    pub fn append(&self, answer: &IdempotentAnswer) -> Result<(), String> {
        let mut line = serde_json::to_vec(answer).map_err(|error| error.to_string())?;
        line.push(b'\n');
        self.open(false)
            .and_then(|mut out| {
                out.write_all(&line)?;
                out.sync_data()
            })
            .map_err(|error| format!("{}: {error}", self.path.display()))
    }

    fn rewrite(&self, answers: &[IdempotentAnswer]) -> Result<(), String> {
        let mut bytes = Vec::new();
        for answer in answers {
            bytes.extend(serde_json::to_vec(answer).map_err(|error| error.to_string())?);
            bytes.push(b'\n');
        }
        let temporary = self
            .path
            .with_extension(format!("tmp-{}", uuid::Uuid::now_v7()));
        let written = Self::open_path(&temporary, true)
            .and_then(|mut out| {
                out.write_all(&bytes)?;
                out.sync_all()
            })
            .and_then(|()| std::fs::rename(&temporary, &self.path));
        written.map_err(|error| {
            if let Err(cleanup) = std::fs::remove_file(&temporary)
                && cleanup.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(path = %temporary.display(), %cleanup, "a temporary idempotency file was left behind");
            }
            format!("{}: {error}", self.path.display())
        })
    }

    fn open(&self, new: bool) -> std::io::Result<std::fs::File> {
        Self::open_path(&self.path, new)
    }

    fn open_path(path: &Path, new: bool) -> std::io::Result<std::fs::File> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let mut options = std::fs::OpenOptions::new();
        if new {
            options.write(true).create_new(true);
        } else {
            options.append(true).create(true);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)
    }
}

/// `answers` (oldest first) younger than [`IDEMPOTENCY_HOURS`] at `now`,
/// the last of each scope, method, and key, the newest
/// [`IDEMPOTENCY_ENTRIES`] at most.
pub fn kept(answers: Vec<IdempotentAnswer>, now: DateTime<Utc>) -> Vec<IdempotentAnswer> {
    let oldest = now - Duration::hours(IDEMPOTENCY_HOURS);
    let mut seen = std::collections::HashSet::new();
    let mut kept: Vec<IdempotentAnswer> = answers
        .into_iter()
        .rev()
        .filter(|answer| answer.answered_at > oldest)
        .filter(|answer| {
            seen.insert((
                answer.scope.clone(),
                answer.method.clone(),
                answer.key.clone(),
            ))
        })
        .take(IDEMPOTENCY_ENTRIES)
        .collect();
    kept.reverse();
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(key: &str, at: DateTime<Utc>) -> IdempotentAnswer {
        IdempotentAnswer {
            scope: "peer-a".into(),
            method: "peer.run_task".into(),
            key: key.into(),
            answered_at: at,
            result: serde_json::json!({ "key": key }),
        }
    }

    #[test]
    fn answers_survive_a_reload_and_old_or_excess_ones_are_dropped() {
        let directory = tempfile::TempDir::new().unwrap();
        let store = IdempotencyStore::in_dir(directory.path());
        let now = Utc::now();
        store
            .append(&answer("old", now - Duration::hours(25)))
            .unwrap();
        store
            .append(&answer("k1", now - Duration::minutes(5)))
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(store.path())
            .unwrap()
            .write_all(b"{\"torn\n")
            .unwrap();

        let loaded = store.load_and_compact(now).unwrap();

        assert_eq!(loaded, vec![answer("k1", now - Duration::minutes(5))]);
        assert_eq!(
            store.load_and_compact(now).unwrap(),
            loaded,
            "the compacted file reloads the same"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn the_newest_answers_are_kept_up_to_the_bound() {
        let now = Utc::now();
        let answers: Vec<_> = (0..IDEMPOTENCY_ENTRIES + 5)
            .map(|index| {
                answer(
                    &format!("k{index}"),
                    now - Duration::seconds((IDEMPOTENCY_ENTRIES + 5 - index) as i64),
                )
            })
            .collect();
        let kept = kept(answers, now);
        assert_eq!(kept.len(), IDEMPOTENCY_ENTRIES);
        assert_eq!(kept[0].key, "k5");
        assert_eq!(
            kept.last().unwrap().key,
            format!("k{}", IDEMPOTENCY_ENTRIES + 4)
        );
    }
}
