//! Where a chat turn runs, as the model sees it.
//!
//! WHY: the model owns turn *state* — busy flags, retry staging, footers — but
//! not the loop that produces it. Production turns run inside the daemon, which
//! executes every tool; tests run the core agent in this process against fake
//! backends. Both hand back the same event stream and result, so the model's
//! state machine is exercised identically either way.

use std::sync::{Arc, OnceLock};

use koteli_core::chat::{ChatConfig, ChatEvent, FailedTurn};
use koteli_core::tool::ChatMessage;
use koteli_shared::context::ContextManifest;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use super::AgentTurnResult;

/// What one turn runs.
pub(crate) enum TurnInput {
    /// New messages appended to the history.
    Fresh(Vec<ChatMessage>),
    /// A turn that failed earlier, replayed against the same history.
    Retry(FailedTurn),
}

/// Everything one turn needs from the model.
pub(crate) struct TurnRequest {
    /// The conversation before this turn.
    pub(crate) history: Vec<ChatMessage>,
    pub(crate) input: TurnInput,
    /// Prompt, destructive-tool policy, and limits for this turn.
    pub(crate) config: ChatConfig,
    /// Manifest of the previous provider call, so this turn's first call can
    /// report what changed.
    pub(crate) previous_manifest: Option<ContextManifest>,
    /// Conversation identity: how the daemon resolves and cancels the turn.
    pub(crate) conversation_id: String,
    /// Profile whose model answers instead of the role's (`/models`).
    pub(crate) model_profile: Option<String>,
    /// `provider/model` that answers instead (`/models`, I-082 S8).
    pub(crate) model: Option<String>,
    /// The conversation's unattended mode from this turn on (`/unattended`);
    /// absent, the daemon keeps the stored one.
    pub(crate) unattended: Option<koteli_protocol::UnattendedMode>,
    /// A skill the user ran with `/<name>` (ADR-0020), whose text the
    /// daemon gives the turn.
    pub(crate) skill: Option<String>,
}

/// A running turn.
pub(crate) struct TurnStream {
    /// Every step, ending in `Done` or `Error`.
    pub(crate) events: mpsc::Receiver<ChatEvent>,
    /// The conversation once the turn ends; dropped unsent when the turn's
    /// driver dies, which the model reads as "fall back to the pre-turn state".
    pub(crate) result: oneshot::Receiver<AgentTurnResult>,
    /// Drives the turn; aborting it stops this client's part of the turn.
    pub(crate) task: JoinHandle<()>,
    /// The turn's run in the daemon, set once it runs there.
    pub(crate) run: StartedRun,
}

/// Names the daemon's run of a turn as soon as it started.
///
/// WHY not only in the turn's result: a stop drops the result, and `/undo`
/// must still name the turn to take its files back (T-495).
pub(crate) type StartedRun = Arc<OnceLock<String>>;

/// What took a message sent into a running turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SteerOutcome {
    /// The turn takes it at its next model call; a
    /// [`ChatEvent::MessageJoined`] with its id says when.
    Turn,
    /// A running task the turn delegated took it (I-063), naming the task
    /// when one worker did; it never joins the turn.
    Task(Option<String>),
    /// Nothing took it: no turn running, one ending, or a daemon that
    /// cannot. It waits for the next turn.
    Refused,
}

/// Starts turns somewhere the model does not need to know about.
pub(crate) trait TurnLauncher: Send + Sync {
    /// Start `request`. Must be called inside a Tokio runtime.
    fn launch(&self, request: TurnRequest) -> TurnStream;

    /// Send `messages` into `conversation_id`'s running turn as `id`; the
    /// answer arrives on the returned channel, dropped unsent counting as
    /// refused. `None` where turns cannot take a message while they run, as
    /// in process: it waits for the next turn. Must be called inside a
    /// Tokio runtime.
    fn steer(
        &self,
        _conversation_id: String,
        _id: String,
        _messages: Vec<ChatMessage>,
    ) -> Option<oneshot::Receiver<SteerOutcome>> {
        None
    }

    /// Whether a turn this launcher started keeps running after the client
    /// exits: true where the daemon runs it (ADR-0015), false in process.
    fn outlives_client(&self) -> bool {
        false
    }
}
