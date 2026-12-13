//! The deterministic interaction router (I-056 S5): what a chat message
//! names and asks, decided without a model ([design]).
//!
//! [design]: ../../../docs/semantic/interaction-routing.md

use std::collections::BTreeSet;

/// How the router's decision is used (`[router] mode`).
///
/// WHY no mode delegates (I-087 S2): `decide` delegated a `new_task` turn
/// naming project files with no model call (I-066, the default since I-082
/// S5), so a message that followed earlier turns ("now fix that in …")
/// reached a worker that saw none of them, and a one-file change became a
/// task. Every message now reaches the turn's model, which makes the change
/// itself or delegates it; a `decide` setting is read as `advise`.
///
/// WHY `Off` by default (I-098 A1): no reference harness sends the model a
/// verdict about the user's message; `advise` stays for a user who sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RouterMode {
    /// The turn's model is told the route, and the user sees it.
    Advise,
    /// No route.
    #[default]
    Off,
}

/// Whether the project holds anything yet, as the router reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectState {
    /// The project root holds nothing but dot-entries (`.git`, `.koteli`):
    /// a project not started yet.
    Empty,
    /// The project root holds a file or directory a user made.
    NotEmpty,
}

/// What kind of turn a message asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteClass {
    /// A change: the router delegates it when it has targets (the named
    /// files or definitions' files, or the whole project in an empty one);
    /// with none, the turn's model finds the files and makes it itself or
    /// delegates it (I-086, I-087 S1).
    NewTask,
    /// A question, or a message asking for no change: answer it.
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
    /// Whether this is a `new_task` with targets, the route the user is shown.
    /// A `new_task` without them (I-086 S2) leaves the targets to the turn's
    /// model.
    pub fn is_targeted_task(&self) -> bool {
        self.class == RouteClass::NewTask && !self.targets.is_empty()
    }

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
    route_with_new_files(
        message,
        ProjectState::NotEmpty,
        is_file,
        |_| false,
        files_of,
    )
}

/// [`route`], where a change may also name files that do not exist yet:
/// `may_create` says whether a project-relative path is one a task may
/// create (through the path policy). A word names a new file when it is a
/// path with a `/`, or written in backticks, and ends in a file extension
/// ([`new_file_shaped`]). In an [`ProjectState::Empty`] project a change
/// that names nothing is a task over the whole project (`.`).
///
/// WHY (I-083 R3): a change is delegated with the router's targets and no
/// model call, so a new file it named and the router dropped was one its
/// worker could not write: "create src/stats.rs" ran with only the
/// existing files, and the worker put the module somewhere else.
pub fn route_with_new_files(
    message: &str,
    project: ProjectState,
    is_file: impl Fn(&str) -> bool,
    may_create: impl Fn(&str) -> bool,
    files_of: impl Fn(&str) -> Vec<String>,
) -> Route {
    let is_file = |path: &str| is_file(path);
    let may_create = |path: &str| may_create(path);
    route_scanned(message, project, &is_file, &may_create, &files_of)
}

