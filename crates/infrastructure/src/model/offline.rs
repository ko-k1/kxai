//! Deterministic production adapter for explicitly offline operation.

use super::usage::ExactUsage;
use super::{Conversation, Response, SamplingBackend};
use async_trait::async_trait;

/// Deterministic offline backend used when no remote provider is configured.
pub struct OfflineBackend;

#[async_trait]
impl SamplingBackend for OfflineBackend {
    async fn think(
        &self,
        conversation: Conversation,
    ) -> Result<Response, koteli_shared::error::LLMError> {
        let last = conversation.messages.last();
        let last_content = last.map(|m| m.content.as_str()).unwrap_or("");
        // WHY: the mock cannot see an image, but naming what it was given
        // lets `describe_image` run offline with a deterministic answer.
        let images = last
            .map(|m| m.images.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|image| {
                format!(
                    " [image: {}, {} bytes]",
                    image.media_type,
                    decoded_len(&image.data)
                )
            })
            .collect::<String>();
        Ok(Response {
            content: format!("[mock response to: {last_content}]{images}"),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            token_usage: 10,
            usage: ExactUsage {
                input_tokens: None,
                output_tokens: None,
                cached_input_tokens: None,
                cache_write_tokens: None,
                reasoning_tokens: None,
                total_tokens: Some(10),
            }
            .finish(),
            tool_calls: Vec::new(),
        })
    }
}

/// The byte length of padded standard base64 `data`, without decoding it.
fn decoded_len(data: &str) -> usize {
    let padding = data.bytes().rev().take_while(|byte| *byte == b'=').count();
    (data.len() / 4 * 3).saturating_sub(padding)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ImageInput, Message};

    #[tokio::test]
    async fn names_the_images_it_was_given() {
        let image = ImageInput {
            media_type: "image/png".into(),
            data: "AAAAAA==".into(),
        };
        let response = OfflineBackend
            .think(Conversation::new(
                None,
                vec![Message::user("what is this?").with_images(vec![image])],
                0,
            ))
            .await
            .unwrap();
        assert_eq!(
            response.content,
            "[mock response to: what is this?] [image: image/png, 4 bytes]"
        );

        let response = OfflineBackend
            .think(Conversation::new(None, vec![Message::user("hi")], 0))
            .await
            .unwrap();
        assert_eq!(response.content, "[mock response to: hi]");
    }
}
