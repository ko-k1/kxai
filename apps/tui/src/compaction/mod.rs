pub mod algorithms;
pub mod auto_tune;
pub mod ccr;
pub mod conservative;
pub mod crusher;
pub mod dedup;
pub mod llm_extract;
pub mod offload;
pub mod precall;
pub mod progressive;
pub mod reformat;
pub mod router;
pub mod safety;
pub mod skeleton;

use std::sync::Arc;
use uuid::Uuid;

pub use ccr::{CcrStore, InMemoryCcrStore};
pub use dedup::DedupStore;
pub use progressive::OffloadStore;

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub reformat_target_ratio: f32,
    pub offload_bloat_threshold: f32,
    pub protect_recent: usize,
    pub enable_precall: bool,
    pub enable_progressive: bool,
    pub enable_ltsc: bool,
    pub enable_lzw: bool,
    pub min_tokens_to_compress: u32,
    pub max_output_bytes: usize,
    pub project_root: String,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            reformat_target_ratio: 0.3,
            offload_bloat_threshold: 0.2,
            protect_recent: 4,
            enable_precall: true,
            enable_progressive: true,
            enable_ltsc: true,
            enable_lzw: true,
            min_tokens_to_compress: 250,
            max_output_bytes: 10_000_000,
            project_root: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompressionContext {
    pub session_id: Uuid,
    pub message_count: usize,
    pub token_usage: u64,
    pub max_tokens: u64,
    pub config: PipelineConfig,
}

impl CompressionContext {
    pub fn fill_percentage(&self) -> f64 {
        if self.max_tokens == 0 {
            return 0.0;
        }
        self.token_usage as f64 / self.max_tokens as f64
    }
}

#[derive(Debug, Default)]
pub struct PipelineResult {
    pub output: String,
    pub bytes_saved: usize,
    pub tokens_saved: usize,
    pub steps_applied: Vec<String>,
    pub cache_keys: Vec<String>,
    pub compressed: bool,
    pub offload_ids: Vec<String>,
}

pub struct PipelineOrchestrator {
    pub config: PipelineConfig,
    pub ccr_store: Box<dyn CcrStore>,
    pub dedup_store: DedupStore,
    pub offload_store: OffloadStore,
    pub auto_tune: auto_tune::AutoTune,
    pub smart_crusher: crusher::SmartCrusher,
}

impl PipelineOrchestrator {
    pub fn new(config: PipelineConfig) -> Self {
        Self {
            ccr_store: Box::new(InMemoryCcrStore::default()),
            dedup_store: DedupStore::new(100),
            offload_store: OffloadStore::new(),
            auto_tune: auto_tune::AutoTune::new(),
            smart_crusher: crusher::SmartCrusher::new(50),
            config,
        }
    }

    pub fn with_ccr_store(config: PipelineConfig, ccr_store: Box<dyn CcrStore>) -> Self {
        Self {
            ccr_store,
            dedup_store: DedupStore::new(100),
            offload_store: OffloadStore::new(),
            auto_tune: auto_tune::AutoTune::new(),
            smart_crusher: crusher::SmartCrusher::new(50),
            config,
        }
    }

