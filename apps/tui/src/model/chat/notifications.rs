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
        let expires_at = created_at + Self::notification_duration_for_text(&text);
        self.prune_expired_notifications_at(created_at);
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
