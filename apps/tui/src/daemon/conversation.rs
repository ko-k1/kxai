//! Reading the conversation the daemon stores for a tab (ADR-0015).

use koteli_application::protocol_conversion::chat_message_to_core;
use koteli_client::{ClientError, DaemonClient};
use koteli_protocol::{DaemonEndpoint, ProtocolErrorCode};

use crate::model::chat::stored::StoredConversation;

/// Read the stored conversation `conversation_id`, whole.
///
/// `None` when the daemon keeps none: an older daemon without
/// `conversation.get`, or a conversation no turn has reached since the
/// daemon began keeping them.
/// The models the daemon's usable providers serve (`model.list`, I-082 S8).
pub(crate) async fn list_daemon_models(
    endpoint: DaemonEndpoint,
) -> Result<koteli_protocol::ModelListResult, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    match client
        .list_models(koteli_protocol::ModelListParams::default())
        .await
    {
        Ok(result) => Ok(result),
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::MethodNotFound),
            ..
        }) => Err("this daemon cannot list models; update kotelid".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) async fn read_stored_conversation(
    endpoint: DaemonEndpoint,
    conversation_id: String,
) -> Result<Option<StoredConversation>, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    let read = match client.session_read_all(&conversation_id).await {
        Ok(read) => read,
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::MethodNotFound | ProtocolErrorCode::NotFound),
            ..
        }) => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let retry = read
        .failed_turn
        .filter(|_| read.summary.retry_available)
        .map(|turn| {
            let prompt = turn
                .prepared
                .into_iter()
                .map(chat_message_to_core)
                .collect();
            (prompt, turn.retry_allowed)
        });
    Ok(Some(StoredConversation {
        messages: read
            .messages
            .into_iter()
            .map(chat_message_to_core)
            .collect(),
        last_outcome: read.summary.last_outcome,
        retry,
        unattended: read.summary.unattended,
    }))
}

/// What `/fork` made (I-094 S2): the copy's summary and its conversation,
/// read back from the daemon so the copy's tab holds what the daemon holds.
pub(crate) struct Forked {
    pub(crate) summary: koteli_protocol::SessionSummary,
    pub(crate) stored: StoredConversation,
}

/// Copy session `conversation_id` in the daemon (`session.fork`), titled
/// `title`, and read the copy back.
pub(crate) async fn fork_session(
    endpoint: DaemonEndpoint,
    conversation_id: String,
    title: Option<String>,
) -> Result<Forked, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint.clone())
        .await
        .map_err(|error| error.to_string())?;
    let summary = match client.session_fork(&conversation_id, title).await {
        Ok(summary) => summary,
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::MethodNotFound),
            ..
        }) => return Err("this kotelid cannot fork a session; upgrade it".to_owned()),
        // WHY this wording: a session no turn has reached since the daemon
        // began keeping sessions is only this TUI's.
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::NotFound),
            ..
        }) => return Err("the daemon keeps no copy of this session yet".to_owned()),
        Err(error) => return Err(error.to_string()),
    };
    let stored = read_stored_conversation(endpoint, summary.session_id.clone())
        .await?
        .ok_or_else(|| format!("the daemon did not keep the copy {}", summary.session_id))?;
    Ok(Forked { summary, stored })
}

/// Ask `question` aside of session `conversation_id`
/// (`session.side_question`, I-094 S3): the answer's text goes to `answer`
/// as it is made, and the whole answer is returned.
pub(crate) async fn side_question(
    endpoint: DaemonEndpoint,
    conversation_id: String,
    question: String,
    history: Vec<(String, String)>,
    answer: tokio::sync::mpsc::Sender<String>,
) -> Result<String, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    let params = koteli_protocol::SessionSideQuestionParams {
        session_id: conversation_id,
        question,
        history: history
            .into_iter()
            .map(|(question, answer)| koteli_protocol::SideQuestionExchange { question, answer })
            .collect(),
    };
    let (deltas, mut received) = tokio::sync::mpsc::channel::<koteli_protocol::ChatStreamDelta>(64);
    let forward = async move {
        while let Some(delta) = received.recv().await {
            if !delta.content.is_empty() && answer.send(delta.content).await.is_err() {
                break;
            }
        }
    };
    let (answered, ()) = tokio::join!(client.session_side_question(params, deltas), forward);
    match answered {
        Ok(result) => Ok(result.answer),
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::MethodNotFound),
            ..
        }) => Err("this kotelid cannot answer a side question; upgrade it".to_owned()),
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::NotFound),
            ..
        }) => Err("the daemon keeps no copy of this session yet".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

/// The conversations the daemon keeps for its project; `None` from a
/// daemon without `conversation.list`.
pub(crate) async fn list_daemon_conversations(
    endpoint: DaemonEndpoint,
) -> Result<Option<Vec<koteli_protocol::SessionSummary>>, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    match client.session_list().await {
        Ok(listed) => Ok(Some(listed.sessions)),
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::MethodNotFound),
            ..
        }) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// A change to a stored conversation, sent to the daemon before the TUI
