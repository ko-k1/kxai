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
    Advise,
    /// As `advise`, and a `new_task` turn is delegated to a coding task
    /// without a chat model call (I-066).
    ///
    /// WHY the default: under `advise` a real model edited a routed file
    /// itself, skipping the task pipeline's validation, claims, and memory
    /// (I-082 F13).
    #[default]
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

/// What a turn's interaction belongs to (I-074 decision 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// An answer naming nothing of the project: kept out of later context.
    Ephemeral,
    /// A turn about the project's files or definitions, or a new task.
    Project,
    /// A client command.
    Conversation,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ephemeral => "ephemeral",
            Self::Project => "project",
            Self::Conversation => "conversation",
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
    pub scope: Scope,
}

impl Route {
    /// The line the model and the user read.
    pub fn line(&self) -> String {
        if self.targets.is_empty() {
            format!(
                "Routing: {} ({}; scope {})",
                self.class.as_str(),
                self.reason,
                self.scope.as_str()
            )
        } else {
            format!(
                "Routing: {} with targets {} ({}; scope {})",
                self.class.as_str(),
                self.targets.join(", "),
                self.reason,
                self.scope.as_str()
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
            scope: Scope::Conversation,
        };
    }
    let scanned = scan(text, &is_file, &files_of);
    let question = text.ends_with('?')
        || scanned
            .lower
            .first()
            .is_some_and(|first| QUESTION_WORDS.contains(&first.as_str()));
    let change = scanned.verb_at.map(|at| scanned.lower[at].clone());
    let (files, named) = (scanned.files, scanned.named);
    // WHY the files: a question about a named file is about the project,
    // and a later turn on that file may need its answer.
    let scope = if files.is_empty() {
        Scope::Ephemeral
    } else {
        Scope::Project
    };
    match (question, change, files.is_empty()) {
        (false, Some(verb), false) => Route {
            class: RouteClass::NewTask,
            targets: files.into_iter().collect(),
            reason: format!("names {} and asks to {verb}", named.join(", ")),
            scope: Scope::Project,
        },
        (true, _, _) => Route {
            class: RouteClass::Answer,
            targets: Vec::new(),
            reason: "asks a question".into(),
            scope,
        },
        (false, Some(verb), true) => Route {
            class: RouteClass::Answer,
            targets: Vec::new(),
            reason: format!("asks to {verb} but names no project file or definition"),
            scope: Scope::Ephemeral,
        },
        (false, None, _) => Route {
            class: RouteClass::Answer,
            targets: Vec::new(),
            reason: "asks for no change".into(),
            scope,
        },
    }
}

/// Whether `message` asks a question, as the router classes it: it ends
/// with `?` or starts with a question word (I-063 S2).
pub fn is_question(message: &str) -> bool {
    let text = message.trim();
    let first = text
        .split(|c: char| c.is_whitespace())
        .next()
        .unwrap_or_default()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    text.ends_with('?') || QUESTION_WORDS.contains(&first.as_str())
}

/// The most files [`named_files`] returns.
pub const NAMED_FILES: usize = 8;

/// The project files `message` names, by path or by a definition they
/// define, sorted, at most [`NAMED_FILES`] (I-062 S2): what a chat turn's
/// compiled context is about, for every class of turn.
pub fn named_files(
    message: &str,
    is_file: impl Fn(&str) -> bool,
    files_of: impl Fn(&str) -> Vec<String>,
) -> Vec<String> {
    scan(message.trim(), &is_file, &files_of)
        .files
        .into_iter()
        .take(NAMED_FILES)
        .collect()
}

/// What a message's words name.
struct Scanned {
    lower: Vec<String>,
    /// The first change verb's word, which names no definition.
    verb_at: Option<usize>,
    files: BTreeSet<String>,
    named: Vec<String>,
}

/// Words that, written plainly, are English or so generic a name that they
/// name no definition: `the new check` is about no function `new`.
const PLAIN_WORDS: &[&str] = &[
    "the", "and", "for", "but", "not", "are", "was", "you", "how", "why", "can", "does", "this",
    "that", "with", "from", "have", "what", "when", "which", "where", "who", "all", "any", "its",
    "our", "new", "get", "set", "run", "main", "into", "default", "len", "test", "data", "value",
    "error", "result", "file", "name", "type", "item", "list", "check", "then", "else",
];

/// Whether `raw`, a message's word, may name the definition `identifier`.
///
/// WHY: a plain short or common word (`a`, `the`, `new`) matched a definition
/// of that name, so "what is a trait?" named the project; a word written as
/// code (in backticks, with `::`, `_`, `()`, or an inner capital) always
/// may.
fn names_code(raw: &str, identifier: &str) -> bool {
    let code_like = raw.contains('`')
        || raw.contains("::")
        || raw.contains("()")
        || identifier.contains('_')
        || identifier.chars().skip(1).any(char::is_uppercase);
    code_like
        || (identifier.chars().count() >= 3
            && !PLAIN_WORDS.contains(&identifier.to_lowercase().as_str()))
}

fn scan(
    text: &str,
    is_file: &impl Fn(&str) -> bool,
    files_of: &impl Fn(&str) -> Vec<String>,
) -> Scanned {
    let (raw, words): (Vec<&str>, Vec<String>) = text
        .split(|c: char| c.is_whitespace())
        .map(|word| {
            let trimmed = word.trim_matches(|c: char| {
                matches!(
                    c,
                    '`' | '\'' | '"' | ',' | '.' | ';' | ':' | '(' | ')' | '?' | '!'
                )
            });
            (word, trimmed.to_owned())
        })
        .filter(|(_, word)| !word.is_empty())
        .unzip();
    let lower: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
    let verb_at = lower
        .iter()
        .position(|word| CHANGE_WORDS.contains(&word.as_str()));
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
            && names_code(raw[at], identifier)
        {
            let defining = files_of(identifier);
            if !defining.is_empty() {
                named.push(identifier.to_owned());
                files.extend(defining);
            }
        }
    }
    named.dedup();
    Scanned {
        lower,
        verb_at,
        files,
        named,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_common_or_short_word_names_no_definition_unless_written_as_code() {
        let is_file = |_: &str| false;
        let files_of = |name: &str| match name {
            "a" | "new" | "the" | "parse_line" | "Parser" | "add" => vec!["src/lib.rs".to_owned()],
            _ => Vec::new(),
        };
        let cases = [
            ("what is a trait?", Scope::Ephemeral),
            ("fix a bug", Scope::Ephemeral),
            ("add the new check", Scope::Ephemeral),
            ("what does `a` return?", Scope::Project),
            ("fix new() in the parser", Scope::Project),
            ("rename parse_line", Scope::Project),
            ("explain Parser", Scope::Project),
            ("rename add", Scope::Project),
        ];
        for (message, scope) in cases {
            assert_eq!(route(message, is_file, files_of).scope, scope, "{message}");
        }
        assert_eq!(
            route("fix a bug", is_file, files_of).class,
            RouteClass::Answer
        );
    }

    #[test]
    fn a_turn_s_scope_is_ephemeral_only_when_it_names_nothing_of_the_project() {
        let is_file = |path: &str| path == "src/lib.rs";
        let none = |_: &str| Vec::new();
        let cases = [
            ("what is a trait?", Scope::Ephemeral),
            ("explain lifetimes", Scope::Ephemeral),
            ("fix the build", Scope::Ephemeral),
            ("what does src/lib.rs do?", Scope::Project),
            ("fix src/lib.rs", Scope::Project),
            ("/compact", Scope::Conversation),
        ];
        for (message, scope) in cases {
            assert_eq!(route(message, is_file, none).scope, scope, "{message}");
        }
        assert!(
            route("what is a trait?", is_file, none)
                .line()
                .ends_with("; scope ephemeral)")
        );
    }

    #[test]
    fn a_question_ends_with_a_question_mark_or_starts_with_a_question_word() {
        assert!(is_question("does it build?"));
        assert!(is_question("Why does add fail"));
        assert!(!is_question("also handle the empty case in src/lib.rs"));
    }

    #[test]
    fn a_question_names_its_files_and_the_files_defining_its_definitions() {
        let is_file = |path: &str| path == "src/auth/session.rs" || path.starts_with("src/f");
        let files_of = |name: &str| match name {
            "TTL" => vec!["src/auth/session.rs".to_owned()],
            "total" => vec!["src/lib.rs".to_owned(), "src/math.rs".to_owned()],
            _ => Vec::new(),
        };

        assert_eq!(
            named_files(
                "Why does `TTL` matter, and what calls total?",
                is_file,
                files_of
            ),
            ["src/auth/session.rs", "src/lib.rs", "src/math.rs"]
        );
        assert_eq!(
            named_files("Look at src/auth/session.rs.", is_file, files_of),
            ["src/auth/session.rs"]
        );
        assert!(named_files("What is the weather?", is_file, files_of).is_empty());
        let many: String = (0..12)
            .map(|index| format!("src/f{index:02}.rs "))
            .collect();
        assert_eq!(named_files(&many, is_file, files_of).len(), NAMED_FILES);
    }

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
            "Routing: new_task with targets src/math.rs (names add and asks to rename; scope project)"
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
