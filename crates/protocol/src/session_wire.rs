//! The `session.*` spelling of the methods that address a session.
//!
//! A **session** is the unit of work a user opens, resumes, and deletes; its
//! **conversation** is the user-and-model chat inside it; a **run** is one
//! turn executing in the daemon. The wire said `conversation_id` for the
//! session and `session_id` for the run; the `session.*` methods say
//! `session_id` and `run_id`.
//!
//! WHY a translation and not a second set of types: for one migration
//! release the daemon answers both spellings and a client speaks the old one
//! to an older daemon. A session's own types (`SessionSummary`,
//! `SessionSendParams`, …) speak the `session.*` shape; a run's types
//! (`ChatSession*`, `ChatAgent*`) still speak the old one until the old
//! names go. [`request_is_session_shaped`] and [`result_is_session_shaped`]
//! say which, per method, so each side renames only what its types do not
//! already say. The old names and this module go once that release is out
//! (`docs/migrations/2026-12-session-namespace.md`).
//!
//! The renames are by explicit path, never recursive: messages and provider
//! state carry arbitrary JSON whose keys are not the wire's.

use serde_json::{Map, Value};

use crate::RpcMethod;

/// The `session.*` method that replaces `legacy`, or `None` for a method
/// that keeps its name.
pub const fn session_method(legacy: RpcMethod) -> Option<RpcMethod> {
    Some(match legacy {
        RpcMethod::ConversationCreate => RpcMethod::SessionCreate,
        RpcMethod::ConversationList => RpcMethod::SessionList,
        RpcMethod::ConversationGet => RpcMethod::SessionMessages,
        RpcMethod::ConversationSend => RpcMethod::SessionSend,
        RpcMethod::ConversationCompact => RpcMethod::SessionCompact,
        RpcMethod::ConversationRename => RpcMethod::SessionRename,
        RpcMethod::ConversationDelete => RpcMethod::SessionDelete,
        RpcMethod::ConversationPermissions => RpcMethod::SessionPermissions,
        RpcMethod::ChatSessionAttach => RpcMethod::SessionAttach,
        RpcMethod::ChatSessionCancel => RpcMethod::SessionCancel,
        RpcMethod::ChatSessionGet | RpcMethod::ChatSessionResolve => RpcMethod::SessionRun,
        RpcMethod::ChatAgentConfirm => RpcMethod::SessionConfirm,
        RpcMethod::ChatAgentInput => RpcMethod::SessionInput,
        RpcMethod::ChatAgentUndo => RpcMethod::SessionUndo,
        RpcMethod::ChatAgentStart => RpcMethod::SessionImport,
        _ => return None,
    })
}

/// Whether `method` is a `session.*` method.
pub const fn is_session_method(method: RpcMethod) -> bool {
    matches!(
        method,
        RpcMethod::SessionCreate
            | RpcMethod::SessionList
            | RpcMethod::SessionMessages
            | RpcMethod::SessionSend
            | RpcMethod::SessionCompact
            | RpcMethod::SessionRename
            | RpcMethod::SessionDelete
            | RpcMethod::SessionPermissions
            | RpcMethod::SessionAttach
            | RpcMethod::SessionCancel
            | RpcMethod::SessionRun
            | RpcMethod::SessionConfirm
            | RpcMethod::SessionInput
            | RpcMethod::SessionUndo
            | RpcMethod::SessionImport
    )
}

/// Whether the Rust type of `legacy`'s request speaks the `session.*`
/// shape (a session's own types) rather than the old one (a run's types).
pub const fn request_is_session_shaped(legacy: RpcMethod) -> bool {
    matches!(
        legacy,
        RpcMethod::ConversationCreate
            | RpcMethod::ConversationList
            | RpcMethod::ConversationGet
            | RpcMethod::ConversationSend
            | RpcMethod::ConversationCompact
            | RpcMethod::ConversationRename
            | RpcMethod::ConversationDelete
            | RpcMethod::ConversationPermissions
    )
}

/// Whether the Rust type of `legacy`'s answer speaks the `session.*` shape.
///
/// WHY not [`request_is_session_shaped`]: `conversation.send` takes a
/// session's params but answers with a started run, a run's type.
pub const fn result_is_session_shaped(legacy: RpcMethod) -> bool {
    request_is_session_shaped(legacy) && !matches!(legacy, RpcMethod::ConversationSend)
}