    pub fn run(
        &self,
        content: &str,
        tool: &str,
        command: &str,
        ctx: &CompressionContext,
    ) -> PipelineResult {
        let mut steps = Vec::new();
        let mut cache_keys = Vec::new();
        let mut offload_ids = Vec::new();
        let before_tokens = conservative::estimate_tokens(content);

        let original = content;

        // Phase 0: Skip if too small
        if before_tokens < self.config.min_tokens_to_compress as usize {
            return PipelineResult {
                output: content.to_string(),
                compressed: false,
                steps_applied: steps,
                ..Default::default()
            };
        }

        let mut output = content.to_string();

        // Phase 1: Safety (always first)
        output = safety::redact_secrets(&output);
        steps.push("redact_secrets".into());

        let binary = safety::detect_binary(output.as_bytes());
        if binary {
            return PipelineResult {
                output: format!("[Binary output suppressed: {} bytes]", output.len()),
                compressed: true,
                steps_applied: vec!["binary_detected".into()],
                ..Default::default()
            };
        }

        if let Some(suppressed) = safety::suppress_oversized(&output, self.config.max_output_bytes)
        {
            return PipelineResult {
                output: suppressed,
                compressed: true,
                steps_applied: vec!["oversized_suppressed".into()],
                ..Default::default()
            };
        }

        // Phase 2: Pre-call check (for command rewriting)
        if self.config.enable_precall {
            let pre_result = precall::pre_call_filter(tool, command);
            if pre_result.blocked {
                return PipelineResult {
                    output: pre_result
                        .reason
                        .unwrap_or_else(|| "Blocked by pre-call filter".into()),
                    compressed: true,
                    steps_applied: vec!["precall_blocked".into()],
                    ..Default::default()
                };
            }
        }

        // Phase 3: Reformat (lossless)
        output = reformat::strip_thinking_blocks(&output);
        steps.push("strip_thinking".into());

        output = reformat::strip_ansi(&output);
        steps.push("strip_ansi".into());

        // Skip check for very short clean output
        if safety::should_skip_short(&output) {
            let (final_output, _) =
                conservative::conservative_filter_with_original(original, &output);
            let after_tokens = conservative::estimate_tokens(&final_output);
            self.auto_tune.record(
                offload::detect_family(command).name(),
                before_tokens as u32,
                after_tokens as u32,
            );
            return PipelineResult {
                output: final_output,
                bytes_saved: original.len().saturating_sub(output.len()),
                tokens_saved: before_tokens.saturating_sub(after_tokens),
                steps_applied: steps,
                compressed: true,
                ..Default::default()
            };
        }

        // More reformat stages
        output = reformat::normalize_whitespace(&output);
        steps.push("normalize_whitespace".into());

        output = reformat::normalize_log_noise(&output);
        steps.push("normalize_log_noise".into());

        output = reformat::shorten_urls(&output);
        steps.push("shorten_urls".into());

        output = reformat::strip_base64(&output);
        steps.push("strip_base64".into());

        if !self.config.project_root.is_empty() {
            output = reformat::shorten_paths(&output, &self.config.project_root);
            steps.push("shorten_paths".into());
        }

        output = reformat::minimize_table_whitespace(&output);
        steps.push("minimize_table".into());

        output = reformat::clean_json_values(&output);
        steps.push("clean_json".into());

        output = reformat::alias_json_keys(&output);
        steps.push("alias_keys".into());

        // TOON conversion for JSON arrays
        output = reformat::toon_convert(&output);
        steps.push("toon".into());

        // Group by directory for file listings
        output = reformat::group_by_directory(&output);
        steps.push("group_dirs".into());

        // Phase 4: Content routing
        let analysis = router::analyze_content(&output, None);
        steps.push(format!("routed: {:?}", analysis.content_type));

        // Phase 5: Offload transforms
        // Diff fold
        if analysis.content_type == router::ContentType::Diff {
            output = offload::diff_fold(&output);
            steps.push("diff_fold".into());
        }

        // Log fold
        if analysis.content_type == router::ContentType::Log {
            output = offload::log_fold(&output);
            steps.push("log_fold".into());
        }

        // Fold repeated lines
        output = offload::fold_repeated_lines(&output);
        steps.push("fold_repeated".into());

        // Skeleton extraction for code
        if analysis.content_type == router::ContentType::Code && analysis.lines > 50 {
            output = skeleton::extract_skeleton(&output, analysis.language);
            steps.push("skeleton".into());
        }

        // SmartCrusher for JSON arrays
        if analysis.content_type == router::ContentType::Json && analysis.size > 1000 {
            let crush_result = self.smart_crusher.crush(&output);
            if crush_result.crushed {
                if let Some(ref hash) = crush_result.ccr_hash {
                    self.ccr_store.put(hash, &output);
                    cache_keys.push(hash.clone());
                }
                output = crush_result.output;
                steps.push(format!("smart_crusher({})", crush_result.info));
            }
        }

        // JSON sampling
        if analysis.content_type == router::ContentType::Json {
            let sampled = crusher::json_sample(&output, 100);
            if sampled != output {
                output = sampled;
                steps.push("json_sample".into());
            }
        }

        // Family-specific filter
        let family = offload::detect_family(command);
        steps.push(format!("family:{}", family.name()));
        let family_filtered = offload::filter_by_family(&output, family);

        // Phase 6: Progressive compression
        if self.config.enable_progressive {
            let fill_pct = ctx.fill_percentage();
            let level = progressive::compute_escalation_level(fill_pct);
            if level != progressive::EscalationLevel::Off {
                output = progressive::auto_escalate(&family_filtered, level);
                steps.push(format!("auto_escalate:{:?}", level));
            } else {
                output = family_filtered;
            }

            // Progressive disclosure for large outputs
            if output.len() > 512 || output.lines().count() > 5 {
                let (disclosed, offload_id) =
                    progressive::progressive_disclosure(&output, tool, &self.offload_store);
                if let Some(id) = offload_id {
                    offload_ids.push(id);
                    steps.push("progressive_disclosure".into());
                }
                output = disclosed;
            }
        } else {
            output = family_filtered;
        }

        // Phase 7: Advanced compression (family-gated)
        if self.config.enable_ltsc && self.auto_tune.is_stage_worthwhile(family.name(), 0.05) {
            let ltsc_result = algorithms::compress_ltsc(&output);
            if ltsc_result.compressed {
                output = ltsc_result.output;
                steps.push(format!("ltsc({})", ltsc_result.dictionary_size));
            }
        }

        if self.config.enable_lzw && self.auto_tune.is_stage_worthwhile(family.name(), 0.05) {
            let lzw_result = algorithms::compress_lzw(&output);
            if lzw_result.compressed {
                output = lzw_result.output;
                steps.push(format!("lzw({})", lzw_result.dictionary_size));
            }
        }

        // Phase 8: Conservative filter (never inflate)
        let (final_output, _) = conservative::conservative_filter_with_original(original, &output);

        let after_tokens = conservative::estimate_tokens(&final_output);
        let bytes_saved = original.len().saturating_sub(final_output.len());
        let tokens_saved = before_tokens.saturating_sub(after_tokens);

        // Record metrics
        self.auto_tune
            .record(family.name(), before_tokens as u32, after_tokens as u32);

        PipelineResult {
            output: final_output,
            bytes_saved,
            tokens_saved,
            steps_applied: steps,
            cache_keys,
            compressed: true,
            offload_ids,
        }
    }