/// makes it locally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConversationEdit {
    Rename(String),
    Delete,
}

/// Apply `edit` to the daemon's copy of `conversation_id`.
///
/// `Ok(true)` when the daemon changed its copy, `Ok(false)` when it keeps
/// none to change (a session only this TUI has, or an older daemon without
/// the method), so the caller changes only the local one. Any other refusal,
/// a running turn included, is the daemon's reason.
pub(crate) async fn edit_daemon_conversation(
    endpoint: DaemonEndpoint,
    conversation_id: String,
    edit: ConversationEdit,
) -> Result<bool, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    let edited = match edit {
        ConversationEdit::Rename(title) => client
            .session_rename(&conversation_id, &title)
            .await
            .map(|_| true),
        ConversationEdit::Delete => client
            .session_delete(&conversation_id)
            .await
            .map(|result| result.deleted),
    };
    match edited {
        Ok(edited) => Ok(edited),
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::MethodNotFound | ProtocolErrorCode::NotFound),
            ..
        }) => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

/// Whether session `conversation_id` runs destructive tools unasked, after
/// revoking that when `revoke`.
///
/// `Ok(None)` when the daemon keeps no such session: nothing was ever
/// allowed for it. A daemon that predates `conversation.permissions` cannot
/// revoke, which is an error rather than a silent no-op.
pub(crate) async fn session_permissions(
    endpoint: DaemonEndpoint,
    conversation_id: String,
    revoke: bool,
) -> Result<Option<bool>, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    let summary = if revoke {
        client.session_permissions(&conversation_id, false).await
    } else {
        client
            .session_messages(koteli_protocol::SessionMessagesParams {
                session_id: conversation_id.clone(),
                offset: 0,
                limit: Some(0),
            })
            .await
            .map(|page| page.summary)
    };
    match summary {
        Ok(summary) => Ok(Some(summary.destructive_allowed)),
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::NotFound),
            ..
        }) => Ok(None),
        Err(ClientError::Daemon {
            code: Some(ProtocolErrorCode::MethodNotFound),
            ..
        }) => Err("this kotelid cannot revoke it; upgrade it".into()),
        Err(error) => Err(error.to_string()),
    }
}

/// The MCP servers the daemon runs, for `/mcp` (I-096 S3).
pub(crate) async fn list_mcp(
    endpoint: DaemonEndpoint,
) -> Result<koteli_protocol::McpListResult, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    client.list_mcp().await.map_err(|error| error.to_string())
}

/// Approve the project's server `name`, or with `approve` false take its
/// approval back, for `/mcp approve` and `/mcp revoke` (I-097 S2).
pub(crate) async fn approve_mcp(
    endpoint: DaemonEndpoint,
    name: String,
    approve: bool,
) -> Result<koteli_protocol::McpApprovalResult, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    let answer = if approve {
        client.approve_mcp(&name).await
    } else {
        client.revoke_mcp(&name).await
    };
    answer.map_err(|error| match error {
        ClientError::Daemon {
            code: Some(ProtocolErrorCode::MethodNotFound),
            ..
        } => "this kotelid cannot approve a project's MCP servers; upgrade it".into(),
        ClientError::Daemon { message, .. } => message,
        error => error.to_string(),
    })
}

/// The extensions the daemon's turns get, for `/plugins` (I-097 S3).
pub(crate) async fn list_extensions(
    endpoint: DaemonEndpoint,
) -> Result<koteli_protocol::ExtensionListResult, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    client.list_extensions().await.map_err(|error| match error {
        ClientError::Daemon { message, .. } => message,
        error => error.to_string(),
    })
}

