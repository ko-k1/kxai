//! Event subscription DTOs and filter behavior.

use serde::{Deserialize, Serialize};

use koteli_shared::event::EventRecord;
use koteli_shared::id::{AgentId, TaskId};

/// One event delivered to a daemon subscription.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventFrame {
    pub subscription_id: u64,
    #[serde(default)]
    pub cursor: u64,
    pub event: EventRecord,
}

/// Why a subscription cannot continue from its requested cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventGapReason {
    HistoryUnavailable,
    CursorAhead,
}

/// Explicit terminal gap sent when retained history cannot repair a stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventGap {
    pub reason: EventGapReason,
    pub requested_cursor: u64,
    pub last_delivered_cursor: Option<u64>,
    pub oldest_available_cursor: u64,
    pub next_cursor: u64,
    pub resync_required: bool,
}

/// Gap-bearing frame on the same connection as [`EventFrame`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventGapFrame {
    pub subscription_id: u64,
    pub gap: EventGap,
}

/// Every frame that may arrive after a successful subscription response.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SubscriptionFrame {
    Event(Box<EventFrame>),
    Gap(EventGapFrame),
}

/// Extensible event subscription filter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubscribeFilter {
    pub kind: String,
    pub value: serde_json::Value,
}

impl SubscribeFilter {
    pub fn all() -> Self {
        Self {
            kind: "all".into(),
            value: serde_json::Value::Null,
        }
    }

    pub fn task(task_id: TaskId) -> Self {
        Self {
            kind: "task".into(),
            value: serde_json::to_value(task_id)
                .expect("failed to serialize TaskId for SubscribeFilter::task"),
        }
    }

    pub fn task_str(task_id: &str) -> Self {
        Self {
            kind: "task".into(),
            value: serde_json::Value::String(task_id.to_string()),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        match self.kind.as_str() {
            "all" => Ok(()),
            "task" => serde_json::from_value::<TaskId>(self.value.clone())
                .map(|_| ())
                .map_err(|error| format!("invalid task subscription filter: {error}")),
            "agent" => serde_json::from_value::<AgentId>(self.value.clone())
                .map(|_| ())
                .map_err(|error| format!("invalid agent subscription filter: {error}")),
            kind => Err(format!("unknown subscription filter kind: {kind}")),
        }
    }

    pub fn matches(&self, record: &EventRecord) -> bool {
        match self.kind.as_str() {
            "all" => true,
            "task" => {
                let filter_task_id: TaskId = match serde_json::from_value(self.value.clone()) {
                    Ok(id) => id,
                    Err(_) => return false,
                };
                record.event.task_id() == Some(filter_task_id)
            }
            "agent" => {
                let filter_agent_id: AgentId = match serde_json::from_value(self.value.clone()) {
                    Ok(id) => id,
                    Err(_) => return false,
                };
                record.agent_id == Some(filter_agent_id)
                    || record.event.agent_id() == Some(filter_agent_id)
            }
            _ => false,
        }
    }
}

/// Parameters used to open an event subscription.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubscribeParams {
    pub filter: SubscribeFilter,
    #[serde(default)]
    pub cursor: Option<u64>,
}

impl SubscribeParams {
    pub fn new(filter: SubscribeFilter) -> Self {
        Self {
            filter,
            cursor: None,
        }
    }
}

/// Result returned before subscription frames begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeResult {
    pub subscription_id: u64,
    #[serde(default)]
    pub start_cursor: u64,
}

/// Both unsubscribe shapes accepted during the compatibility window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UnsubscribeParams {
    Id { subscription_id: u64 },
    Value(u64),
}

/// Result returned after a connection-owned subscription is stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsubscribeResult {
    pub unsubscribed: u64,
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use koteli_shared::event::Event;
    use koteli_shared::id::EventId;

    fn record(agent_id: AgentId, event: Event) -> EventRecord {
        EventRecord {
            id: EventId::new(),
            timestamp: Utc::now(),
            agent_id: Some(agent_id),
            event,
            reasoning: None,
            parent_id: None,
        }
    }

    #[test]
    fn task_filter_matches_full_agent_node_stream() {
        let task_id = TaskId::new();
        let agent_id = AgentId::new();
        let filter = SubscribeFilter::task(task_id);

        for event in [
            Event::AgentNodeThinking {
                id: agent_id,
                task_id,
                step: "thinking".into(),
            },
            Event::AgentNodeToolCall {
                id: agent_id,
                task_id,
                tool: "read_file".into(),
                args: "{}".into(),
                result: "ok".into(),
                duration_ms: Some(12),
            },
            Event::AgentNodeOutput {
                id: agent_id,
                task_id,
                summary: "done".into(),
            },
            Event::AgentNodeMessage {
                id: agent_id,
                task_id,
                role: koteli_shared::event::AgentMessageRole::Human,
                content: "also check the docs".into(),
            },
            Event::AgentNodeControl {
                id: agent_id,
                task_id,
                mode: koteli_shared::event::AgentControlMode::Paused,
            },
            Event::AgentNodeApproval {
                id: agent_id,
                task_id,
                call_id: "call_1".into(),
                tool: "write_file".into(),
                args: "{}".into(),
                state: koteli_shared::event::ApprovalState::Pending,
            },
        ] {
            assert!(filter.matches(&record(agent_id, event)));
        }
    }

    #[test]
    fn validation_rejects_unknown_and_malformed_filters() {
        assert!(SubscribeFilter::all().validate().is_ok());
        assert!(
            SubscribeFilter {
                kind: "unknown".into(),
                value: serde_json::Value::Null,
            }
            .validate()
            .is_err()
        );
        assert!(
            SubscribeFilter::task_str("not-a-task-id")
                .validate()
                .is_err()
        );
    }

    #[test]
    fn legacy_event_frame_defaults_cursor_and_gap_requires_resync() {
        let agent_id = AgentId::new();
        let legacy = serde_json::to_value(EventFrame {
            subscription_id: 7,
            cursor: 0,
            event: record(agent_id, Event::Tick),
        })
        .unwrap();
        let mut legacy = legacy.as_object().unwrap().clone();
        legacy.remove("cursor");

        let decoded: EventFrame =
            serde_json::from_value(serde_json::Value::Object(legacy)).unwrap();
        assert_eq!(decoded.cursor, 0);

        let frame = SubscriptionFrame::Gap(EventGapFrame {
            subscription_id: 7,
            gap: EventGap {
                reason: EventGapReason::HistoryUnavailable,
                requested_cursor: 2,
                last_delivered_cursor: Some(1),
                oldest_available_cursor: 9,
                next_cursor: 12,
                resync_required: true,
            },
        });
        let encoded = serde_json::to_value(frame).unwrap();
        assert_eq!(encoded["gap"]["resync_required"], true);
    }
}
