//! State deltas: the small, ordered updates a delegated task's root hears
//! while the task runs (ADR-0013, slice AO5).
//!
//! The system derives every delta from a journaled event; an agent's own
//! report never becomes one. A delta is a notification, not proof: evidence
//! references point at what the runtime recorded, and the root still reads
//! the outcome from the runtime.

use koteli_shared::event::{ApprovalState, Event};
use koteli_shared::id::{AgentId, CommitId, TaskId};

/// How a delta reaches the root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaKind {
    /// Routine progress; batched.
    Progress,
    /// Failures, rejections, rollbacks, conflicts, denials; immediate.
    Critical,
    /// A record of what an outcome rests on; delivered with progress.
    Evidence,
}

/// What a delta's outcome rests on, as the runtime recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceRef {
    Commit { id: CommitId, agent: AgentId },
    Proposal { task: TaskId, files: Vec<String> },
    Check { name: String, passed: bool },
}

/// One delta, numbered for its root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateDelta {
    /// 1-based order among this root's deltas.
    pub seq: u64,
    /// The journal cursor of the event: the state version it reports.
    pub version: u64,
    /// The journal cursor the root started following at.
    pub base: u64,
    pub kind: DeltaKind,
    pub evidence: Option<EvidenceRef>,
}

/// The delta `event` makes, or `None` for noise no root needs.
///
/// WHY exhaustive: a new event variant must be classified on purpose; a
/// wildcard would file a new failure under routine progress.
pub fn classify(event: &Event) -> Option<(DeltaKind, Option<EvidenceRef>)> {
    use DeltaKind::{Critical, Evidence, Progress};
    let classified = match event {
        // Per-token, telemetry, and bookkeeping events would flood the root.
        Event::AIThinkToken { .. }
        | Event::LLMCallCompleted { .. }
        | Event::Tick
        | Event::TaskCreated(_)
        | Event::TaskStarted(_) => return None,
        // WHY not a delta: the audit trail records what the events below
        // already report (a refused child's `TaskFailed`, a denied
        // approval, a tool error); classifying it too would repeat them.
        Event::SecurityDecision(_) => return None,

        Event::TaskFailed(..)
        | Event::TaskCompleted(_, Err(_))
        | Event::AgentFailed(..)
        | Event::CommitRejected { .. }
        | Event::RollbackInitiated(_)
        | Event::ConflictDetected(_) => (Critical, None),
        Event::AgentNodeApproval { state, .. } => match state {
            ApprovalState::Denied => (Critical, None),
            ApprovalState::Pending | ApprovalState::Approved => (Progress, None),
        },
        Event::BuildFailed(name, _) | Event::TestFailed(name, _) => (
            Critical,
            Some(EvidenceRef::Check {
                name: name.clone(),
                passed: false,
            }),
        ),

        Event::CommitAccepted { id, agent } => (
            Evidence,
            Some(EvidenceRef::Commit {
                id: *id,
                agent: *agent,
            }),
        ),
        Event::ChangeProposed(proposal) => (
            Evidence,
            Some(EvidenceRef::Proposal {
                task: proposal.task_id,
                files: proposal
                    .changes
                    .iter()
                    .map(|change| change.path.clone())
                    .collect(),
            }),
        ),
        Event::BuildPassed(name) | Event::TestPassed(name) => (
            Evidence,
            Some(EvidenceRef::Check {
                name: name.clone(),
                passed: true,
            }),
        ),

        Event::TaskCompleted(_, Ok(()))
        | Event::TaskBlocked(..)
        | Event::AgentSpawned(_)
        | Event::AgentReady(_)
        | Event::AgentCompleted(_)
        | Event::AgentNodeSpawned { .. }
        | Event::AgentNodeThinking { .. }
        | Event::AgentNodeToolCall { .. }
        | Event::AgentNodeOutput { .. }
        | Event::AgentNodeMessage { .. }
        | Event::AgentNodeControl { .. }
        | Event::AgentLifecycleChanged { .. }
        | Event::TaskStale { .. }
        | Event::TaskStaleByChat { .. }
        | Event::TaskAssumptionInvalidated { .. }
        | Event::ChatTurnStarted { .. }
        | Event::ChatTurnAwaiting { .. }
        | Event::ChatTurnEnded { .. }
        | Event::ConversationNoticeAdded { .. }
        | Event::AIThinkStarted { .. }
        | Event::AIThinkCompleted { .. }
        | Event::SnapshotCreated(_)
        | Event::BuildStarted(_)
        | Event::SchemaChanged(_)
        | Event::InterfaceChanged(_)
        | Event::OwnershipChanged(_)
        | Event::LockAcquired(..)
        | Event::LockReleased(_)
        | Event::ResourceWarning(_) => (Progress, None),
    };
    Some(classified)
}