    pub fn run_message_compaction(
        &self,
        messages: &[impl AsRef<str>],
        ctx: &CompressionContext,
    ) -> Vec<String> {
        messages
            .iter()
            .map(|m| {
                let result = self.run(m.as_ref(), "message", "", ctx);
                result.output
            })
            .collect()
    }

    pub async fn run_session_compaction(
        &self,
        messages: &[kxai_core::tool::ChatMessage],
        compact_backend: Option<&Arc<dyn kxai_core::chat::ChatBackend>>,
        max_output_tokens: u64,
    ) -> CompactionResult {
        let before_tokens: usize = messages
            .iter()
            .map(|m| conservative::estimate_tokens(&m.content))
            .sum();

        let original_text: String = messages
            .iter()
            .map(|m| {
                let role = match m.role {
                    kxai_core::tool::ChatRole::User => "User",
                    kxai_core::tool::ChatRole::Assistant => "Assistant",
                    kxai_core::tool::ChatRole::Tool => "Tool",
                };
                format!("{}: {}", role, m.content)
            })
            .collect::<Vec<_>>()
            .join("\n\n");

        let original = original_text.clone();
        let mut output = original_text.clone();
        let mut steps: Vec<String> = vec!["safety_redact".into()];

        output = safety::redact_secrets(&output);

        if safety::detect_binary(output.as_bytes()) {
            return CompactionResult {
                output: "[Binary content suppressed]".to_string(),
                compressed: true,
                tokens_saved: before_tokens.saturating_sub(1),
                original_count: messages.len(),
                ccr_hashes: Vec::new(),
            };
        }

        if let Some(suppressed) = safety::suppress_oversized(&output, self.config.max_output_bytes)
        {
            let saved = conservative::estimate_tokens(&suppressed);
            return CompactionResult {
                output: suppressed,
                compressed: true,
                tokens_saved: before_tokens.saturating_sub(saved.max(1)),
                original_count: messages.len(),
                ccr_hashes: Vec::new(),
            };
        }

        let mut ccr_hashes: Vec<String> = Vec::new();

        output = reformat::strip_thinking_blocks(&output);
        steps.push("strip_thinking".into());

        output = reformat::strip_ansi(&output);
        steps.push("strip_ansi".into());

        if !self.config.project_root.is_empty() {
            output = reformat::shorten_paths(&output, &self.config.project_root);
            steps.push("shorten_paths".into());
        }

        output = reformat::normalize_whitespace(&output);
        steps.push("normalize_whitespace".into());

        output = reformat::normalize_log_noise(&output);
        steps.push("normalize_log_noise".into());

        output = offload::diff_fold(&output);
        steps.push("diff_fold".into());

        output = offload::log_fold(&output);
        steps.push("log_fold".into());

        output = offload::fold_repeated_lines(&output);
        steps.push("fold_repeated".into());

        let preprocessed = output.clone();
        let preprocessed_tokens = conservative::estimate_tokens(&preprocessed);

        if let Some(backend) = compact_backend {
            match llm_extract::extract_session_summary(
                messages,
                backend.as_ref(),
                max_output_tokens,
            )
            .await
            {
                Ok(response) => {
                    let summary = response.content;
                    let summary_tokens = conservative::estimate_tokens(&summary);

                    // Conservative filter - if summary is larger than preprocessed, use preprocessed
                    if summary_tokens < preprocessed_tokens {
                        output = format!("\n## Compacted Conversation Summary\n\n{summary}");
                        steps.push("llm_extract".into());

                        for msg in messages {
                            let hash = ccr::compute_key(msg.content.as_bytes());
                            if !ccr_hashes.contains(&hash) {
                                ccr_hashes.push(hash.clone());
                                self.ccr_store.put(&hash, &msg.content);
                            }
                        }
                        steps.push("ccr_store".into());
                    } else {
                        output = conservative::conservative_filter(&original, &preprocessed);
                        steps.push("conservative_heuristic".into());
                    }
                }
                Err(e) => {
                    tracing::warn!("LLM extraction failed, using heuristic: {e}");
                    output = conservative::conservative_filter(&original, &preprocessed);
                    steps.push("conservative_heuristic_fallback".into());
                }
            }
        } else {
            output = conservative::conservative_filter(&original, &preprocessed);
            steps.push("conservative_heuristic".into());
        }

        let after_tokens = conservative::estimate_tokens(&output);

        CompactionResult {
            output,
            compressed: before_tokens > after_tokens,
            tokens_saved: before_tokens.saturating_sub(after_tokens),
            original_count: messages.len(),
            ccr_hashes,
        }
    }
}