/// Whether `method` addresses a run, and so takes `run_id` — or a
/// `session_id` the daemon resolves to the session's newest run.
///
/// `session.run` is not one: by `session_id` it answers the session's newest
/// run itself, by `run_id` that run.
pub const fn addresses_a_run(method: RpcMethod) -> bool {
    matches!(method, RpcMethod::SessionAttach | RpcMethod::SessionConfirm)
}

/// Request keys, `(legacy, session)`, renamed together.
fn request_keys(legacy: RpcMethod) -> &'static [(&'static str, &'static str)] {
    match legacy {
        RpcMethod::ConversationGet
        | RpcMethod::ConversationSend
        | RpcMethod::ConversationCompact
        | RpcMethod::ConversationRename
        | RpcMethod::ConversationDelete
        | RpcMethod::ConversationPermissions
        | RpcMethod::ChatSessionCancel
        | RpcMethod::ChatSessionResolve
        | RpcMethod::ChatAgentInput
        | RpcMethod::ChatAgentStart => &[("conversation_id", "session_id")],
        RpcMethod::ChatSessionAttach | RpcMethod::ChatSessionGet | RpcMethod::ChatAgentConfirm => {
            &[("session_id", "run_id")]
        }
        RpcMethod::ChatAgentUndo => &[("conversation_id", "session_id"), ("session_id", "run_id")],
        _ => &[],
    }
}

/// Rename `keys` (`(from, to)`) of `object` at once, so a key renamed away
/// and another renamed into its name never collide.
fn rename(object: &mut Map<String, Value>, keys: &[(&str, &str)]) {
    let moved: Vec<(&str, Option<Value>)> = keys
        .iter()
        .map(|(from, to)| (*to, object.remove(*from)))
        .collect();
    for (to, value) in moved {
        if let Some(value) = value {
            object.insert(to.to_owned(), value);
        }
    }
}

fn swapped<'a>(keys: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    keys.iter().map(|(from, to)| (*to, *from)).collect()
}

fn rename_in(value: &mut Value, keys: &[(&str, &str)]) {
    if let Value::Object(object) = value {
        rename(object, keys);
    }
}

/// A client's request for `legacy`, as its `session.*` method takes it.
///
/// `params` is what today's Rust parameter types serialize. `None` for a
/// method that keeps its name.
pub fn request_from_legacy(legacy: RpcMethod, mut params: Value) -> Option<(RpcMethod, Value)> {
    let method = session_method(legacy)?;
    rename_in(&mut params, request_keys(legacy));
    Some((method, params))
}

/// The legacy method and request a `session.*` request stands for.
///
/// A run-addressed method must name `run_id` by now: the daemon resolves a
/// bare `session_id` before this ([`addresses_a_run`]). `None` for a method
/// that is not `session.*`, or a run-addressed one without a `run_id`.
pub fn request_to_legacy(method: RpcMethod, mut params: Value) -> Option<(RpcMethod, Value)> {
    let legacy = match method {
        RpcMethod::SessionCreate => RpcMethod::ConversationCreate,
        RpcMethod::SessionList => RpcMethod::ConversationList,
        RpcMethod::SessionMessages => RpcMethod::ConversationGet,
        RpcMethod::SessionSend => RpcMethod::ConversationSend,
        RpcMethod::SessionCompact => RpcMethod::ConversationCompact,
        RpcMethod::SessionRename => RpcMethod::ConversationRename,
        RpcMethod::SessionDelete => RpcMethod::ConversationDelete,
        RpcMethod::SessionPermissions => RpcMethod::ConversationPermissions,
        RpcMethod::SessionCancel => RpcMethod::ChatSessionCancel,
        RpcMethod::SessionInput => RpcMethod::ChatAgentInput,
        RpcMethod::SessionUndo => RpcMethod::ChatAgentUndo,
        RpcMethod::SessionImport => RpcMethod::ChatAgentStart,
        RpcMethod::SessionAttach => RpcMethod::ChatSessionAttach,
        RpcMethod::SessionConfirm => RpcMethod::ChatAgentConfirm,
        RpcMethod::SessionRun if params.get("run_id").is_some() => RpcMethod::ChatSessionGet,
        RpcMethod::SessionRun => RpcMethod::ChatSessionResolve,
        _ => return None,
    };
    if matches!(
        legacy,
        RpcMethod::ChatSessionAttach | RpcMethod::ChatAgentConfirm
    ) {
        let Value::Object(object) = &mut params else {
            return None;
        };
        object.get("run_id")?;
        // WHY dropped: with `run_id` given, a `session_id` beside it is only
        // context, and the legacy request's `session_id` means the run.
        object.remove("session_id");
    }
    rename_in(&mut params, &swapped(request_keys(legacy)));
    Some((legacy, params))
}

