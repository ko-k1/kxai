use std::time::{Duration, Instant};

use super::ChatModel;

#[derive(Clone, Debug)]
pub struct ChatNotification {
    pub text: String,
    pub expires_at: Instant,
}

pub(super) const MAX_CHAT_NOTIFICATIONS: usize = 4;
const MIN_NOTIFICATION_MS: u64 = 3_000;
const MAX_NOTIFICATION_MS: u64 = 10_000;

impl ChatModel {
    pub fn notification_duration_for_text(text: &str) -> Duration {
        let char_count = text.chars().count() as u64;
        let millis = 1_500u64.saturating_add(55u64.saturating_mul(char_count));
        Duration::from_millis(millis.clamp(MIN_NOTIFICATION_MS, MAX_NOTIFICATION_MS))
    }

    pub fn notify_info(&mut self, text: impl Into<String>) {
        self.notify(text);
    }

    pub fn notify_warn(&mut self, text: impl Into<String>) {
        self.notify(text);
    }

    pub fn notify_error(&mut self, text: impl Into<String>) {
        self.notify(text);
    }

    fn notify(&mut self, text: impl Into<String>) {
        self.notify_at(text, Instant::now());
    }

    pub(super) fn notify_at(&mut self, text: impl Into<String>, created_at: Instant) {
        let text = text.into();
        self.prune_expired_notifications_at(created_at);
        if self
            .notifications
            .last()
            .is_some_and(|notice| notice.text == text)
        {
            return;
        }
        let expires_at = created_at + Self::notification_duration_for_text(&text);
        self.notifications
            .push(ChatNotification { text, expires_at });
        let overflow = self
            .notifications
            .len()
            .saturating_sub(MAX_CHAT_NOTIFICATIONS);
        if overflow > 0 {
            self.notifications.drain(0..overflow);
        }
    }

    pub fn prune_expired_notifications(&mut self) {
        self.prune_expired_notifications_at(Instant::now());
    }

    pub(super) fn prune_expired_notifications_at(&mut self, now: Instant) {
        self.notifications.retain(|notice| notice.expires_at > now);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    struct NoopBackend;

    #[async_trait::async_trait]
    impl koteli_core::chat::ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[koteli_core::tool::ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[koteli_core::tool::ToolDef],
        ) -> Result<koteli_core::chat::ChatResponse, koteli_core::chat::ChatFailure> {
            Ok(koteli_core::chat::ChatResponse {
                content: String::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    fn test_chat() -> ChatModel {
        let mut chat = ChatModel::new(
            Arc::new(NoopBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        );
        chat.notifications.clear();
        chat
    }

    #[test]
    fn duplicate_consecutive_notification_is_suppressed() {
        let mut chat = test_chat();
        chat.notify_info("Following this conversation's live turn from another client.");
        assert_eq!(chat.notifications.len(), 1);
        chat.notify_info("Following this conversation's live turn from another client.");
        assert_eq!(chat.notifications.len(), 1);
    }

    #[test]
    fn duplicate_separated_by_other_notification_is_not_suppressed() {
        let mut chat = test_chat();
        chat.notify_info("attached");
        chat.notify_info("some other event");
        chat.notify_info("attached");
        assert_eq!(chat.notifications.len(), 3);
    }

    #[test]
    fn duplicate_after_previous_expires_is_not_suppressed() {
        let now = Instant::now();
        let mut chat = ChatModel::new(
            Arc::new(NoopBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        );
        chat.notifications.clear();
        chat.notifications.push(ChatNotification {
            text: "hello".to_string(),
            expires_at: now,
        });
        assert_eq!(chat.notifications.len(), 1);

        // "hello" already expired: the duplicate should be admitted.
        chat.notify_at("hello", now + Duration::from_secs(60));
        assert_eq!(chat.notifications.len(), 1);
        assert_eq!(chat.notifications[0].text, "hello");
        assert!(chat.notifications[0].expires_at > now + Duration::from_secs(1));
    }
}
