//! The chat's model and thinking-level choice, and the `/models` pane that
//! makes it (I-043 S3, I-082 S8).
//!
//! The pane lists the agent's own model, the models chosen recently, the
//! declared model profiles, and every model the daemon's usable providers
//! serve (`model.list`), grouped by provider; typing filters it. A model is
//! sent by name as `provider/model`, so keys and endpoints never leave the
//! daemon.

use std::collections::HashMap;

use koteli_protocol::{AgentProfileEntry, ModelListResult};
use koteli_shared::reasoning::{ReasoningEffort, thinking_can_be_turned_off};

/// What answers this chat's turns, when it is not the agent role's own model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelChoice {
    /// Profile whose model answers, sent as `model_profile`; `None` keeps the
    /// role's profile.
    pub profile: Option<String>,
    /// The answering model, for display.
    pub model: Option<String>,
    /// The model as `provider/model`, sent as `model` (I-082 S8); wins over
    /// `profile`.
    pub model_id: Option<String>,
    /// Thinking level sent with every turn; `None` leaves it to the model.
    pub effort: Option<ReasoningEffort>,
}

impl ModelChoice {
    /// `model_id` chosen by name, as `/model provider/model` does.
    ///
    /// WHY `off` is dropped where it cannot be asked for: the title would say
    /// "thinking off" over a model that thinks.
    pub fn named(model_id: &str, effort: Option<ReasoningEffort>) -> Self {
        let effort = effort.filter(|level| *level != ReasoningEffort::Off || can_be_off(model_id));
        Self {
            profile: None,
            model: Some(model_id.to_owned()),
            model_id: Some(model_id.to_owned()),
            effort,
        }
    }
}

/// Whether the provider of `model_id` can be asked not to think.
fn can_be_off(model_id: &str) -> bool {
    koteli_protocol::split_model_id(model_id)
        .is_some_and(|(provider, _)| thinking_can_be_turned_off(provider))
}

/// What a row picks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRowKind {
    /// The agent role's own model.
    Agent,
    /// A declared profile's model, by profile name.
    Profile(String),
    /// A provider's model, as `provider/model`.
    Model(String),
}

/// One pane row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPickerRow {
    pub kind: ModelRowKind,
    /// The heading the row is listed under: `recent`, `profiles`, or the
    /// provider.
    pub group: String,
    /// What the row shows: the model, or `profile  model`.
    pub label: String,
    /// Levels the row offers beside the model's own default, `off` among
    /// them only where it can be asked for.
    pub levels: Vec<ReasoningEffort>,
}

/// The open `/models` pane: typing filters, `↑`/`↓` pick a row, `←`/`→` its
/// level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPicker {
    rows: Vec<ModelPickerRow>,
    pub query: String,
    /// Index into [`Self::visible`].
    pub selection: usize,
    /// The level shown; `None` is the model's own default.
    pub effort: Option<ReasoningEffort>,
    /// The daemon's model list has not arrived yet.
    pub loading: bool,
    /// Why some providers' own lists could not be read, one line each.
    pub problems: Vec<String>,
}

/// Every level a named model offers: the daemon passes any level on.
const ANY_LEVEL: [ReasoningEffort; 3] = [
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
];

/// The pane's rows before the daemon's model list arrives: the agent's own
/// model, then `recent` (newest first, `provider/model`), then the declared
/// profiles when the daemon honors them.
///
/// WHY profiles only with `reasoning`: a daemon from before I-043 ignores
/// `model_profile`, so offering it would mislead.
pub fn picker_rows(
    role_profile: &str,
    role_model: &str,
    profiles: &HashMap<String, AgentProfileEntry>,
    recent: &[String],
) -> Vec<ModelPickerRow> {
    let declared = |profile: Option<&AgentProfileEntry>| {
        let Some((profile, levels)) = profile.and_then(|p| Some((p, p.reasoning.as_ref()?))) else {
            return Vec::new();
        };
        let off = thinking_can_be_turned_off(&profile.provider).then_some(ReasoningEffort::Off);
        off.into_iter().chain(levels.iter().copied()).collect()
    };
    let mut rows = vec![ModelPickerRow {
        kind: ModelRowKind::Agent,
        group: "agent".into(),
        label: if role_model.is_empty() {
            "the agent's model".into()
        } else {
            role_model.to_owned()
        },
        levels: match profiles.get(role_profile) {
            // WHY by the model: Auto has no profile of its own, and the row
            // shows only the model that answers it.
            None => profiles
                .values()
                .any(|p| p.model == role_model && thinking_can_be_turned_off(&p.provider))
                .then_some(ReasoningEffort::Off)
                .into_iter()
                .collect(),
            role => declared(role),
        },
    }];
    rows.extend(recent.iter().map(|id| model_row("recent", id)));
    if profiles.values().any(|profile| profile.reasoning.is_some()) {
        let mut names: Vec<_> = profiles.keys().collect();
        names.sort();
        rows.extend(names.into_iter().map(|name| ModelPickerRow {
            kind: ModelRowKind::Profile(name.clone()),
            group: "profiles".into(),
            label: format!("{name}  {}", profiles[name].model),
            levels: declared(profiles.get(name)),
        }));
    }
    rows
}