/// Result keys of `legacy`, `(legacy, session)`, at the top level.
fn result_keys(legacy: RpcMethod) -> &'static [(&'static str, &'static str)] {
    match legacy {
        RpcMethod::ConversationCreate
        | RpcMethod::ConversationRename
        | RpcMethod::ConversationPermissions => &[("conversation_id", "session_id")],
        RpcMethod::ConversationSend | RpcMethod::ChatAgentStart | RpcMethod::ChatSessionGet => {
            &[("session_id", "run_id")]
        }
        RpcMethod::ChatSessionResolve => {
            &[("conversation_id", "session_id"), ("session_id", "run_id")]
        }
        RpcMethod::ConversationList => &[("conversations", "sessions")],
        _ => &[],
    }
}

/// Convert `result` between the legacy shape and the `session.*` shape;
/// `to_session` says which way.
fn convert_result(legacy: RpcMethod, result: &mut Value, to_session: bool) {
    let summary_keys: &[(&str, &str)] = &[("conversation_id", "session_id")];
    let flip = |keys: &[(&'static str, &'static str)]| {
        if to_session {
            keys.to_vec()
        } else {
            swapped(keys)
        }
    };
    let Value::Object(object) = result else {
        return;
    };
    match legacy {
        RpcMethod::ConversationGet | RpcMethod::ConversationCompact => {
            if let Some(summary) = object.get_mut("summary") {
                rename_in(summary, &flip(summary_keys));
            }
        }
        RpcMethod::ConversationList => {
            rename(object, &flip(result_keys(legacy)));
            let list = if to_session {
                "sessions"
            } else {
                "conversations"
            };
            for name in [list, "unreadable"] {
                if let Some(Value::Array(items)) = object.get_mut(name) {
                    for item in items {
                        rename_in(item, &flip(summary_keys));
                    }
                }
            }
        }
        _ => rename(object, &flip(result_keys(legacy))),
    }
}

/// The daemon's answer to `legacy`, as its `session.*` method returns it.
pub fn result_from_legacy(legacy: RpcMethod, mut result: Value) -> Value {
    convert_result(legacy, &mut result, true);
    result
}

/// A `session.*` answer, in the legacy shape today's Rust types decode.
pub fn result_to_legacy(legacy: RpcMethod, mut result: Value) -> Value {
    convert_result(legacy, &mut result, false);
    result
}

/// A `chat_session.attach` delta frame, as `session.attach` streams it: the
/// run is `run_id`.
pub fn delta_frame_from_legacy(mut frame: Value) -> Value {
    rename_in(&mut frame, &[("session_id", "run_id")]);
    frame
}

