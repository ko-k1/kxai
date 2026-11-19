//! The chat's model and thinking-level choice, and the `/models` pane that
//! makes it (I-043 S3).
//!
//! WHY profiles: the daemon accepts another profile's model by name only, so
//! keys and endpoints never leave its configuration; a row is a profile.

use std::collections::HashMap;

use koteli_protocol::AgentProfileEntry;
use koteli_shared::reasoning::ReasoningEffort;

/// What answers this chat's turns, when it is not the agent role's own model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelChoice {
    /// Profile whose model answers, sent as `model_profile`; `None` keeps the
    /// role's profile.
    pub profile: Option<String>,
    /// That profile's model, for display.
    pub model: Option<String>,
    /// Thinking level sent with every turn; `None` or `Off` sends none.
    pub effort: Option<ReasoningEffort>,
}

/// One pane row: the role's own model first, then each daemon profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPickerRow {
    /// `None` for the role's own profile.
    pub profile: Option<String>,
    pub model: String,
    /// Levels beyond `off` the answering profile declares.
    pub levels: Vec<ReasoningEffort>,
}

/// The open `/models` pane: `↑`/`↓` pick a row, `←`/`→` its level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPicker {
    pub rows: Vec<ModelPickerRow>,
    pub selection: usize,
    pub effort: ReasoningEffort,
}

/// The pane's rows, or `None` when the daemon does not honor overrides.
///
/// WHY `None` on no `reasoning` field: a daemon from before I-043 ignores
/// `model_profile` and `reasoning_effort`, so offering them would mislead.
pub fn picker_rows(
    role_profile: &str,
    role_model: &str,
    profiles: &HashMap<String, AgentProfileEntry>,
) -> Option<Vec<ModelPickerRow>> {
    if !profiles.values().any(|profile| profile.reasoning.is_some()) {
        return None;
    }
    let declared = |profile: Option<&AgentProfileEntry>| {
        profile
            .and_then(|profile| profile.reasoning.clone())
            .unwrap_or_default()
    };
    let mut rows = vec![ModelPickerRow {
        profile: None,
        model: role_model.to_string(),
        levels: declared(profiles.get(role_profile)),
    }];
    let mut names: Vec<_> = profiles.keys().collect();
    names.sort();
    rows.extend(names.into_iter().map(|name| ModelPickerRow {
        profile: Some(name.clone()),
        model: profiles[name].model.clone(),
        levels: declared(profiles.get(name)),
    }));
    Some(rows)
}