fn model_row(group: &str, id: &str) -> ModelPickerRow {
    ModelPickerRow {
        kind: ModelRowKind::Model(id.to_owned()),
        group: group.to_owned(),
        label: id.to_owned(),
        levels: can_be_off(id)
            .then_some(ReasoningEffort::Off)
            .into_iter()
            .chain(ANY_LEVEL)
            .collect(),
    }
}

/// Distinct `provider/model` choices, newest first, at most `limit`.
pub fn recent_models<'a>(
    newest_first: impl IntoIterator<Item = Option<&'a str>>,
    limit: usize,
) -> Vec<String> {
    let mut recent: Vec<String> = Vec::new();
    for id in newest_first.into_iter().flatten() {
        if recent.len() == limit {
            break;
        }
        if !recent.iter().any(|seen| seen == id) {
            recent.push(id.to_owned());
        }
    }
    recent
}

/// The choice a saved session recorded, checked against the daemon's
/// profiles, with a notice when it no longer applies.
///
/// WHY drop a profile the daemon no longer reports, and its level with it:
/// the daemon would refuse the turn, and the role's profile may not declare
/// that level. A named model is kept: whether its provider is still usable
/// is the daemon's to say at the turn.
pub fn restored_choice(
    model_profile: Option<&str>,
    model_id: Option<&str>,
    effort: Option<ReasoningEffort>,
    profiles: &HashMap<String, AgentProfileEntry>,
) -> (ModelChoice, Option<String>) {
    if let Some(id) = model_id {
        return (ModelChoice::named(id, effort), None);
    }
    match model_profile {
        None => (
            ModelChoice {
                effort,
                ..ModelChoice::default()
            },
            None,
        ),
        Some(name) => match profiles.get(name) {
            Some(profile) => (
                ModelChoice {
                    profile: Some(name.to_string()),
                    model: Some(profile.model.clone()),
                    model_id: None,
                    effort,
                },
                None,
            ),
            None => (
                ModelChoice::default(),
                Some(format!(
                    "Model profile {name:?} is not declared any more; this chat uses the agent's model."
                )),
            ),
        },
    }
}

impl ModelPicker {
    /// The pane over `rows`, on the row and level of `current`, waiting for
    /// the daemon's model list when `loading`.
    pub fn new(rows: Vec<ModelPickerRow>, current: &ModelChoice, loading: bool) -> Self {
        let mut picker = Self {
            rows,
            query: String::new(),
            selection: 0,
            effort: current.effort,
            loading,
            problems: Vec::new(),
        };
        picker.select_current(current);
        picker.keep_offered_effort();
        picker
    }

    /// Add the daemon's models under their providers, keeping the selected
    /// row, or moving to `current` when the pane still shows it unfiltered.
    pub fn add_catalog(&mut self, result: &ModelListResult, current: &ModelChoice) {
        let selected = self.selected().map(|row| row.kind.clone());
        for provider in &result.providers {
            for model in &provider.models {
                let id = format!("{}/{model}", provider.provider);
                self.rows.push(model_row(&provider.provider, &id));
            }
            if let Some(error) = &provider.error {
                self.problems
                    .push(format!("{}: {error}", provider.provider));
            }
        }
        self.loading = false;
        match selected {
            Some(ModelRowKind::Agent) if self.query.is_empty() => {
                // WHY the level again: while the list loaded, the agent's
                // row, which may offer no level, dropped it.
                self.select_current(current);
                self.effort = current.effort;
            }
            Some(kind) => {
                if let Some(at) = self.visible().iter().position(|row| row.kind == kind) {
                    self.selection = at;
                }
            }
            None => self.selection = 0,
        }
        self.keep_offered_effort();
    }