/// A `session.attach` delta frame, in the legacy shape
/// [`crate::ChatSessionDeltaFrame`] decodes.
pub fn delta_frame_to_legacy(mut frame: Value) -> Value {
    rename_in(&mut frame, &[("run_id", "session_id")]);
    frame
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        ChatAgentConfirmParams, ChatAgentUndoParams, ChatConfirmationAction, SessionListResult,
        SessionSummary,
    };

    const LEGACY: [RpcMethod; 16] = [
        RpcMethod::ConversationCreate,
        RpcMethod::ConversationList,
        RpcMethod::ConversationGet,
        RpcMethod::ConversationSend,
        RpcMethod::ConversationCompact,
        RpcMethod::ConversationRename,
        RpcMethod::ConversationDelete,
        RpcMethod::ConversationPermissions,
        RpcMethod::ChatSessionAttach,
        RpcMethod::ChatSessionCancel,
        RpcMethod::ChatSessionGet,
        RpcMethod::ChatSessionResolve,
        RpcMethod::ChatAgentConfirm,
        RpcMethod::ChatAgentInput,
        RpcMethod::ChatAgentUndo,
        RpcMethod::ChatAgentStart,
    ];

    /// Every renamed method has a `session.*` name, and the methods that
    /// keep theirs (a raw provider stream, status) have none.
    #[test]
    fn every_session_method_names_the_method_it_replaces() {
        for legacy in LEGACY {
            let method = session_method(legacy).unwrap();
            assert!(is_session_method(method), "{legacy}");
            assert!(method.as_str().starts_with("session."), "{method}");
        }
        assert_eq!(session_method(RpcMethod::ChatSessionStart), None);
        assert_eq!(session_method(RpcMethod::DaemonStatus), None);
        assert_eq!(session_method(RpcMethod::SessionList), None);
    }

    /// A request goes to its `session.*` spelling and back unchanged, for
    /// every renamed method (the run-addressed ones by `run_id`).
    #[test]
    fn requests_round_trip_through_the_session_spelling() {
        let requests = [
            (
                RpcMethod::ConversationGet,
                json!({"conversation_id": "s1", "offset": 2}),
            ),
            (
                RpcMethod::ConversationSend,
                json!({"conversation_id": "s1", "root": "."}),
            ),
            (
                RpcMethod::ConversationDelete,
                json!({"conversation_id": "s1"}),
            ),
            (
                RpcMethod::ChatSessionAttach,
                json!({"session_id": "r1", "cursor": 3}),
            ),
            (RpcMethod::ChatSessionGet, json!({"session_id": "r1"})),
            (
                RpcMethod::ChatSessionResolve,
                json!({"conversation_id": "s1"}),
            ),
            (
                RpcMethod::ChatSessionCancel,
                json!({"conversation_id": "s1"}),
            ),
            (
                RpcMethod::ChatAgentInput,
                json!({"conversation_id": "s1", "call_id": "c", "input": "y"}),
            ),
            (
                RpcMethod::ChatAgentStart,
                json!({"conversation_id": "s1", "history": []}),
            ),
            (RpcMethod::ConversationList, Value::Null),
        ];
        for (legacy, params) in requests {
            let (method, current) = request_from_legacy(legacy, params.clone()).unwrap();
            let (back, restored) = request_to_legacy(method, current).unwrap();
            assert_eq!((back, restored), (legacy, params), "{legacy}");
        }
    }

    /// The two ids trade names in one request without colliding: undo
    /// names the session and the run whose turn it takes back.
    #[test]
    fn undo_names_the_session_and_the_run() {
        let legacy = serde_json::to_value(ChatAgentUndoParams {
            conversation_id: "s1".into(),
            session_id: "r1".into(),
        })
        .unwrap();

        let (method, current) = request_from_legacy(RpcMethod::ChatAgentUndo, legacy).unwrap();

        assert_eq!(method, RpcMethod::SessionUndo);
        assert_eq!(current, json!({"session_id": "s1", "run_id": "r1"}));
    }

    /// `session.confirm` and `session.attach` take the run; a bare session
    /// id is left for the daemon to resolve, and a session id beside the run
    /// is context only.
    #[test]
    fn a_run_addressed_request_needs_its_run() {
        let confirm = serde_json::to_value(ChatAgentConfirmParams {
            session_id: "r1".into(),
            confirmation_id: "call-1".into(),
            action: ChatConfirmationAction::AllowOnce,
        })
        .unwrap();
        let (method, current) =
            request_from_legacy(RpcMethod::ChatAgentConfirm, confirm.clone()).unwrap();
        assert_eq!(method, RpcMethod::SessionConfirm);
        assert_eq!(current["run_id"], "r1");

        assert_eq!(
            request_to_legacy(
                RpcMethod::SessionConfirm,
                json!({"session_id": "s1", "confirmation_id": "call-1"})
            ),
            None,
            "a bare session id is the daemon's to resolve"
        );
        let mut both = current.clone();
        both["session_id"] = json!("s1");
        assert_eq!(
            request_to_legacy(RpcMethod::SessionConfirm, both),
            Some((RpcMethod::ChatAgentConfirm, confirm))
        );
        assert_eq!(
            request_to_legacy(RpcMethod::SessionRun, json!({"session_id": "s1"})).map(|(m, _)| m),
            Some(RpcMethod::ChatSessionResolve)
        );
        assert_eq!(
            request_to_legacy(RpcMethod::SessionRun, json!({"run_id": "r1"})).map(|(m, _)| m),
            Some(RpcMethod::ChatSessionGet)
        );
    }

    fn summary() -> SessionSummary {
        SessionSummary {
            session_id: "s1".into(),
            title: Some("t".into()),
            created_at: String::new(),
            updated_at: String::new(),
            message_count: 2,
            last_outcome: None,
            retry_available: false,
            unattended: None,
            size_bytes: 0,
            awaiting: None,
            destructive_allowed: false,
        }
    }

    /// A list's type speaks the session shape; its legacy shape names
    /// `conversations`, each by `conversation_id`, and comes back unchanged.
    #[test]
    fn a_list_speaks_sessions_and_its_legacy_shape_round_trips() {
        let listed = SessionListResult {
            sessions: vec![summary()],
            unreadable: vec![crate::SessionUnreadable {
                session_id: "bad".into(),
                reason: "damaged".into(),
            }],
        };
        let current = serde_json::to_value(&listed).unwrap();

        let legacy = result_to_legacy(RpcMethod::ConversationList, current.clone());

        assert!(result_is_session_shaped(RpcMethod::ConversationList));
        assert_eq!(current["sessions"][0]["session_id"], "s1");
        assert_eq!(legacy["conversations"][0]["conversation_id"], "s1");
        assert_eq!(legacy["unreadable"][0]["conversation_id"], "bad");
        assert!(legacy.get("sessions").is_none());
        let back: SessionListResult =
            serde_json::from_value(result_from_legacy(RpcMethod::ConversationList, legacy))
                .unwrap();
        assert_eq!(back, listed);
    }

    /// A page renames only its summary's id: a message's own JSON is never
    /// touched, whatever keys it holds.
    #[test]
    fn a_page_renames_its_summary_and_leaves_messages_alone() {
        let current = json!({
            "summary": serde_json::to_value(summary()).unwrap(),
            "messages": [{"role": "user", "content": "x", "conversation_id": "kept"}],
            "offset": 0
        });

        let legacy = result_to_legacy(RpcMethod::ConversationGet, current.clone());

        assert_eq!(legacy["summary"]["conversation_id"], "s1");
        assert_eq!(legacy["messages"][0]["conversation_id"], "kept");
        assert_eq!(
            result_from_legacy(RpcMethod::ConversationGet, legacy),
            current
        );
    }

    /// A session's methods speak the session shape both ways, except a
    /// send's answer (a started run); a run's methods speak the old shape.
    #[test]
    fn each_method_says_which_shape_its_types_speak() {
        for legacy in LEGACY {
            let session_family = matches!(
                session_method(legacy),
                Some(
                    RpcMethod::SessionCreate
                        | RpcMethod::SessionList
                        | RpcMethod::SessionMessages
                        | RpcMethod::SessionSend
                        | RpcMethod::SessionCompact
                        | RpcMethod::SessionRename
                        | RpcMethod::SessionDelete
                        | RpcMethod::SessionPermissions
                )
            );
            assert_eq!(
                request_is_session_shaped(legacy),
                session_family,
                "{legacy}"
            );
            assert_eq!(
                result_is_session_shaped(legacy),
                session_family && legacy != RpcMethod::ConversationSend,
                "{legacy}"
            );
        }
    }

    /// A run's state names the session and the run apart.
    #[test]
    fn a_resolved_run_names_the_session_and_the_run() {
        let legacy = json!({
            "conversation_id": "s1", "session_id": "r1", "status": "running",
            "next_cursor": 4, "oldest_cursor": 0, "interrupted": false,
            "request": {"messages": [], "request_context": {"conversation_id": "s1"}}
        });

        let current = result_from_legacy(RpcMethod::ChatSessionResolve, legacy.clone());

        assert_eq!(current["session_id"], "s1");
        assert_eq!(current["run_id"], "r1");
        assert_eq!(
            current["request"]["request_context"]["conversation_id"], "s1",
            "nested request JSON is not the wire's to rename"
        );
        assert_eq!(
            result_to_legacy(RpcMethod::ChatSessionResolve, current),
            legacy
        );
    }

    /// A started turn and a streamed delta name their run `run_id`.
    #[test]
    fn a_started_turn_and_its_deltas_name_the_run() {
        let started = json!({"session_id": "r1", "next_cursor": 0, "status": "running"});
        let current = result_from_legacy(RpcMethod::ConversationSend, started.clone());
        assert_eq!(current["run_id"], "r1");
        assert!(current.get("session_id").is_none());
        assert_eq!(
            result_to_legacy(RpcMethod::ConversationSend, current),
            started
        );

        let frame = json!({"request_id": 1, "session_id": "r1", "cursor": 0, "content": "hi"});
        let current = delta_frame_from_legacy(frame.clone());
        assert_eq!(current["run_id"], "r1");
        assert_eq!(delta_frame_to_legacy(current), frame);
    }
}
