use async_trait::async_trait;

use super::{Brain, Context, Response};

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
