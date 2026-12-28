//! How large a request really is, learnt from the last one the daemon sent.

use koteli_shared::context::{LlmCallTelemetry, LlmUsage, LlmUsageStatus};

/// What the last chat call showed about the size of this chat's requests.
///
/// WHY not this client's own prompt and tools: the daemon builds the request,
/// with instructions and tools this client does not know of, and a model
/// counts other tokens than koteli's estimate, so the meter read 1,725 for a
/// request of 2,803 and compaction came late (T-513).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SentRequest {
    /// Its system prompt and tool definitions, estimated.
    fixed: u64,
    /// All of it, estimated.
    estimated: u64,
    /// All of it, as the provider counted, or as estimated when it did not.
    counted: u64,
}

impl SentRequest {
    /// `None` for a call that is not one of the chat's own turns.
    pub(super) fn of(telemetry: &LlmCallTelemetry) -> Option<Self> {
        let manifest = &telemetry.manifest;
        let estimated = manifest.estimated_input_tokens;
        if manifest.purpose != "chat" || estimated == 0 {
            return None;
        }
        let fixed = (manifest.components.iter())
            .filter(|component| !component.source_label.starts_with("message:"))
            .map(|component| component.estimated_tokens)
            .sum();
        // WHY bounds: a server that counts nonsense must not empty the meter
        // or compact each turn.
        let counted = counted_input(&telemetry.usage)
            .unwrap_or(estimated)
            .clamp(estimated.div_ceil(4), estimated.saturating_mul(4));
        Some(Self {
            fixed,
            estimated,
            counted,
        })
    }

    pub(super) fn fixed(self) -> u64 {
        self.fixed
    }

    /// What the provider would count for `estimated` tokens.
    pub(super) fn to_counted(self, estimated: u64) -> u64 {
        scale(estimated, self.counted, self.estimated)
    }

    /// The estimate that stands for `counted` tokens.
    pub(super) fn to_estimated(self, counted: u64) -> u64 {
        scale(counted, self.estimated, self.counted)
    }
}

/// The context a call leaves behind: what it was sent and what it answered.
pub(super) fn context_after(telemetry: &LlmCallTelemetry) -> u64 {
    counted_input(&telemetry.usage)
        .unwrap_or(telemetry.manifest.estimated_input_tokens)
        .saturating_add(telemetry.usage.output_tokens.unwrap_or_default())
}

/// The whole input a provider counted.
///
/// WHY from the total: in a call to Anthropic that an older daemon made or
/// stored, `input_tokens` leaves out what its cache held or took (T-517).
fn counted_input(usage: &LlmUsage) -> Option<u64> {
    if usage.status != LlmUsageStatus::Exact {
        return None;
    }
    let answered = (usage.output_tokens.unwrap_or_default())
        .saturating_add(usage.reasoning_tokens.unwrap_or_default());
    (usage.total_tokens)
        .map(|total| total.saturating_sub(answered))
        .max(usage.input_tokens)
        .filter(|input| *input > 0)
}

fn scale(tokens: u64, by: u64, over: u64) -> u64 {
    let scaled = u128::from(tokens) * u128::from(by) / u128::from(over.max(1));
    u64::try_from(scaled).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use koteli_shared::context::{ContextComponent, ContextManifest};

    use super::*;

    fn call(purpose: &str, usage: LlmUsage) -> LlmCallTelemetry {
        let component = |label: &str, tokens| ContextComponent {
            source_label: label.into(),
            role: "user".into(),
            trust: koteli_shared::context::ContextTrust::UserInstruction,
            bytes: tokens * 4,
            estimated_tokens: tokens,
            digest: String::new(),
        };
        LlmCallTelemetry {
            manifest: ContextManifest {
                purpose: purpose.into(),
                estimated_input_tokens: 1_000,
                components: vec![
                    component("system_prompt", 500),
                    component("tool_schema:0:read_file", 300),
                    component("message:0:user", 200),
                ],
                ..ContextManifest::default()
            },
            usage,
        }
    }

    fn exact(input: u64, output: u64, reasoning: u64, total: u64) -> LlmUsage {
        LlmUsage {
            status: LlmUsageStatus::Exact,
            input_tokens: Some(input),
            output_tokens: Some(output),
            reasoning_tokens: Some(reasoning),
            total_tokens: Some(total),
            ..LlmUsage::default()
        }
    }

    #[test]
    fn a_call_shows_the_fixed_part_and_how_the_provider_counts() {
        let sent = SentRequest::of(&call("chat", exact(1_500, 40, 60, 1_600))).unwrap();
        assert_eq!(sent.fixed(), 800);
        assert_eq!(sent.to_counted(1_000), 1_500);
        assert_eq!(sent.to_estimated(1_500), 1_000);
        assert_eq!(
            context_after(&call("chat", exact(1_500, 40, 60, 1_600))),
            1_540
        );
    }

    /// An older daemon's `input_tokens` of a call to Anthropic is only what
    /// its cache did not hold.
    #[test]
    fn cached_input_counts() {
        let cached = call("chat", exact(10, 40, 0, 1_540));
        assert_eq!(SentRequest::of(&cached).unwrap().to_counted(1_000), 1_500);
        assert_eq!(context_after(&cached), 1_540);
    }

    #[test]
    fn a_call_without_a_count_is_taken_as_estimated_and_nonsense_is_bounded() {
        let estimated = call("chat", LlmUsage::estimated(1_000, 40));
        assert_eq!(
            SentRequest::of(&estimated).unwrap().to_counted(1_000),
            1_000
        );
        let nonsense = call("chat", exact(900_000, 1, 0, 900_001));
        assert_eq!(SentRequest::of(&nonsense).unwrap().to_counted(1_000), 4_000);
        assert_eq!(
            SentRequest::of(&call("compaction", exact(1, 1, 0, 2))),
            None
        );
    }
}
