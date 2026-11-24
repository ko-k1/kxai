//! Notices the daemon adds to a conversation outside any turn (ADR-0017):
//! how a task it resumed ended, or that a task waits for the human's
//! approval.

use koteli_shared::event::Event;
use tracing::{info, warn};

use super::conversations::{self, ConversationStore, NoticePlaced};
use crate::daemon::EventService;

/// Adds notices to stored conversations and tells their clients.
#[derive(Clone)]
pub(crate) struct NoticeBoard {
    store: ConversationStore,
    events: EventService,
}

impl NoticeBoard {
    pub(crate) fn new(store: ConversationStore, events: EventService) -> Self {
        Self { store, events }
    }

    /// Add `text` to conversation `session` as a notice, then publish
    /// `ConversationNoticeAdded` once it is stored. Failures are logged:
    /// nothing waits on a notice.
    pub(crate) async fn post(&self, session: &str, text: String) {
        let store = self.store.clone();
        let id = session.to_owned();
        let placed = tokio::task::spawn_blocking(move || {
            store.append_notice(&id, conversations::task_notice(text))
        })
        .await;
        match placed {
            Ok(Ok(placed)) => {
                info!(conversation = %session, ?placed, "added a task notice");
                if placed == NoticePlaced::Queued {
                    self.wait_for_turn_end(session).await;
                }
                let event = Event::ConversationNoticeAdded {
                    session: session.to_owned(),
                };
                if let Err(error) = self.events.publish(event).await {
                    warn!(conversation = %session, %error, "could not announce a task notice");
                }
            }
            Ok(Err(error)) => {
                warn!(conversation = %session, %error, "could not add a task notice");
            }
            Err(error) => {
                warn!(conversation = %session, %error, "could not add a task notice");
            }
        }
    }

    /// Wait until no turn runs in conversation `session`, so a notice held
    /// for its turn is stored before clients are told to reload it.
    ///
    /// WHY bounded: a turn that never ends (a lost record) must not keep the
    /// caller forever; the notice is then announced as it stands.
    async fn wait_for_turn_end(&self, session: &str) {
        const POLL: std::time::Duration = std::time::Duration::from_secs(1);
        const LONGEST: std::time::Duration = std::time::Duration::from_secs(60 * 60);
        let deadline = tokio::time::Instant::now() + LONGEST;
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(POLL).await;
            let store = self.store.clone();
            let id = session.to_owned();
            let running = tokio::task::spawn_blocking(move || {
                store.load(&id).map(|(record, _)| {
                    record.last_outcome == Some(koteli_protocol::ConversationOutcome::Running)
                })
            })
            .await;
            if !matches!(running, Ok(Ok(true))) {
                return;
            }
        }
    }
}