/// The skills the daemon finds for its project, for `/skills` (I-095 S3).
pub(crate) async fn list_skills(
    endpoint: DaemonEndpoint,
) -> Result<koteli_protocol::SkillsListResult, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    client
        .list_skills()
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use koteli_protocol::frame as transport;
    use koteli_protocol::{
        ChatFailedTurn, ChatMessage, RequestEnvelope, ResponseEnvelope, RpcMethod,
        SessionMessagesParams, SessionMessagesResult, SessionOutcome, SessionSummary,
    };
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    async fn receive(stream: &mut TcpStream) -> RequestEnvelope {
        serde_json::from_value(transport::recv_frame(stream).await.unwrap().unwrap()).unwrap()
    }

    /// The status probe every connection opens with.
    async fn answer_status_probe(stream: &mut TcpStream) {
        let status = receive(stream).await;
        assert_eq!(status.method, RpcMethod::DaemonStatus.as_str());
        let answer = serde_json::json!({
            "running_tasks": 0, "queued_tasks": 0, "total_events": 0, "uptime_secs": 0
        });
        transport::send_frame(stream, &ResponseEnvelope::ok(status.id, answer))
            .await
            .unwrap();
    }

    fn summary(count: u64, outcome: SessionOutcome) -> SessionSummary {
        SessionSummary {
            session_id: "c1".into(),
            title: None,
            created_at: String::new(),
            updated_at: String::new(),
            message_count: count,
            last_outcome: Some(outcome),
            retry_available: true,
            unattended: None,
            size_bytes: 0,
            awaiting: None,
            destructive_allowed: false,
        }
    }

    /// A daemon whose stored conversation holds `total` messages and pages
    /// them two at a time; answers each request it is sent.
    async fn serve_pages(listener: TcpListener, total: u64) {
        let (mut stream, _) = listener.accept().await.unwrap();
        answer_status_probe(&mut stream).await;
        loop {
            let Ok(Some(frame)) = transport::recv_frame(&mut stream).await else {
                return;
            };
            let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
            assert_eq!(request.method, RpcMethod::ConversationGet.as_str());
            // WHY translated: this daemon predates `session.*`, so it is
            // asked by the old name, in the old shape.
            let (_, current) = koteli_protocol::session_wire::request_from_legacy(
                RpcMethod::ConversationGet,
                request.params,
            )
            .unwrap();
            let params: SessionMessagesParams = serde_json::from_value(current).unwrap();
            let end = (params.offset + 2).min(total);
            let page = SessionMessagesResult {
                summary: summary(total, SessionOutcome::Interrupted),
                messages: (params.offset..end)
                    .map(|n| ChatMessage::user(n.to_string()))
                    .collect(),
                offset: params.offset,
                failed_turn: Some(ChatFailedTurn {
                    prepared: vec![ChatMessage::user("again")],
                    turn_start: total,
                    checkpoint_len: total,
                    retry_allowed: true,
                }),
                turns: Vec::new(),
            };
            transport::send_frame(
                &mut stream,
                &ResponseEnvelope::ok(request.id, serde_json::to_value(page).unwrap()),
            )
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn a_long_conversation_is_read_whole_with_its_replay() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(serve_pages(listener, 5));

        let stored = read_stored_conversation(endpoint, "c1".into())
            .await
            .unwrap()
            .unwrap();

        let contents: Vec<_> = stored.messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(contents, ["0", "1", "2", "3", "4"]);
        assert_eq!(stored.last_outcome, Some(SessionOutcome::Interrupted));
        let (prompt, allowed) = stored.retry.unwrap();
        assert_eq!(prompt[0].content, "again");
        assert!(allowed);
        server.abort();
    }

    #[tokio::test]
    async fn a_daemon_that_keeps_no_conversations_reads_as_none() {
        for code in [
            ProtocolErrorCode::MethodNotFound,
            ProtocolErrorCode::NotFound,
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                answer_status_probe(&mut stream).await;
                let request = receive(&mut stream).await;
                transport::send_frame(
                    &mut stream,
                    &ResponseEnvelope::coded_err(request.id, code, "no"),
                )
                .await
                .unwrap();
            });

            let stored = read_stored_conversation(endpoint, "c1".into()).await;

            assert_eq!(stored, Ok(None), "{code:?}");
            server.await.unwrap();
        }
    }
}

/// What `/memory` asks the daemon (I-093 S3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemoryAsk {
    /// Every taught item, numbered.
    List,
    /// Remove item n.
    Remove(u32),
}

/// What the daemon answered `/memory`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MemoryAnswer {
    Listed(Vec<koteli_protocol::TaughtItemSummary>),
    Removed(koteli_protocol::MemoryRemoveResult),
    /// No item has that number.
    NoSuchItem(u32),
}

/// Ask the daemon what `ask` names; a removal sends the text of the item
/// `shown` holds under that number, the one the user saw.
pub(crate) async fn taught_memory(
    endpoint: DaemonEndpoint,
    ask: MemoryAsk,
    shown: Vec<koteli_protocol::TaughtItemSummary>,
) -> Result<MemoryAnswer, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    let number = match ask {
        MemoryAsk::List => {
            let listed = client
                .list_memory(None)
                .await
                .map_err(|error| error.to_string())?;
            return Ok(MemoryAnswer::Listed(listed.taught));
        }
        MemoryAsk::Remove(number) => number,
    };
    let item = match shown.into_iter().find(|item| item.number == number) {
        Some(item) => item,
        // WHY listed first: a user may remove without listing, and then
        // means the item there now.
        None => match client
            .list_memory(None)
            .await
            .map_err(|error| error.to_string())?
            .taught
            .into_iter()
            .find(|item| item.number == number)
        {
            Some(item) => item,
            None => return Ok(MemoryAnswer::NoSuchItem(number)),
        },
    };
    client
        .remove_memory(number, &item.text)
        .await
        .map(MemoryAnswer::Removed)
        .map_err(|error| error.to_string())
}