/// The deltas one root has heard, in journal order.
///
/// WHY cursors: the journal numbers every event once, so a cursor at or
/// below the last one admitted is a duplicate or arrived out of order, and
/// a cursor below `base` predates what the root asked to follow.
#[derive(Debug, Clone)]
pub struct DeltaLog {
    base: u64,
    last: Option<u64>,
    seq: u64,
    missed: u64,
    evidence: Vec<EvidenceRef>,
}

impl DeltaLog {
    /// A log for a root that follows the journal from cursor `base`.
    pub fn new(base: u64) -> Self {
        Self {
            base,
            last: None,
            seq: 0,
            missed: 0,
            evidence: Vec::new(),
        }
    }

    /// The delta for `event` at journal cursor `cursor`, or `None` when it is
    /// noise, already admitted, out of order, or before `base`.
    pub fn admit(&mut self, cursor: u64, event: &Event) -> Option<StateDelta> {
        if cursor < self.base || self.last.is_some_and(|last| cursor <= last) {
            return None;
        }
        let (kind, evidence) = classify(event)?;
        self.last = Some(cursor);
        self.seq += 1;
        if let Some(reference) = &evidence
            && !self.evidence.contains(reference)
        {
            self.evidence.push(reference.clone());
        }
        Some(StateDelta {
            seq: self.seq,
            version: cursor,
            base: self.base,
            kind,
            evidence,
        })
    }

    /// Record that the journal no longer held cursors `from..to`, so the root
    /// resynchronized at `to`; returns how many events it missed.
    pub fn resynced(&mut self, from: u64, to: u64) -> u64 {
        let missed = to.saturating_sub(from);
        self.missed = self.missed.saturating_add(missed);
        missed
    }

    /// Distinct evidence, in the order it was first heard.
    pub fn evidence(&self) -> &[EvidenceRef] {
        &self.evidence
    }

    /// Events lost to retention gaps.
    pub fn missed(&self) -> u64 {
        self.missed
    }
}

#[cfg(test)]
mod tests {
    use koteli_shared::error::{AgentError, BuildError, RepoError, SystemError, TaskError};
    use koteli_shared::event::{ChangeProposal, ChangeType, FileChange};
    use koteli_shared::id::{ProposalId, SnapshotId};

    use super::*;

    fn kind(event: &Event) -> Option<DeltaKind> {
        classify(event).map(|(kind, _)| kind)
    }

    fn validation_failure() -> SystemError {
        SystemError::Task(TaskError::ValidationFailed {
            reasons: vec!["build: boom".into()],
            is_fatal: false,
        })
    }

    #[test]
    fn noise_makes_no_delta() {
        let task = TaskId::new();
        let agent = AgentId::new();
        for event in [
            Event::Tick,
            Event::TaskCreated(task),
            Event::TaskStarted(task),
            Event::AIThinkToken {
                agent_id: agent,
                task_id: task,
                token: "tok".into(),
            },
            Event::LLMCallCompleted {
                agent_id: agent,
                task_id: task,
                telemetry: Default::default(),
            },
        ] {
            assert_eq!(kind(&event), None, "{event:?}");
        }
    }

    #[test]
    fn failures_rejections_and_denials_are_critical() {
        let task = TaskId::new();
        let agent = AgentId::new();
        for event in [
            Event::TaskFailed(task, validation_failure()),
            Event::TaskCompleted(task, Err(validation_failure())),
            Event::AgentFailed(agent, AgentError::SpawnFailed("boom".into())),
            Event::CommitRejected {
                id: CommitId::new(),
                error: RepoError::FileNotFound("src/lib.rs".into()),
            },
            Event::AgentNodeApproval {
                id: agent,
                task_id: task,
                call_id: "1".into(),
                tool: "bash".into(),
                args: "{}".into(),
                state: ApprovalState::Denied,
            },
        ] {
            assert_eq!(kind(&event), Some(DeltaKind::Critical), "{event:?}");
        }
        assert_eq!(
            classify(&Event::TestFailed(
                "cargo test".into(),
                BuildError::TestFailure {
                    test: "greets".into(),
                    output: "panicked".into(),
                }
            )),
            Some((
                DeltaKind::Critical,
                Some(EvidenceRef::Check {
                    name: "cargo test".into(),
                    passed: false
                })
            )),
            "a failed check is critical and is evidence"
        );
    }