/// The choice a saved session recorded, checked against the daemon's
/// profiles, with a notice when it no longer applies.
///
/// WHY drop a profile the daemon no longer reports, and its level with it:
/// the daemon would refuse the turn, and the role's profile may not declare
/// that level.
pub fn restored_choice(
    model_profile: Option<&str>,
    effort: Option<ReasoningEffort>,
    profiles: &HashMap<String, AgentProfileEntry>,
) -> (ModelChoice, Option<String>) {
    match model_profile {
        None => (
            ModelChoice {
                profile: None,
                model: None,
                effort,
            },
            None,
        ),
        Some(name) => match profiles.get(name) {
            Some(profile) => (
                ModelChoice {
                    profile: Some(name.to_string()),
                    model: Some(profile.model.clone()),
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
    /// The pane over `rows`, on the row and level of `current`.
    pub fn new(rows: Vec<ModelPickerRow>, current: &ModelChoice) -> Self {
        let selection = rows
            .iter()
            .position(|row| row.profile == current.profile)
            .unwrap_or(0);
        let mut picker = Self {
            rows,
            selection,
            effort: current.effort.unwrap_or(ReasoningEffort::Off),
        };
        picker.keep_offered_effort();
        picker
    }

    /// `off` and the selected row's declared levels, lowest first.
    pub fn offered(&self) -> Vec<ReasoningEffort> {
        let mut offered = vec![ReasoningEffort::Off];
        if let Some(row) = self.rows.get(self.selection) {
            offered.extend(row.levels.iter().copied());
        }
        offered
    }

    pub fn select_previous(&mut self) {
        let len = self.rows.len().max(1);
        self.selection = (self.selection + len - 1) % len;
        self.keep_offered_effort();
    }

    pub fn select_next(&mut self) {
        self.selection = (self.selection + 1) % self.rows.len().max(1);
        self.keep_offered_effort();
    }

    pub fn lower_effort(&mut self) {
        self.step_effort(false);
    }

    pub fn raise_effort(&mut self) {
        self.step_effort(true);
    }

    /// The choice the pane shows.
    pub fn choice(&self) -> ModelChoice {
        let row = &self.rows[self.selection];
        ModelChoice {
            profile: row.profile.clone(),
            model: row.profile.as_ref().map(|_| row.model.clone()),
            effort: (self.effort != ReasoningEffort::Off).then_some(self.effort),
        }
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
    /// refused by the daemon, so it falls back to `off`.
    fn keep_offered_effort(&mut self) {
        if !self.offered().contains(&self.effort) {
            self.effort = ReasoningEffort::Off;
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
    match effort.filter(|level| *level != ReasoningEffort::Off) {
        Some(level) => format!("{model} · {level}"),
        None => model.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        use ReasoningEffort::*;
        HashMap::from([
            ("build".into(), entry("small", Some(Vec::new()))),
            ("powerful".into(), entry("large", Some(vec![Low, High]))),
            ("fast".into(), entry("tiny", Some(vec![Medium]))),
        ])
    }

    #[test]
    fn rows_list_the_role_first_then_profiles_by_name_only_from_a_capable_daemon() {
        let rows = picker_rows("build", "small", &profiles()).unwrap();
        let names: Vec<_> = rows.iter().map(|row| row.profile.as_deref()).collect();
        assert_eq!(names, [None, Some("build"), Some("fast"), Some("powerful")]);
        assert_eq!(rows[0].model, "small");
        assert!(rows[0].levels.is_empty());
        assert_eq!(
            rows[3].levels,
            [ReasoningEffort::Low, ReasoningEffort::High]
        );

        let mut older = profiles();
        for profile in older.values_mut() {
            profile.reasoning = None;
        }
        assert_eq!(picker_rows("build", "small", &older), None);
    }

    #[test]
    fn arrows_pick_a_row_and_step_through_only_its_declared_levels() {
        use ReasoningEffort::*;
        let rows = picker_rows("build", "small", &profiles()).unwrap();
        let mut picker = ModelPicker::new(rows, &ModelChoice::default());
        assert_eq!((picker.selection, picker.effort), (0, Off));

        picker.raise_effort();
        assert_eq!(picker.effort, Off, "the role declares no levels");

        picker.select_previous();
        assert_eq!(
            picker.rows[picker.selection].profile.as_deref(),
            Some("powerful")
        );
        picker.raise_effort();
        assert_eq!(picker.effort, Low);
        picker.raise_effort();
        assert_eq!(picker.effort, High);
        picker.raise_effort();
        assert_eq!(picker.effort, High, "right stops at the highest level");
        assert_eq!(
            picker.choice(),
            ModelChoice {
                profile: Some("powerful".into()),
                model: Some("large".into()),
                effort: Some(High),
            }
        );

        picker.select_previous();
        assert_eq!(
            picker.rows[picker.selection].profile.as_deref(),
            Some("fast")
        );
        assert_eq!(picker.effort, Off, "high is not declared by fast");
        picker.raise_effort();
        assert_eq!(picker.effort, Medium);
        picker.lower_effort();
        picker.lower_effort();
        assert_eq!(picker.effort, Off, "left stops at off");
        assert_eq!(picker.choice().effort, None);

        picker.select_next();
        picker.select_next();
        assert_eq!(picker.selection, 0, "down wraps to the role's row");
        assert_eq!(picker.choice(), ModelChoice::default());
    }

    #[test]
    fn the_pane_opens_on_the_current_choice() {
        let rows = picker_rows("build", "small", &profiles()).unwrap();
        let current = ModelChoice {
            profile: Some("powerful".into()),
            model: Some("large".into()),
            effort: Some(ReasoningEffort::High),
        };
        let picker = ModelPicker::new(rows.clone(), &current);
        assert_eq!(picker.choice(), current);

        let gone = ModelChoice {
            profile: Some("removed".into()),
            model: Some("old".into()),
            effort: Some(ReasoningEffort::High),
        };
        let picker = ModelPicker::new(rows, &gone);
        assert_eq!((picker.selection, picker.effort), (0, ReasoningEffort::Off));
    }

    #[test]
    fn a_saved_choice_is_restored_only_while_its_profile_is_declared() {
        let (choice, notice) =
            restored_choice(Some("powerful"), Some(ReasoningEffort::High), &profiles());
        assert_eq!(
            choice,
            ModelChoice {
                profile: Some("powerful".into()),
                model: Some("large".into()),
                effort: Some(ReasoningEffort::High),
            }
        );
        assert_eq!(notice, None);

        let (choice, notice) = restored_choice(None, Some(ReasoningEffort::Low), &profiles());
        assert_eq!(choice.profile, None);
        assert_eq!(choice.effort, Some(ReasoningEffort::Low));
        assert_eq!(notice, None);

        let (choice, notice) =
            restored_choice(Some("removed"), Some(ReasoningEffort::High), &profiles());
        assert_eq!(choice, ModelChoice::default());
        assert!(notice.unwrap().contains("\"removed\""));
    }

    #[test]
    fn the_label_names_a_level_only_when_one_is_chosen() {
        assert_eq!(
            model_label("large", Some(ReasoningEffort::High)),
            "large · high"
        );
        assert_eq!(model_label("large", Some(ReasoningEffort::Off)), "large");
        assert_eq!(model_label("large", None), "large");
    }
}