    /// The daemon's list could not be read; the pane keeps what it has.
    pub fn catalog_failed(&mut self, reason: String) {
        self.loading = false;
        self.problems.push(reason);
    }

    /// The rows the query matches, in pane order. Every word of the query
    /// must appear in the row's heading or label, ignoring case.
    pub fn visible(&self) -> Vec<&ModelPickerRow> {
        let words: Vec<String> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.rows
            .iter()
            .filter(|row| {
                let text = format!("{} {}", row.group, row.label).to_lowercase();
                words.iter().all(|word| text.contains(word.as_str()))
            })
            .collect()
    }

    pub fn selected(&self) -> Option<&ModelPickerRow> {
        self.visible().get(self.selection).copied()
    }

    pub fn push_query(&mut self, character: char) {
        self.query.push(character);
        self.selection = 0;
        self.keep_offered_effort();
    }

    pub fn pop_query(&mut self) {
        self.query.pop();
        self.selection = 0;
        self.keep_offered_effort();
    }

    /// The model's own default (`None`) and the selected row's levels, lowest
    /// first.
    pub fn offered(&self) -> Vec<Option<ReasoningEffort>> {
        let mut offered = vec![None];
        if let Some(row) = self.selected() {
            offered.extend(row.levels.iter().copied().map(Some));
        }
        offered
    }

    pub fn select_previous(&mut self) {
        let len = self.visible().len().max(1);
        self.selection = (self.selection + len - 1) % len;
        self.keep_offered_effort();
    }

    pub fn select_next(&mut self) {
        self.selection = (self.selection + 1) % self.visible().len().max(1);
        self.keep_offered_effort();
    }

    pub fn lower_effort(&mut self) {
        self.step_effort(false);
    }

    pub fn raise_effort(&mut self) {
        self.step_effort(true);
    }

    /// The choice the pane shows; `None` when the filter matches nothing.
    pub fn choice(&self) -> Option<ModelChoice> {
        let row = self.selected()?;
        let effort = self.effort;
        Some(match &row.kind {
            ModelRowKind::Agent => ModelChoice {
                effort,
                ..ModelChoice::default()
            },
            ModelRowKind::Profile(name) => ModelChoice {
                profile: Some(name.clone()),
                model: row
                    .label
                    .strip_prefix(name.as_str())
                    .map(|model| model.trim().to_owned()),
                model_id: None,
                effort,
            },
            ModelRowKind::Model(id) => ModelChoice::named(id, effort),
        })
    }

    fn select_current(&mut self, current: &ModelChoice) {
        let wanted = match (&current.model_id, &current.profile) {
            (Some(id), _) => ModelRowKind::Model(id.clone()),
            (None, Some(name)) => ModelRowKind::Profile(name.clone()),
            (None, None) => ModelRowKind::Agent,
        };
        self.selection = self
            .visible()
            .iter()
            .position(|row| row.kind == wanted)
            .unwrap_or(0);
    }

