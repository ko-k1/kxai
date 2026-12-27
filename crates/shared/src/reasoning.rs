//! How much a model reasons before it answers: the scale a chat turn picks
//! from and a profile declares (I-043).

use serde::{Deserialize, Serialize};

/// A thinking level on koteli's own scale; each provider adapter maps it onto
/// its request.
///
/// WHY a closed scale and not the provider's words: one choice in the TUI
/// must mean the same on every provider, and a profile can only declare
/// levels its adapter knows how to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    /// Do not think: asked of a provider that takes it
    /// ([`thinking_can_be_turned_off`]); any other is sent no reasoning
    /// setting, as when none is chosen.
    Off,
    Low,
    Medium,
    High,
}

impl ReasoningEffort {
    /// Every level, lowest first.
    pub const ALL: [Self; 4] = [Self::Off, Self::Low, Self::Medium, Self::High];

    /// The level's configuration and wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// The level named `name`, or `None` for any other text.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == name)
    }
}

/// Whether `provider` can be asked for an answer without thinking.
///
/// WHY only these two: they take `reasoning_effort: "none"` for every model
/// they serve (LM Studio measured, Ollama as documented), and their models
/// think unless asked not to. Elsewhere it depends on the model, and one
/// that must think refuses the whole request.
pub fn thinking_can_be_turned_off(provider: &str) -> bool {
    matches!(provider, "lm-studio" | "ollama")
}

impl std::fmt::Display for ReasoningEffort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_through_parse_and_serde() {
        for level in ReasoningEffort::ALL {
            assert_eq!(ReasoningEffort::parse(level.as_str()), Some(level));
            let json = serde_json::to_string(&level).unwrap();
            assert_eq!(json, format!("\"{level}\""));
            assert_eq!(
                serde_json::from_str::<ReasoningEffort>(&json).unwrap(),
                level
            );
        }
    }

    #[test]
    fn other_names_are_refused() {
        for name in ["", "High", "max", "minimal", " low"] {
            assert_eq!(ReasoningEffort::parse(name), None, "{name:?}");
        }
        assert!(serde_json::from_str::<ReasoningEffort>("\"max\"").is_err());
    }
}