    #[test]
    fn commits_proposals_and_passed_checks_are_evidence() {
        let task = TaskId::new();
        let agent = AgentId::new();
        let commit = CommitId::new();
        assert_eq!(
            classify(&Event::CommitAccepted { id: commit, agent }),
            Some((
                DeltaKind::Evidence,
                Some(EvidenceRef::Commit { id: commit, agent })
            ))
        );
        let proposal = ChangeProposal {
            id: ProposalId::new(),
            task_id: task,
            agent_id: agent,
            based_on_snapshot: SnapshotId::new(),
            changes: vec![FileChange {
                path: "src/lib.rs".into(),
                old_hash: None,
                new_content: Vec::new(),
                change_type: ChangeType::Modify,
            }],
            reasoning: String::new(),
        };
        assert_eq!(
            classify(&Event::ChangeProposed(proposal)),
            Some((
                DeltaKind::Evidence,
                Some(EvidenceRef::Proposal {
                    task,
                    files: vec!["src/lib.rs".into()]
                })
            ))
        );
        assert_eq!(
            classify(&Event::TestPassed("cargo test".into())),
            Some((
                DeltaKind::Evidence,
                Some(EvidenceRef::Check {
                    name: "cargo test".into(),
                    passed: true
                })
            ))
        );
    }

    #[test]
    fn steps_and_successes_are_progress() {
        let task = TaskId::new();
        let agent = AgentId::new();
        for event in [
            Event::TaskCompleted(task, Ok(())),
            Event::AgentNodeThinking {
                id: agent,
                task_id: task,
                step: "plan".into(),
            },
            Event::AgentNodeApproval {
                id: agent,
                task_id: task,
                call_id: "1".into(),
                tool: "bash".into(),
                args: "{}".into(),
                state: ApprovalState::Approved,
            },
        ] {
            assert_eq!(kind(&event), Some(DeltaKind::Progress), "{event:?}");
        }
    }

    #[test]
    fn a_log_numbers_deltas_in_journal_order_from_its_base() {
        let task = TaskId::new();
        let mut log = DeltaLog::new(10);

        assert_eq!(log.admit(9, &Event::TaskCompleted(task, Ok(()))), None);
        let first = log
            .admit(10, &Event::TaskCompleted(task, Ok(())))
            .expect("a delta at the base");
        assert_eq!(log.admit(11, &Event::Tick), None, "noise takes no number");
        let second = log
            .admit(12, &Event::TaskFailed(task, validation_failure()))
            .expect("a later delta");

        assert_eq!((first.seq, first.version, first.base), (1, 10, 10));
        assert_eq!(
            (second.seq, second.version, second.kind),
            (2, 12, DeltaKind::Critical)
        );
    }

    #[test]
    fn a_log_drops_duplicates_and_reordered_events() {
        let task = TaskId::new();
        let mut log = DeltaLog::new(0);
        assert!(log.admit(5, &Event::TaskCompleted(task, Ok(()))).is_some());

        assert_eq!(log.admit(5, &Event::TaskCompleted(task, Ok(()))), None);
        assert_eq!(
            log.admit(3, &Event::TaskFailed(task, validation_failure())),
            None
        );
        assert_eq!(
            log.admit(6, &Event::TaskCompleted(task, Ok(())))
                .map(|delta| delta.seq),
            Some(2)
        );
    }

    #[test]
    fn a_log_keeps_distinct_evidence_and_counts_missed_events() {
        let agent = AgentId::new();
        let commit = Event::CommitAccepted {
            id: CommitId::new(),
            agent,
        };
        let mut log = DeltaLog::new(0);
        log.admit(1, &commit);
        log.admit(2, &commit);
        log.admit(3, &Event::BuildPassed("cargo build".into()));

        assert_eq!(log.evidence().len(), 2, "{:?}", log.evidence());
        assert_eq!(log.resynced(4, 9), 5);
        assert_eq!(log.resynced(12, 10), 0, "a resync never counts backwards");
        assert_eq!(log.missed(), 5);
    }
}
