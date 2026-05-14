use async_trait::async_trait;

pub mod anthropic;
pub mod gemini;
pub mod mock;
pub mod opencode;
pub mod openai_compat;

pub use self::anthropic::AnthropicBrain;
pub use self::gemini::GeminiBrain;
pub use self::mock::MockBrain;
pub use self::opencode::OpencodeBrain;
pub use self::openai_compat::OpenAiCompatibleBrain;

pub struct Context {
    pub prompt: String,
    pub system_prompt: Option<String>,
    pub max_tokens: u64,
}

pub struct Response {
    pub content: String,
    pub token_usage: u64,
}

#[async_trait]
pub trait Brain: Send + Sync {
    async fn think(&self, input: Context) -> Result<Response, kxai_shared::error::LLMError>;
}
