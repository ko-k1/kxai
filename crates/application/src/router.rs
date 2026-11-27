//! The deterministic interaction router (I-056 S5): what a chat message
//! names and asks, decided without a model ([design]).
//!
//! [design]: ../../../docs/semantic/interaction-routing.md

use std::collections::BTreeSet;

/// How the router's decision is used (`[router] mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouterMode {
    /// The turn's model is told the route, and the user sees it.
    #[default]
    Advise,
    /// As `advise`, and a `new_task` turn gets no file-writing tools.
    Decide,
    /// No route.
    Off,
}

/// What kind of turn a message asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteClass {
    /// A change to named files or definitions: delegate it.
    NewTask,
    /// A question, or a change naming nothing: answer it.
    Answer,
    /// A client command (`/…`).
    Control,
}

impl RouteClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NewTask => "new_task",
            Self::Answer => "answer",
            Self::Control => "control",
        }
    }
}

/// The router's decision for one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub class: RouteClass,
    /// The project files a `new_task` changes, sorted.
    pub targets: Vec<String>,
    /// Why, in one line.
    pub reason: String,
}

impl Route {
    /// The line the model and the user read.
    pub fn line(&self) -> String {
        if self.targets.is_empty() {
            format!("Routing: {} ({})", self.class.as_str(), self.reason)
        } else {
            format!(
                "Routing: {} with targets {} ({})",
                self.class.as_str(),
                self.targets.join(", "),
                self.reason
            )
        }
    }
}

const CHANGE_WORDS: &[&str] = &[
    "add",
    "change",
    "fix",
    "implement",
    "refactor",
    "remove",
    "rename",
    "update",
    "write",
    "delete",
    "create",
];
const QUESTION_WORDS: &[&str] = &["how", "what", "why", "explain", "show", "where", "which"];

/// Route `message`: `is_file` says whether a project-relative path names an
/// existing project file (through the path policy); `files_of` gives the
/// files defining a Rust definition of that name, if the world tracks one.
///
/// WHY a question wins over a change word: "how do I fix src/a.rs?" asks for
/// an answer, and delegating it would change code the user only asked about.
pub fn route(
    message: &str,
    is_file: impl Fn(&str) -> bool,
    files_of: impl Fn(&str) -> Vec<String>,
) -> Route {
    let text = message.trim();
    if text.starts_with('/') {
        return Route {
            class: RouteClass::Control,
            targets: Vec::new(),
            reason: "a client command".into(),
        };
    }
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace())
        .map(|word| {
            word.trim_matches(|c: char| {
                matches!(
                    c,
                    '`' | '\'' | '"' | ',' | '.' | ';' | ':' | '(' | ')' | '?' | '!'
                )
            })
            .to_owned()
        })
        .filter(|word| !word.is_empty())
        .collect();
    let lower: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
    let question = text.ends_with('?')
        || lower
            .first()
            .is_some_and(|first| QUESTION_WORDS.contains(&first.as_str()));
    let verb_at = lower
        .iter()
        .position(|word| CHANGE_WORDS.contains(&word.as_str()));
    let change = verb_at.map(|at| lower[at].clone());
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut named = Vec::new();
    for (at, word) in words.iter().enumerate() {
        let path = word.replace('\\', "/");
        if (path.contains('/') || path.contains('.')) && is_file(&path) {
            files.insert(path.clone());
            named.push(path);
            continue;
        }
        let identifier = word.rsplit("::").next().unwrap_or(word);
        if identifier.chars().all(|c| c.is_alphanumeric() || c == '_')
            && identifier
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
            // WHY only the verb's own word: a definition may be called `add`.
            && Some(at) != verb_at
        {
            let defining = files_of(identifier);
            if !defining.is_empty() {
                named.push(identifier.to_owned());
                files.extend(defining);
            }
        }
    }
    named.dedup();
    match (question, change, files.is_empty()) {
        (false, Some(verb), false) => Route {
            class: RouteClass::NewTask,
            targets: files.into_iter().collect(),
            reason: format!("names {} and asks to {verb}", named.join(", ")),
        },
        (true, _, _) => Route {
            class: RouteClass::Answer,
            targets: Vec::new(),
            reason: "asks a question".into(),
        },
        (false, Some(verb), true) => Route {
            class: RouteClass::Answer,
            targets: Vec::new(),
            reason: format!("asks to {verb} but names no project file or definition"),
        },
        (false, None, _) => Route {
            class: RouteClass::Answer,
            targets: Vec::new(),
            reason: "asks for no change".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routed(message: &str) -> Route {
        route(
            message,
            |path| ["src/math.rs", "src/app.rs", "README.md"].contains(&path),
            |name| match name {
                "add" => vec!["src/math.rs".into()],
                _ => Vec::new(),
            },
        )
    }

    #[test]
    fn a_change_naming_a_file_or_a_definition_is_a_new_task_with_its_files() {
        let by_file = routed("Fix the overflow in `src/app.rs`.");
        assert_eq!(by_file.class, RouteClass::NewTask);
        assert_eq!(by_file.targets, ["src/app.rs"]);
        assert_eq!(by_file.reason, "names src/app.rs and asks to fix");

        let by_definition = routed("please rename add to plus");
        assert_eq!(by_definition.targets, ["src/math.rs"]);
        assert_eq!(
            by_definition.line(),
            "Routing: new_task with targets src/math.rs (names add and asks to rename)"
        );
    }

    #[test]
    fn questions_unnamed_changes_and_commands_are_not_tasks() {
        assert_eq!(routed("How do I fix src/app.rs?").class, RouteClass::Answer);
        assert_eq!(routed("what does add do").class, RouteClass::Answer);
        let unnamed = routed("fix the build");
        assert_eq!(unnamed.class, RouteClass::Answer);
        assert_eq!(
            unnamed.reason,
            "asks to fix but names no project file or definition"
        );
        assert_eq!(routed("/tasks").class, RouteClass::Control);
        assert_eq!(
            routed("update ../etc/passwd").class,
            RouteClass::Answer,
            "not a project file"
        );
    }
}
