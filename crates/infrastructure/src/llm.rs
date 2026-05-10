use async_trait::async_trait;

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

pub struct MockBrain;

#[async_trait]
impl Brain for MockBrain {
    async fn think(&self, input: Context) -> Result<Response, kxai_shared::error::LLMError> {
        Ok(Response {
            content: format!("[mock response to: {}]", input.prompt),
            token_usage: 10,
        })
    }
}
