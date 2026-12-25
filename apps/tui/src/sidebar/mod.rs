//! Loads what the sidebar shows — the opened directory's files, its git
//! changes, and one file's diff — off the UI thread.
//!
//! WHY a worker: `git ls-files` over a large checkout or a long diff can
//! take long enough to drop frames; the reducer only queues a request and
//! applies the result a later tick polls.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

use koteli_application::project_context::{ChangeKind, ProjectContext};

/// Requests queued ahead of the worker; a full queue is reported to the
/// user rather than growing.
const REQUEST_CAPACITY: usize = 8;
/// Results waiting for the UI to poll; the worker blocks past this.
const RESULT_CAPACITY: usize = 8;

/// What to load, and for which directory `root` of which `project`, whose
/// ignore rules hold in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarRequest {
    Files {
        project: PathBuf,
        root: PathBuf,
    },
    Changes {
        project: PathBuf,
        root: PathBuf,
    },
    Diff {
        project: PathBuf,
        root: PathBuf,
        target: String,
    },
}

/// A finished load, tagged with what it was for so a result for a root or
/// file that is no longer shown can be dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarResult {
    Files {
        root: PathBuf,
        entries: Vec<(String, bool)>,
    },
    Changes {
        root: PathBuf,
        result: Result<Vec<(String, ChangeKind)>, String>,
    },
    Diff {
        root: PathBuf,
        target: String,
        result: Result<(String, bool), String>,
    },
}

/// Owns the loader thread: started on the first request, stopped and
/// joined on drop.
#[derive(Default)]
pub struct SidebarService {
    worker: Option<Worker>,
}

struct Worker {
    requests: Option<mpsc::SyncSender<SidebarRequest>>,
    results: mpsc::Receiver<SidebarResult>,
    cancelled: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl SidebarService {
    /// Queue `request`; `false` when the queue is full or the worker died.
    pub fn request(&mut self, request: SidebarRequest) -> bool {
        let worker = self.worker.get_or_insert_with(Worker::spawn);
        worker
            .requests
            .as_ref()
            .is_some_and(|requests| requests.try_send(request).is_ok())
    }

    /// Every finished load since the last poll.
    pub fn poll(&mut self) -> Vec<SidebarResult> {
        self.worker
            .as_ref()
            .map(|worker| worker.results.try_iter().collect())
            .unwrap_or_default()
    }
}

impl Worker {
    fn spawn() -> Self {
        let (requests, request_rx) = mpsc::sync_channel(REQUEST_CAPACITY);
        let (result_tx, results) = mpsc::sync_channel(RESULT_CAPACITY);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let handle = thread::Builder::new()
            .name("koteli-sidebar".into())
            .spawn(move || {
                for request in request_rx {
                    // WHY: queued loads are worthless once the TUI is
                    // closing; skipping them keeps exit prompt.
                    if worker_cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    // WHY stop on a failed send: the UI dropped the
                    // receiver, so nobody will read another result.
                    if result_tx.send(load(request)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|error| tracing::warn!(%error, "sidebar loader did not start"))
            .ok();
        Self {
            requests: Some(requests),
            results,
            cancelled,
            handle,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing the request channel ends the worker's loop; draining the
        // results unblocks a send it may be waiting in.
        self.cancelled.store(true, Ordering::Release);
        self.requests.take();
        while self.results.try_recv().is_ok() {}
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            tracing::warn!("sidebar loader panicked");
        }
    }
}

fn load(request: SidebarRequest) -> SidebarResult {
    match request {
        SidebarRequest::Files { project, root } => {
            let entries = ProjectContext::in_folder(&project, &root)
                .entries()
                .into_iter()
                .map(|entry| (entry.target, entry.is_directory))
                .collect();
            SidebarResult::Files { root, entries }
        }
        SidebarRequest::Changes { project, root } => {
            let result = ProjectContext::in_folder(&project, &root)
                .working_tree_changes()
                .map(|changes| {
                    changes
                        .into_iter()
                        .map(|change| (change.target, change.kind))
                        .collect()
                })
                .map_err(|error| error.to_string());
            SidebarResult::Changes { root, result }
        }
        SidebarRequest::Diff {
            project,
            root,
            target,
        } => {
            let result = ProjectContext::in_folder(&project, &root)
                .file_diff(&target)
                .map(|diff| (diff.text, diff.truncated))
                .map_err(|error| error.to_string());
            SidebarResult::Diff {
                root,
                target,
                result,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(service: &mut SidebarService) -> SidebarResult {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(result) = service.poll().into_iter().next() {
                return result;
            }
            assert!(Instant::now() < deadline, "no sidebar result");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn files_load_off_thread_for_the_requested_root() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/main.rs"), "fn main() {}").unwrap();
        let mut service = SidebarService::default();

        assert!(service.request(SidebarRequest::Files {
            project: root.path().to_path_buf(),
            root: root.path().to_path_buf(),
        }));
        let SidebarResult::Files {
            root: loaded,
            entries,
        } = wait_for(&mut service)
        else {
            panic!("not a files result");
        };

        assert_eq!(loaded, root.path());
        assert!(
            entries.contains(&("src/main.rs".to_string(), false)),
            "{entries:?}"
        );
        assert!(entries.contains(&("src".to_string(), true)), "{entries:?}");
    }

    #[test]
    fn changes_outside_git_report_an_error_not_an_empty_list() {
        let root = tempfile::tempdir().unwrap();
        let mut service = SidebarService::default();

        service.request(SidebarRequest::Changes {
            project: root.path().to_path_buf(),
            root: root.path().to_path_buf(),
        });

        assert_eq!(
            wait_for(&mut service),
            SidebarResult::Changes {
                root: root.path().to_path_buf(),
                result: Err("not a git repository".into()),
            }
        );
    }

    #[test]
    fn dropping_the_service_joins_its_worker() {
        let root = tempfile::tempdir().unwrap();
        let mut service = SidebarService::default();
        for _ in 0..REQUEST_CAPACITY {
            service.request(SidebarRequest::Files {
                project: root.path().to_path_buf(),
                root: root.path().to_path_buf(),
            });
        }
        // WHY no assertion: the test fails by hanging if drop cannot stop a
        // worker blocked on a full result channel.
        drop(service);
    }
}
