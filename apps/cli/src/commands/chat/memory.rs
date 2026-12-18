//! `/memory` in `koteli-cli chat` (I-093 S3, ADR-0019): what the user taught
//! koteli, numbered, and the removal of one item by its number.

use koteli_protocol::TaughtItemSummary;

use crate::gateway::TaughtMemoryGateway;

/// How `/memory` is used, said when it is typed some other way.
pub(super) const USAGE: &str =
    "/memory lists what koteli was taught; /memory remove <n> removes item n.";

/// What `/memory` last listed, so `/memory remove <n>` removes the item
/// the user saw.
#[derive(Debug, Default)]
pub(super) struct MemoryView {
    shown: Vec<TaughtItemSummary>,
}

impl MemoryView {
    /// The reply to `input` when it is `/memory`, with or without words
    /// after it; `None` for any other line.
    pub(super) async fn answer(
        &mut self,
        gateway: &impl TaughtMemoryGateway,
        input: &str,
    ) -> Option<String> {
        let rest = input.trim().strip_prefix("/memory")?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let words: Vec<&str> = rest.split_whitespace().collect();
        Some(match words.as_slice() {
            [] => self.list(gateway).await,
            ["remove", number] => self.remove(gateway, number).await,
            _ => USAGE.to_owned(),
        })
    }

    async fn list(&mut self, gateway: &impl TaughtMemoryGateway) -> String {
        match gateway.taught().await {
            Ok(items) => {
                self.shown = items;
                listing(&self.shown)
            }
            Err(error) => format!("Could not read the memory: {error}"),
        }
    }

    async fn remove(&mut self, gateway: &impl TaughtMemoryGateway, number: &str) -> String {
        let Ok(number) = number.parse::<u32>() else {
            return USAGE.to_owned();
        };
        // WHY listed first when the item was not shown: a user may remove
        // without listing, and then means the item there now.
        if !self.shown.iter().any(|item| item.number == number) {
            match gateway.taught().await {
                Ok(items) => self.shown = items,
                Err(error) => return format!("Could not read the memory: {error}"),
            }
        }
        let Some(item) = self
            .shown
            .iter()
            .find(|item| item.number == number)
            .cloned()
        else {
            return format!("There is no item {number}: /memory lists them.");
        };
        // WHY forget the list: removing renumbers the items after it.
        self.shown.clear();
        match gateway.remove_taught(number, &item.text).await {
            Ok(removed) => format!("Removed [{}] {}", removed.scope, removed.text),
            Err(error) => format!("Not removed: {error}"),
        }
    }
}

/// The items, numbered, or what to do when there are none.
fn listing(items: &[TaughtItemSummary]) -> String {
    if items.is_empty() {
        return koteli_protocol::NO_TAUGHT_MEMORY.to_owned();
    }
    let mut text = String::from("Taught memory (/memory remove <n> removes one):");
    for item in items {
        text.push_str(&format!(
            "\n  {}. [{}] {}",
            item.number, item.scope, item.text
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use koteli_protocol::MemoryRemoveResult;

    use super::*;
    use crate::error::{CliError, CliResult};

    /// A memory of `items`; records each removal it was asked for and
    /// refuses one whose text no longer matches, as the daemon does.
    struct Kept {
        items: Mutex<Vec<TaughtItemSummary>>,
        removed: Mutex<Vec<(u32, String)>>,
    }

    impl Kept {
        fn of(items: &[(&str, &str)]) -> Self {
            Self {
                items: Mutex::new(
                    items
                        .iter()
                        .enumerate()
                        .map(|(at, (scope, text))| TaughtItemSummary {
                            number: u32::try_from(at + 1).unwrap(),
                            scope: (*scope).into(),
                            text: (*text).into(),
                        })
                        .collect(),
                ),
                removed: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl TaughtMemoryGateway for Kept {
        async fn taught(&self) -> CliResult<Vec<TaughtItemSummary>> {
            Ok(self.items.lock().unwrap().clone())
        }

        async fn remove_taught(&self, number: u32, text: &str) -> CliResult<MemoryRemoveResult> {
            self.removed.lock().unwrap().push((number, text.to_owned()));
            let items = self.items.lock().unwrap();
            match items.iter().find(|item| item.number == number) {
                Some(item) if item.text == text => Ok(MemoryRemoveResult {
                    scope: item.scope.clone(),
                    text: item.text.clone(),
                }),
                _ => Err(CliError::InvalidInput(
                    "the memory changed, run /memory again".into(),
                )),
            }
        }
    }

    #[tokio::test]
    async fn memory_lists_each_item_numbered_with_its_scope() {
        let kept = Kept::of(&[("user", "use tabs"), ("project", "run cargo fmt")]);
        let mut view = MemoryView::default();

        let shown = view.answer(&kept, "/memory").await.unwrap();

        assert_eq!(
            shown,
            "Taught memory (/memory remove <n> removes one):\n  1. [user] use tabs\n  2. [project] run cargo fmt"
        );
        let none = MemoryView::default()
            .answer(&Kept::of(&[]), "/memory")
            .await
            .unwrap();
        assert_eq!(
            none,
            "No taught memory. Ask koteli to remember something, or edit ~/.koteli/MEMORY.md."
        );
    }

    #[tokio::test]
    async fn remove_sends_the_text_the_user_saw() {
        let kept = Kept::of(&[("user", "use tabs"), ("project", "run cargo fmt")]);
        let mut view = MemoryView::default();
        view.answer(&kept, "/memory").await.unwrap();

        let reply = view.answer(&kept, "/memory remove 2").await.unwrap();

        assert_eq!(reply, "Removed [project] run cargo fmt");
        assert_eq!(
            *kept.removed.lock().unwrap(),
            vec![(2, "run cargo fmt".to_owned())]
        );
    }

    #[tokio::test]
    async fn an_item_changed_since_the_listing_is_not_removed() {
        let kept = Kept::of(&[("user", "use tabs")]);
        let mut view = MemoryView::default();
        view.answer(&kept, "/memory").await.unwrap();
        kept.items.lock().unwrap()[0].text = "keep answers short".into();

        let reply = view.answer(&kept, "/memory remove 1").await.unwrap();

        assert!(
            reply.starts_with("Not removed: ") && reply.contains("run /memory again"),
            "{reply}"
        );
        assert_eq!(
            *kept.removed.lock().unwrap(),
            vec![(1, "use tabs".to_owned())]
        );
    }

    #[tokio::test]
    async fn other_words_get_the_usage_and_other_commands_are_not_memory() {
        let kept = Kept::of(&[("user", "use tabs")]);
        let mut view = MemoryView::default();

        for input in ["/memory forget 1", "/memory remove one", "/memory remove"] {
            assert_eq!(
                view.answer(&kept, input).await.as_deref(),
                Some(USAGE),
                "{input}"
            );
        }
        assert_eq!(view.answer(&kept, "/memoryx").await, None);
        assert_eq!(view.answer(&kept, "/undo").await, None);
        let missing = view.answer(&kept, "/memory remove 9").await.unwrap();
        assert_eq!(missing, "There is no item 9: /memory lists them.");
        assert!(kept.removed.lock().unwrap().is_empty());
    }
}