#[derive(Debug, Default)]
pub struct CompactionResult {
    pub output: String,
    pub compressed: bool,
    pub tokens_saved: usize,
    pub original_count: usize,
    pub ccr_hashes: Vec<String>,
}

pub fn estimate_messages_tokens(messages: &[kxai_core::tool::ChatMessage]) -> u64 {
    messages
        .iter()
        .map(|message| {
            let bytes = message.content.len()
                + serde_json::to_vec(&message.tool_calls)
                    .map(|value| value.len())
                    .unwrap_or_default();
            bytes.div_ceil(4) as u64
        })
        .sum()
}

/// Returns a user-message boundary so assistant tool calls and their results
/// always stay in the same retained turn.
pub fn whole_turn_split(
    messages: &[kxai_core::tool::ChatMessage],
    target_tokens: Option<u64>,
) -> Option<usize> {
    let user_starts: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| message.is_direct_user_request().then_some(index))
        .collect();
    if user_starts.len() < 2 {
        return None;
    }

    if let Some(target) = target_tokens {
        if estimate_messages_tokens(messages) <= target {
            return None;
        }
        let mut keep_start = *user_starts.last()?;
        for &start in user_starts.iter().rev().skip(1) {
            if estimate_messages_tokens(&messages[start..]) > target {
                break;
            }
            keep_start = start;
        }
        return (keep_start > 0).then_some(keep_start);
    }

    let candidate = messages.len().saturating_sub(5);
    user_starts
        .iter()
        .copied()
        .filter(|start| *start > 0 && *start <= candidate)
        .next_back()
        .or_else(|| user_starts.iter().copied().find(|start| *start > 0))
}

