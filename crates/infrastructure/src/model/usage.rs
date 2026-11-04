//! Provider-neutral normalization of model-usage records.

use koteli_shared::context::{LlmUsage, LlmUsageStatus};

pub(crate) struct ExactUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

impl ExactUsage {
    pub(crate) fn finish(self) -> LlmUsage {
        LlmUsage {
            status: LlmUsageStatus::Exact,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cached_input_tokens: self.cached_input_tokens,
            cache_write_tokens: self.cache_write_tokens,
            reasoning_tokens: self.reasoning_tokens,
            total_tokens: self.total_tokens,
            fallback_model: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ExactUsage;
    use koteli_shared::context::LlmUsageStatus;

    #[test]
    fn exact_usage_has_explicit_status() {
        let exact = ExactUsage {
            input_tokens: Some(2),
            output_tokens: Some(3),
            cached_input_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
            total_tokens: Some(5),
        }
        .finish();
        assert_eq!(exact.status, LlmUsageStatus::Exact);
    }
}
