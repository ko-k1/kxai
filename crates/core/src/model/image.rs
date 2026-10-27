//! Provider-neutral image generation port.

use async_trait::async_trait;
use koteli_shared::error::LLMError;

/// One image to generate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRequest {
    /// What the image should show.
    pub prompt: String,
    /// Requested `WIDTHxHEIGHT`, or `None` for the provider's default.
    pub size: Option<String>,
}

/// Generates images from text.
#[async_trait]
pub trait ImageGenerator: Send + Sync {
    /// Generate one image and return its PNG bytes.
    async fn generate(&self, request: ImageRequest) -> Result<Vec<u8>, LLMError>;
}
