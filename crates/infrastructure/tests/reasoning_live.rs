//! Live checks that each provider family accepts the thinking-level request
//! shape koteli sends (T-191, I-043 S2).
//!
//! Each test sends one request at `low`, capped at [`MAX_TOKENS`] output
//! tokens, on the model of a `~/.koteli/agents.toml` profile: the one
//! `KOTELI_LIVE_<FAMILY>_PROFILE` names (`OPENAI`, `ANTHROPIC`, `GEMINI`),
//! else the first by name on that family's adapter, preferring one that
//! declares `reasoning` levels. A test refuses at once, naming why, when no
//! profile or key is there. They spend money, so they are ignored; run with
//! `cargo test -p koteli-infrastructure --test reasoning_live -- --ignored --nocapture --test-threads=1`.

use std::collections::HashMap;

use koteli_core::agent::AgentProfile;
use koteli_core::model::{Conversation, Message};
use koteli_infrastructure::agent_profiles::load_user_agent_profiles;
use koteli_infrastructure::model::provider::{create_backend, resolve_api_key};
use koteli_shared::config_dir;
use koteli_shared::reasoning::ReasoningEffort;

/// The output cap of each request. WHY this high: a reasoning model spends
/// its thinking from the same allowance, and a cap below what `low` thinks
/// can end in an empty answer that says nothing about the request shape.
const MAX_TOKENS: u64 = 1024;

/// An adapter koteli has, and so a request shape to check.
#[derive(Clone, Copy, PartialEq)]
enum Family {
    OpenAiCompatible,
    Anthropic,
    Gemini,
}

impl Family {
    fn of(provider: &str) -> Option<Self> {
        match provider {
            "anthropic" => Some(Self::Anthropic),
            "gemini" => Some(Self::Gemini),
            // WHY: `mock` calls nothing, and `opencode` is refused as a backend.
            "" | "mock" | "opencode" => None,
            _ => Some(Self::OpenAiCompatible),
        }
    }

    fn variable(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "KOTELI_LIVE_OPENAI_PROFILE",
            Self::Anthropic => "KOTELI_LIVE_ANTHROPIC_PROFILE",
            Self::Gemini => "KOTELI_LIVE_GEMINI_PROFILE",
        }
    }
}

/// The profile a test calls: the named one, else the first by name on
/// `family`'s adapter, one that declares `reasoning` levels first.
fn choose(
    family: Family,
    named: Option<String>,
    profiles: &HashMap<String, AgentProfile>,
) -> Result<AgentProfile, String> {
    let mut known: Vec<&String> = profiles.keys().collect();
    known.sort();
    if let Some(name) = named {
        let profile = profiles.get(&name).ok_or_else(|| {
            format!("no profile `{name}` in ~/.koteli/agents.toml (profiles: {known:?})")
        })?;
        return match Family::of(&profile.provider) == Some(family) {
            true => Ok(profile.clone()),
            false => Err(format!(
                "profile `{name}` uses provider `{}`, not this test's adapter",
                profile.provider
            )),
        };
    }
    let mut candidates: Vec<&AgentProfile> = profiles
        .values()
        .filter(|profile| Family::of(&profile.provider) == Some(family))
        .collect();
    candidates.sort_by_key(|profile| (profile.reasoning.is_empty(), profile.name.clone()));
    candidates.first().map(|profile| (*profile).clone()).ok_or_else(|| {
        format!(
            "no profile in ~/.koteli/agents.toml uses this adapter (profiles: {known:?}); add one or set {}",
            family.variable()
        )
    })
}

/// Sends one `low` request on `family`'s chosen profile, and panics with
/// the reason when it cannot run or the provider refuses it.
async fn check(family: Family) {
    let home = config_dir::home().expect("refused: no home directory");
    let environment = home.join(config_dir::ENV_FILE);
    if environment.exists() {
        // WHY no error text: a parse error quotes the line, which may hold a key.
        dotenvy::from_path_override(&environment)
            .unwrap_or_else(|_| panic!("refused: {} could not be parsed", environment.display()));
    }
    let profiles = load_user_agent_profiles();
    let profile = choose(family, std::env::var(family.variable()).ok(), &profiles)
        .unwrap_or_else(|reason| panic!("refused: {reason}"));
    let label = format!(
        "profile `{}` ({}, {})",
        profile.name, profile.provider, profile.model
    );
    let declared = Some(profile.api_key.clone()).filter(|key| !key.trim().is_empty());
    let key = resolve_api_key(&profile.provider, declared).unwrap_or_else(|| {
        panic!("refused: {label} has no API key: set its `api-key`, or its variable in the environment or ~/.koteli/.env")
    });
    let (backend, model) = create_backend(
        &profile.provider,
        Some(key),
        Some(&profile.model),
        profile.base_url.as_deref(),
        profile.temperature,
    )
    .unwrap_or_else(|error| panic!("refused: {label}: {error}"));

    let mut conversation = Conversation::new(
        None,
        vec![Message::user("Reply with the single word: ready")],
        MAX_TOKENS,
    );
    conversation.reasoning_effort = Some(ReasoningEffort::Low);
    println!("{label}: sending `low` (declares {:?})", profile.reasoning);
    match backend.think(conversation).await {
        Ok(response) => println!(
            "{label}: accepted on {model}: answer {:?}, {} reasoning chars, {:?} output tokens",
            response.content.chars().take(80).collect::<String>(),
            response.reasoning.chars().count(),
            response.usage.output_tokens,
        ),
        Err(error) => panic!("{label}: the provider refused `low`: {error}"),
    }
}

#[tokio::test]
#[ignore = "calls the OpenAI-compatible model of a ~/.koteli profile once, at most 1,024 output tokens"]
async fn an_openai_compatible_provider_accepts_a_reasoning_effort() {
    check(Family::OpenAiCompatible).await;
}

#[tokio::test]
#[ignore = "calls the Anthropic model of a ~/.koteli profile once, at most 1,024 output tokens"]
async fn anthropic_accepts_adaptive_thinking_at_an_effort() {
    check(Family::Anthropic).await;
}

#[tokio::test]
#[ignore = "calls the Gemini model of a ~/.koteli profile once, at most 1,024 output tokens"]
async fn gemini_accepts_a_thinking_setting() {
    check(Family::Gemini).await;
}