    fn step_effort(&mut self, up: bool) {
        let offered = self.offered();
        let at = offered
            .iter()
            .position(|level| *level == self.effort)
            .unwrap_or(0);
        // WHY clamp, not wrap: left and right read as less and more thinking.
        let next = if up {
            (at + 1).min(offered.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        self.effort = offered[next];
    }

    /// WHY: a level the newly selected profile does not declare would be
    /// refused by the daemon, so it falls back to the model's default.
    fn keep_offered_effort(&mut self) {
        if !self.offered().contains(&self.effort) {
            self.effort = None;
        }
    }
}

impl super::ChatModel {
    /// The model that answers this chat with its level, or the empty string
    /// when the role's model is not known yet.
    pub fn model_display(&self) -> String {
        let model = self
            .model_choice
            .model
            .as_deref()
            .unwrap_or(&self.model_name);
        if model.is_empty() {
            return String::new();
        }
        model_label(model, self.model_choice.effort)
    }
}

/// `model` with the chosen level, as the footer and input title show it.
pub fn model_label(model: &str, effort: Option<ReasoningEffort>) -> String {
    match effort {
        Some(ReasoningEffort::Off) => format!("{model} · thinking off"),
        Some(level) => format!("{model} · {level}"),
        None => model.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_protocol::{ModelListOrigin, ProviderModels, ProviderSource};
    use koteli_shared::task::ToolPermissions;

    fn entry(model: &str, reasoning: Option<Vec<ReasoningEffort>>) -> AgentProfileEntry {
        AgentProfileEntry {
            name: model.into(),
            description: String::new(),
            provider: "openai".into(),
            model: model.into(),
            context_window: None,
            tool_permissions: ToolPermissions::default(),
            reasoning,
        }
    }

    fn profiles() -> HashMap<String, AgentProfileEntry> {
        HashMap::from([
            ("ask".to_string(), entry("small", Some(vec![]))),
            (
                "powerful".to_string(),
                entry("large", Some(vec![ReasoningEffort::High])),
            ),
        ])
    }

    fn catalog() -> ModelListResult {
        ModelListResult {
            providers: vec![
                ProviderModels {
                    provider: "groq".into(),
                    source: ProviderSource::Login,
                    default: false,
                    models: vec!["llama-70b".into(), "qwen-32b".into()],
                    origin: ModelListOrigin::Provider,
                    error: None,
                },
                ProviderModels {
                    provider: "lm-studio".into(),
                    source: ProviderSource::Login,
                    default: false,
                    models: vec![],
                    origin: ModelListOrigin::Known,
                    error: Some("the server could not be reached".into()),
                },
            ],
        }
    }

    fn labels(picker: &ModelPicker) -> Vec<String> {
        picker
            .visible()
            .iter()
            .map(|row| format!("{}: {}", row.group, row.label))
            .collect()
    }

    #[test]
    fn rows_list_the_agent_recent_profiles_then_each_providers_models() {
        let rows = picker_rows("ask", "small", &profiles(), &["groq/qwen-32b".into()]);
        let mut picker = ModelPicker::new(rows, &ModelChoice::default(), true);
        assert!(picker.loading);
        picker.add_catalog(&catalog(), &ModelChoice::default());
        assert!(!picker.loading);
        assert_eq!(
            labels(&picker),
            [
                "agent: small",
                "recent: groq/qwen-32b",
                "profiles: ask  small",
                "profiles: powerful  large",
                "groq: groq/llama-70b",
                "groq: groq/qwen-32b",
            ]
        );
        assert_eq!(
            picker.problems,
            ["lm-studio: the server could not be reached"]
        );
    }

    #[test]
    fn typing_filters_by_every_word_and_enter_names_the_model() {
        let rows = picker_rows("ask", "small", &profiles(), &[]);
        let mut picker = ModelPicker::new(rows, &ModelChoice::default(), true);
        picker.add_catalog(&catalog(), &ModelChoice::default());
        for character in "GROQ 70".chars() {
            picker.push_query(character);
        }
        assert_eq!(labels(&picker), ["groq: groq/llama-70b"]);
        picker.raise_effort();
        picker.raise_effort();
        assert_eq!(
            picker.choice(),
            Some(ModelChoice::named(
                "groq/llama-70b",
                Some(ReasoningEffort::Medium)
            ))
        );
        for character in "zz".chars() {
            picker.push_query(character);
        }
        assert_eq!(picker.choice(), None, "nothing matches");
        picker.pop_query();
        picker.pop_query();
        assert_eq!(labels(&picker).len(), 1);
    }

    #[test]
    fn a_profile_row_offers_only_its_declared_levels() {
        let rows = picker_rows("ask", "small", &profiles(), &[]);
        let mut picker = ModelPicker::new(rows, &ModelChoice::default(), false);
        picker.push_query('p');
        picker.push_query('o');
        picker.push_query('w');
        assert_eq!(
            picker.offered(),
            [None, Some(ReasoningEffort::High)],
            "no `off`: its provider is not known to take it"
        );
        picker.raise_effort();
        picker.raise_effort();
        assert_eq!(
            picker.choice(),
            Some(ModelChoice {
                profile: Some("powerful".into()),
                model: Some("large".into()),
                model_id: None,
                effort: Some(ReasoningEffort::High),
            })
        );
    }

    #[test]
    fn the_pane_opens_on_the_current_choice_once_its_model_is_listed() {
        let current = ModelChoice::named("groq/qwen-32b", Some(ReasoningEffort::Low));
        let rows = picker_rows("ask", "small", &profiles(), &[]);
        let mut picker = ModelPicker::new(rows, &current, true);
        assert_eq!(picker.selected().unwrap().kind, ModelRowKind::Agent);
        picker.add_catalog(&catalog(), &current);
        assert_eq!(
            picker.selected().unwrap().kind,
            ModelRowKind::Model("groq/qwen-32b".into())
        );
        assert_eq!(picker.effort, Some(ReasoningEffort::Low));
    }

    /// T-500: the pane said `off` to everyone who had chosen nothing, and
    /// nothing was sent. `off` is a choice of its own now, where it works.
    #[test]
    fn thinking_off_is_offered_and_chosen_where_it_can_be_asked_for() {
        let mut local = entry("qwen", Some(vec![]));
        local.provider = "lm-studio".into();
        let profiles = HashMap::from([("ask".to_string(), local)]);
        let recent = ["lm-studio/qwen".into(), "groq/qwen-32b".into()];
        let rows = picker_rows("ask", "qwen", &profiles, &recent);
        let mut picker = ModelPicker::new(rows, &ModelChoice::default(), false);

        assert_eq!(picker.offered(), [None, Some(ReasoningEffort::Off)]);
        // Live: Auto, where every chat starts, has no profile and had no level.
        assert_eq!(
            picker_rows("auto", "qwen", &profiles, &[])[0].levels,
            [ReasoningEffort::Off]
        );
        assert!(
            picker_rows("auto", "gpt", &profiles, &[])[0]
                .levels
                .is_empty()
        );
        assert_eq!(picker.choice(), Some(ModelChoice::default()));
        picker.select_next();
        picker.raise_effort();
        let off = ModelChoice::named("lm-studio/qwen", Some(ReasoningEffort::Off));
        assert_eq!(off.effort, Some(ReasoningEffort::Off));
        assert_eq!(picker.choice(), Some(off));
        picker.select_next();
        assert_eq!(
            picker.choice(),
            Some(ModelChoice::named("groq/qwen-32b", None)),
            "not where it would do nothing"
        );
        assert!(!picker.offered().contains(&Some(ReasoningEffort::Off)));

        let switched = ModelChoice::named("groq/qwen-32b", Some(ReasoningEffort::Off));
        assert_eq!(switched.effort, None, "nor when a chat changes model");
    }

    #[test]
    fn an_older_daemon_offers_no_profile_rows() {
        let older = HashMap::from([("powerful".to_string(), entry("large", None))]);
        let rows = picker_rows("ask", "", &older, &[]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "the agent's model");
    }

    #[test]
    fn recent_models_are_distinct_newest_first_and_bounded() {
        assert_eq!(
            recent_models(
                [Some("a/1"), None, Some("b/2"), Some("a/1"), Some("c/3")],
                2
            ),
            ["a/1", "b/2"]
        );
    }

    #[test]
    fn a_saved_choice_is_restored_named_model_first() {
        let (choice, notice) = restored_choice(
            Some("powerful"),
            Some("groq/llama-70b"),
            Some(ReasoningEffort::High),
            &profiles(),
        );
        assert_eq!(
            choice,
            ModelChoice::named("groq/llama-70b", Some(ReasoningEffort::High))
        );
        assert_eq!(notice, None);
        let (choice, notice) = restored_choice(
            Some("powerful"),
            None,
            Some(ReasoningEffort::High),
            &profiles(),
        );
        assert_eq!(choice.profile.as_deref(), Some("powerful"));
        assert_eq!(notice, None);
        let (choice, notice) = restored_choice(Some("removed"), None, None, &profiles());
        assert_eq!(choice, ModelChoice::default());
        assert!(notice.unwrap().contains("not declared any more"));
    }

    #[test]
    fn the_label_names_a_level_only_when_one_is_chosen() {
        assert_eq!(model_label("large", None), "large");
        assert_eq!(
            model_label("large", Some(ReasoningEffort::Off)),
            "large · thinking off"
        );
        assert_eq!(
            model_label("large", Some(ReasoningEffort::High)),
            "large · high"
        );
    }
}
