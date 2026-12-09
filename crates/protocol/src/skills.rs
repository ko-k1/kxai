//! The skills as clients list them (I-095 S3, ADR-0020): `skills.list`.

use serde::{Deserialize, Serialize};

/// One skill the daemon found for its project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSummary {
    /// The name `/<name>` runs it by.
    pub name: String,
    /// `user` (installed by the user, for every project) or `project`.
    pub scope: String,
    /// The folder holding its `SKILL.md`.
    pub folder: String,
    /// When it applies, as its frontmatter says.
    pub description: String,
    /// False when it is kept to the user's command
    /// (`disable-model-invocation: true`): never listed to the model.
    pub model_invocable: bool,
}

/// A `SKILL.md` the daemon did not read as a skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedSkillSummary {
    /// The `SKILL.md` or folder skipped.
    pub path: String,
    /// Why, such as a missing `description`.
    pub reason: String,
}

/// A skill another of the same name hides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiddenSkillSummary {
    pub name: String,
    pub scope: String,
    pub folder: String,
    /// The folder of the skill that wins the name.
    pub by: String,
}

/// The result of `skills.list`: the skills a turn here would find, in the
/// order a name is decided (the user's first), and the ones skipped or
/// hidden.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillsListResult {
    pub skills: Vec<SkillSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedSkillSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<HiddenSkillSummary>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_listing_is_pinned_and_its_empty_lists_are_omitted() {
        let result = SkillsListResult {
            skills: vec![SkillSummary {
                name: "release".into(),
                scope: "user".into(),
                folder: "/home/u/.agents/skills/release".into(),
                description: "Prepares a release.".into(),
                model_invocable: true,
            }],
            skipped: vec![SkippedSkillSummary {
                path: "/p/.agents/skills/broken/SKILL.md".into(),
                reason: "no `description` in its frontmatter".into(),
            }],
            hidden: vec![HiddenSkillSummary {
                name: "release".into(),
                scope: "project".into(),
                folder: "/p/.agents/skills/release".into(),
                by: "/home/u/.agents/skills/release".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({
                "skills": [{
                    "name": "release",
                    "scope": "user",
                    "folder": "/home/u/.agents/skills/release",
                    "description": "Prepares a release.",
                    "model_invocable": true
                }],
                "skipped": [{
                    "path": "/p/.agents/skills/broken/SKILL.md",
                    "reason": "no `description` in its frontmatter"
                }],
                "hidden": [{
                    "name": "release",
                    "scope": "project",
                    "folder": "/p/.agents/skills/release",
                    "by": "/home/u/.agents/skills/release"
                }]
            })
        );
        assert_eq!(
            serde_json::to_value(SkillsListResult::default()).unwrap(),
            json!({"skills": []})
        );
        let read: SkillsListResult = serde_json::from_value(json!({"skills": []})).unwrap();
        assert!(read.skipped.is_empty() && read.hidden.is_empty());
    }
}