fn route_scanned(
    message: &str,
    project: ProjectState,
    is_file: &impl Fn(&str) -> bool,
    may_create: &impl Fn(&str) -> bool,
    files_of: &impl Fn(&str) -> Vec<String>,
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
    let scanned = scan(text, is_file, files_of);
    let question = text.ends_with('?')
        || scanned
            .lower
            .first()
            .is_some_and(|first| QUESTION_WORDS.contains(&first.as_str()));
    let change = scanned.verb_at.map(|at| scanned.lower[at].clone());
    let (mut files, mut named) = (scanned.files, scanned.named);
    // WHY only for a change: a question or a request for no change makes
    // no file, and naming a file that is not there is about nothing yet.
    if !question && change.is_some() {
        for path in new_files(text, is_file, may_create) {
            named.push(path.clone());
            files.insert(path);
        }
    }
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
        // WHY the whole project (I-086 D1): a request to build in a project
        // with nothing yet can name no file, and routed `answer` it was the
        // model's to build or not; LM Studio answered with a menu (I-084).
        // The delegation is still confirmed, and the agent ignore policy
        // still keeps `.git` and `.koteli` out of a worker's reach.
        (false, Some(verb), true) if project == ProjectState::Empty => Route {
            class: RouteClass::NewTask,
            targets: vec![".".into()],
            reason: format!("asks to {verb} in an empty project"),
            scope: Scope::Project,
        },
        // WHY a task with no targets (I-086 D2): `answer` told the turn's
        // model a change was not one to make, and in auto mode the class is
        // the one signal it gets besides its prompt. The router cannot pick
        // the files, so the model does ([`Route::is_targeted_task`]). WHY the note
        // does not say to delegate (I-087 S1): the turn makes the change
        // itself when it is small or coupled, and its prompt says so; a
        // note saying "delegate it" contradicted the prompt. A change is
        // project work, so it is kept in later turns.
        (false, Some(verb), true) => Route {
            class: RouteClass::NewTask,
            targets: Vec::new(),
            reason: format!("asks to {verb} but names no project file or definition"),
            scope: Scope::Project,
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

/// The files `text` names that do not exist yet and `may_create` allows,
/// in the order named: words shaped as files ([`new_file_shaped`]).
fn new_files(
    text: &str,
    is_file: &impl Fn(&str) -> bool,
    may_create: &impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for raw in text.split(char::is_whitespace) {
        let quoted = raw.contains('`');
        let word = raw
            .trim_matches(|c: char| {
                matches!(
                    c,
                    '`' | '\'' | '"' | ',' | '.' | ';' | ':' | '(' | ')' | '?' | '!'
                )
            })
            .replace('\\', "/");
        if new_file_shaped(&word, quoted)
            && !is_file(&word)
            && may_create(&word)
            && !found.contains(&word)
        {
            found.push(word);
        }
    }
    found
}

/// Whether `word` reads as a file a change could create: a relative path
/// with a `/`, or any name written in backticks (`quoted`), whose last part
/// ends in an extension that starts with a letter; never a URL, an
/// absolute path, or a path that climbs out.
///
/// WHY backticks for a bare name: prose names libraries the same way
/// (`Node.js`, `Next.js`), and taking those as files would delegate them.
fn new_file_shaped(word: &str, quoted: bool) -> bool {
    if word.contains("://") || word.starts_with('/') || word.split('/').any(|part| part == "..") {
        return false;
    }
    if !word.contains('/') && !quoted {
        return false;
    }
    let file = word.rsplit('/').next().unwrap_or(word);
    let Some((stem, extension)) = file.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && extension.chars().next().is_some_and(char::is_alphabetic)
        && extension.chars().all(char::is_alphanumeric)
        && extension.len() <= 10
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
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
        // WHY the named files, not the scope: since I-086 S2 a change has
        // scope `project` whether or not it names anything.
        let cases = [
            ("what is a trait?", false),
            ("fix a bug", false),
            ("add the new check", false),
            ("what does `a` return?", true),
            ("fix new() in the parser", true),
            ("rename parse_line", true),
            ("explain Parser", true),
            ("rename add", true),
        ];
        for (message, names) in cases {
            assert_eq!(
                !named_files(message, is_file, files_of).is_empty(),
                names,
                "{message}"
            );
        }
        assert_eq!(
            route("what is a trait?", is_file, files_of).scope,
            Scope::Ephemeral
        );
        let unnamed = route("fix a bug", is_file, files_of);
        assert_eq!(unnamed.class, RouteClass::NewTask);
        assert!(unnamed.targets.is_empty(), "{:?}", unnamed.targets);
    }

    #[test]
    fn a_turn_s_scope_is_ephemeral_only_when_it_names_nothing_of_the_project() {
        let is_file = |path: &str| path == "src/lib.rs";
        let none = |_: &str| Vec::new();
        let cases = [
            ("what is a trait?", Scope::Ephemeral),
            ("explain lifetimes", Scope::Ephemeral),
            // I-086 D2: a change is project work even when it names nothing.
            ("fix the build", Scope::Project),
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

    /// I-083 R3: a change naming a file that does not exist yet keeps it as
    /// a target (the live run dropped `src/stats.rs`, and its worker inlined
    /// the module instead); prose that only looks like a file does not.
    #[test]
    fn a_change_naming_a_new_file_keeps_it_as_a_target() {
        let existing = ["src/lib.rs", "src/util.rs"];
        let routed = |message: &str| {
            route_with_new_files(
                message,
                ProjectState::NotEmpty,
                |path| existing.contains(&path),
                |path| !existing.contains(&path) && !path.starts_with("../"),
                |_| Vec::new(),
            )
        };

        let new_module = routed(
            "Create a new module src/stats.rs, declare it in src/lib.rs, and add title_case to src/util.rs.",
        );
        assert_eq!(new_module.class, RouteClass::NewTask);
        assert_eq!(
            new_module.targets,
            ["src/lib.rs", "src/stats.rs", "src/util.rs"]
        );

        let in_backticks = routed("Add `Cargo.toml` and `src/main.rs` for a todo CLI.");
        assert_eq!(in_backticks.targets, ["Cargo.toml", "src/main.rs"]);

        for prose in [
            "Rewrite the Node.js docs, e.g. at https://example.com/a/b.html",
            "Create a CLI like Next.js does",
            "Add ../outside/x.rs",
            "Change 1/2.5 to a third",
        ] {
            let route = routed(prose);
            assert!(route.targets.is_empty(), "{prose}: {:?}", route.targets);
        }
        assert!(
            route("Create src/stats.rs", |_| false, |_| Vec::new())
                .targets
                .is_empty(),
            "the plain router keeps existing files only"
        );
    }

    /// I-086 S1: in an empty project a change naming nothing is a task over
    /// the whole project, delegated without a model call; a question, a
    /// message with no change word, a command, and a change naming new files
    /// route as before, and in a project with files the same change is a
    /// task whose targets the turn's model chooses (S2).
    #[test]
    fn a_change_naming_nothing_in_an_empty_project_is_a_task_over_the_project() {
        let routed = |message: &str, project| {
            route_with_new_files(
                message,
                project,
                |_| false,
                |path| !path.starts_with("../"),
                |_| Vec::new(),
            )
        };
        let prompt = "create some useful cli for linux terminal qol";

        let empty = routed(prompt, ProjectState::Empty);
        assert_eq!(empty.class, RouteClass::NewTask);
        assert_eq!(empty.targets, ["."]);
        assert_eq!(empty.scope, Scope::Project);
        assert_eq!(
            empty.line(),
            "Routing: new_task with targets . (asks to create in an empty project; scope project)"
        );

        let cases: [(&str, ProjectState, RouteClass, &[&str]); 6] = [
            (prompt, ProjectState::NotEmpty, RouteClass::NewTask, &[]),
            (
                "how do I create a cli?",
                ProjectState::Empty,
                RouteClass::Answer,
                &[],
            ),
            (
                "a cli for linux terminal qol",
                ProjectState::Empty,
                RouteClass::Answer,
                &[],
            ),
            ("/init", ProjectState::Empty, RouteClass::Control, &[]),
            (
                "create `Cargo.toml` and src/main.rs for a todo cli",
                ProjectState::Empty,
                RouteClass::NewTask,
                &["Cargo.toml", "src/main.rs"],
            ),
            (
                "fix the build",
                ProjectState::NotEmpty,
                RouteClass::NewTask,
                &[],
            ),
        ];
        for (message, project, class, targets) in cases {
            let route = routed(message, project);
            assert_eq!(route.class, class, "{message} ({project:?})");
            assert_eq!(route.targets, targets, "{message} ({project:?})");
        }
    }

    #[test]
    fn questions_and_commands_are_not_tasks() {
        assert_eq!(routed("How do I fix src/app.rs?").class, RouteClass::Answer);
        assert_eq!(routed("what does add do").class, RouteClass::Answer);
        assert_eq!(routed("/tasks").class, RouteClass::Control);
    }

    /// I-086 S2: in a project with files a change naming nothing is a task
    /// with no targets the turn's model finds; the user is shown no route,
    /// and the request stays in later turns (scope `project`, where
    /// it was an ephemeral `answer`). Since I-087 S1 the note no longer tells
    /// the model to delegate it.
    #[test]
    fn a_change_naming_nothing_in_a_project_with_files_is_a_task_the_model_targets() {
        let unnamed = routed("add a --verbose flag that prints each step");
        assert_eq!(unnamed.class, RouteClass::NewTask);
        assert!(unnamed.targets.is_empty(), "{:?}", unnamed.targets);
        assert_eq!(unnamed.scope, Scope::Project);
        assert_eq!(
            unnamed.line(),
            "Routing: new_task (asks to add but names no project file or definition; \
             scope project)"
        );
        assert!(
            !unnamed.is_targeted_task(),
            "the router has no targets to show"
        );

        for message in ["fix the build", "update ../etc/passwd"] {
            let route = routed(message);
            assert_eq!(route.class, RouteClass::NewTask, "{message}");
            assert!(route.targets.is_empty(), "{message}: {:?}", route.targets);
        }
        assert!(routed("Fix the overflow in `src/app.rs`.").is_targeted_task());
        assert!(!routed("what does add do").is_targeted_task());
    }
}