pub fn summary_output_limit(context_window: Option<u64>) -> u64 {
    context_window
        .map(|window| (window / 10).clamp(256, 2_000))
        .unwrap_or(1_000)
}

pub fn accepts_summary(summary: &str, removed_tokens: u64) -> bool {
    !summary.trim().is_empty() && (conservative::estimate_tokens(summary) as u64) < removed_tokens
}

pub fn local_structured_summary(
    messages: &[kxai_core::tool::ChatMessage],
    max_tokens: u64,
) -> String {
    use kxai_core::tool::ChatRole;

    let latest_user = messages
        .iter()
        .enumerate()
        .rev()
        .find(|(_, message)| message.is_direct_user_request());
    let mut lines = vec!["## Compacted History".to_string()];
    if let Some((index, message)) = latest_user {
        lines.push(format!(
            "Latest removed user request ({}): {}",
            index + 1,
            snippet(&message.content, 320)
        ));
    }
    lines.push("Newest removed context:".into());
    for (index, message) in messages.iter().enumerate().rev() {
        let role = match message.role {
            ChatRole::User => "User",
            ChatRole::Assistant => "Assistant",
            ChatRole::Tool => "Tool",
        };
        let text = snippet(&message.content, 160);
        if !text.is_empty() {
            lines.push(format!("- {} {role}: {text}", index + 1));
        }
    }
    snippet(&lines.join("\n"), max_tokens.saturating_mul(4) as usize)
}

fn snippet(value: &str, max_chars: usize) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}

#[cfg(test)]
mod session_tests {
    use super::*;
    use kxai_core::tool::ChatMessage;

    #[test]
    fn split_keeps_complete_tool_turns() {
        let messages = vec![
            ChatMessage::user("old".repeat(40)),
            ChatMessage::assistant("calling"),
            ChatMessage::tool("call", "result"),
            ChatMessage::assistant("done"),
            ChatMessage::user("new"),
            ChatMessage::assistant("answer"),
        ];

        assert_eq!(whole_turn_split(&messages, Some(10)), Some(4));
        assert_eq!(
            messages[whole_turn_split(&messages, Some(10)).unwrap()].content,
            "new"
        );
    }

    #[test]
    fn fallback_prioritizes_latest_removed_user_request() {
        let summary = local_structured_summary(
            &[
                ChatMessage::user("first"),
                ChatMessage::assistant("reply"),
                ChatMessage::user("latest instruction"),
            ],
            100,
        );
        assert!(summary.contains("Latest removed user request (3): latest instruction"));
    }

    #[test]
    fn attachments_and_delegation_stay_grouped_with_their_direct_request() {
        let messages = vec![
            ChatMessage::user("old".repeat(40)),
            ChatMessage::untrusted_user("large attachment", "repository_file:src/lib.rs"),
            ChatMessage::user_instruction("delegate", "generated_agent_delegation"),
            ChatMessage::assistant("done"),
            ChatMessage::user("new request"),
            ChatMessage::assistant("answer"),
        ];

        assert_eq!(whole_turn_split(&messages, Some(10)), Some(4));
        let summary = local_structured_summary(&messages[..4], 100);
        assert!(summary.contains("Latest removed user request (1): old"));
        assert!(!summary.contains("Latest removed user request (3)"));
    }

    #[test]
    fn summary_limit_and_acceptance_reject_empty_or_nonshrinking_output() {
        assert_eq!(summary_output_limit(None), 1_000);
        assert_eq!(summary_output_limit(Some(1_000)), 256);
        assert_eq!(summary_output_limit(Some(50_000)), 2_000);
        assert!(!accepts_summary("", 10));
        assert!(!accepts_summary(&"x".repeat(40), 10));
        assert!(accepts_summary("short", 10));
    }
}
