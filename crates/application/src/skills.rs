//! Skills (I-095 S2, ADR-0020): `SKILL.md` packages found in the project's
//! and the user's skill folders, listed to the root by name and description,
//! and loaded on use by the `skill` tool.
//!
//! WHY these folders: the reference harnesses read the same package from
//! them (Codex, pi, and Kilo the project's `.agents/skills`; Claude Code,
//! opencode, and Kilo `.claude/skills`), so a project written for them
//! guides koteli too, as its `AGENTS.md` does (D24).
//!
//! WHY found again for each turn: a skill the user adds or edits applies
//! from the next turn, with no command to reload it.
//!
//! WHY koteli reads the frontmatter itself: a skill needs three flat fields
//! (`name`, `description`, `disable-model-invocation`), and a YAML parser
//! would be a new production dependency for them.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use koteli_core::tool::ChatMessage;

/// The file that makes a folder a skill.
pub(crate) const SKILL_FILE: &str = "SKILL.md";
/// The project's skill folders, in the order they are read, under each
/// directory from the project root up to the repository root.
const PROJECT_FOLDERS: [&str; 2] = [".agents/skills", ".claude/skills"];
/// The user's koteli skill folder, under the koteli home (`~/.koteli`).
const KOTELI_FOLDER: &str = "skills";
/// The user's shared skill folder, under the user's home.
const SHARED_FOLDER: &str = ".agents/skills";
/// The most of the catalog a turn receives.
///
/// WHY bounded: the catalog goes with every call of a turn, so many skills
/// would crowd out the conversation; past the bound skills are listed by
/// name only, and the tool still loads them.
pub(crate) const MAX_CATALOG_BYTES: usize = 8 * 1024;
/// The most of a skill's instructions, or of one of its files, a call returns.
pub(crate) const MAX_LOAD_BYTES: usize = 32 * 1024;
/// The most of a `SKILL.md` read to find its frontmatter.
const MAX_SKILL_FILE_BYTES: u64 = 1024 * 1024;
const MAX_NAME_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 1024;
/// The source label the model sees on the catalog.
pub(crate) const CATALOG_SOURCE: &str = "skills";

/// Whose skill it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkillScope {
    /// Installed by the user, for every project.
    User,
    /// Arrived with the project.
    Project,
}

impl SkillScope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

/// One skill found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Skill {
    pub name: String,
    pub description: String,
    pub scope: SkillScope,
    /// The folder holding its `SKILL.md`.
    pub folder: PathBuf,
    /// False when its frontmatter says `disable-model-invocation: true`:
    /// listed to the user, never to the model.
    pub model_invocable: bool,
}

/// A `SKILL.md` that was not read as a skill, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Skipped {
    pub path: PathBuf,
    pub reason: String,
}

/// A skill another of the same name hides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hidden {
    pub skill: Skill,
    /// The folder of the skill that wins.
    pub by: PathBuf,
}

/// The skills found for one turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Skills {
    pub found: Vec<Skill>,
    pub skipped: Vec<Skipped>,
    pub hidden: Vec<Hidden>,
}

/// Where a turn's skills are looked for, in the order a name is decided:
/// the user's folders, then the user's extensions', then the project's,
/// nearest first.
pub(crate) struct SkillFolders {
    folders: Vec<(SkillScope, PathBuf)>,
}

impl SkillFolders {
    /// The folders for work in `project_root`, with the user's under
    /// `koteli_home` (`~/.koteli/skills`) and under the folder holding it
    /// (`~/.agents/skills`), then each loaded extension's in
    /// `koteli_home/extensions/`, in name order.
    ///
    /// WHY the user's home from the koteli home: the daemon then reads the
    /// same user as taught memory does, and a test's scratch home holds both.
    ///
    /// WHY an extension's skills are the user's, after the user's own: the
    /// user chose to install it, and the user's own skill wins a name, as
    /// the user's wins over a project's (I-097 S3, D44).
    pub(crate) fn new(koteli_home: &Path, project_root: &Path) -> Self {
        let mut folders = vec![(SkillScope::User, koteli_home.join(KOTELI_FOLDER))];
        if let Some(home) = koteli_home.parent() {
            folders.push((SkillScope::User, home.join(SHARED_FOLDER)));
        }
        let extensions = koteli_infrastructure::extensions::installed(koteli_home);
        folders.extend(
            extensions
                .loaded()
                .filter_map(koteli_infrastructure::extensions::Extension::skills_folder)
                .map(|folder| (SkillScope::User, folder)),
        );
        for dir in project_dirs(project_root) {
            for folder in PROJECT_FOLDERS {
                folders.push((SkillScope::Project, dir.join(folder)));
            }
        }
        Self { folders }
    }

    /// Every skill in the folders; on a name found twice the earlier folder
    /// wins and the other is hidden.
    pub(crate) fn find(&self) -> Skills {
        let mut skills = Skills::default();
        for (scope, folder) in &self.folders {
            for found in read_folder(*scope, folder, &mut skills.skipped) {
                match skills.found.iter().find(|skill| skill.name == found.name) {
                    Some(winner) => skills.hidden.push(Hidden {
                        by: winner.folder.clone(),
                        skill: found,
                    }),
                    None => skills.found.push(found),
                }
            }
        }
        skills
    }
}

/// The skills directly inside `folder`, read as the user's, and the
/// `SKILL.md` files that could not be read, for listing what an extension
/// adds (I-097 S3).
pub(crate) fn skills_in(folder: &Path) -> (Vec<Skill>, Vec<Skipped>) {
    let mut skipped = Vec::new();
    let skills = read_folder(SkillScope::User, folder, &mut skipped);
    (skills, skipped)
}

/// The project root and each directory above it up to the repository root,
/// nearest first; the project root alone when no repository holds it.
fn project_dirs(project_root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for dir in project_root.ancestors() {
        dirs.push(dir.to_path_buf());
        if dir.join(".git").exists() {
            return dirs;
        }
    }
    vec![project_root.to_path_buf()]
}

/// The skills directly inside `folder`, by name; a missing folder has none.
///
/// WHY a project's links are refused: a cloned repository could point a
/// skill at a file outside it, as the `AGENTS.md` loader refuses; the user's
/// own folders may link wherever the user keeps their skills.
fn read_folder(scope: SkillScope, folder: &Path, skipped: &mut Vec<Skipped>) -> Vec<Skill> {
    if scope == SkillScope::Project && folder_is_linked(folder) {
        if folder.exists() {
            skipped.push(Skipped {
                path: folder.to_path_buf(),
                reason: "a link: a project's skill folder may not be one".into(),
            });
        }
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    let mut skills = Vec::new();
    for dir in entries {
        let file = dir.join(SKILL_FILE);
        if scope == SkillScope::Project && (is_link(&dir) || is_link(&file)) {
            if file.exists() {
                skipped.push(Skipped {
                    path: file,
                    reason: "a link: a project's skill may not be one".into(),
                });
            }
            continue;
        }
        if !dir.is_dir() || !file.is_file() {
            continue;
        }
        match read_skill(&file) {
            Ok(front) => skills.push(Skill {
                name: front.name,
                description: front.description,
                scope,
                folder: dir,
                model_invocable: !front.disable_model_invocation,
            }),
            Err(reason) => skipped.push(Skipped { path: file, reason }),
        }
    }
    skills
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Whether `folder` or a folder above it, up to `.agents` or `.claude`, is a
/// link.
fn folder_is_linked(folder: &Path) -> bool {
    is_link(folder) || folder.parent().is_some_and(is_link)
}

/// A frontmatter's top-level `(key, value)` fields, in order.
type Fields = Vec<(String, String)>;

/// What a `SKILL.md`'s frontmatter says.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Frontmatter {
    name: String,
    description: String,
    disable_model_invocation: bool,
}

fn read_skill(file: &Path) -> Result<Frontmatter, String> {
    let text = read_text(file, MAX_SKILL_FILE_BYTES)?.0;
    let (fields, _) = split_frontmatter(&text)?;
    let field = |key: &str| {
        fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    };
    let name = field("name")
        .filter(|name| !name.is_empty())
        .ok_or("no `name` in its frontmatter")?;
    if !valid_name(&name) {
        return Err(format!(
            "`name` must be lowercase letters, digits, and single hyphens, at most \
             {MAX_NAME_CHARS} characters: `{name}`"
        ));
    }
    let description = field("description")
        .filter(|description| !description.is_empty())
        .ok_or("no `description` in its frontmatter")?;
    Ok(Frontmatter {
        name,
        description: cut_chars(&description, MAX_DESCRIPTION_CHARS),
        disable_model_invocation: field("disable-model-invocation")
            .is_some_and(|value| value.eq_ignore_ascii_case("true")),
    })
}

/// The name rule of the shared package: lowercase letters, digits, and
/// hyphens, no hyphen first, last, or doubled.
fn valid_name(name: &str) -> bool {
    name.chars().count() <= MAX_NAME_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
}

fn cut_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// The frontmatter's top-level fields, in order, and the body after it.
///
/// Reads the forms skills use: plain, quoted, and block (`>` and `|`)
/// values, a plain value continued on indented lines, and comments; a
/// nested map or list (such as `metadata:`) is read as an empty value.
fn split_frontmatter(text: &str) -> Result<(Fields, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let first = lines.next().unwrap_or_default();
    if first.trim_end() != "---" {
        return Err("no frontmatter: it must start with a `---` line".into());
    }
    let mut consumed = first.len();
    let mut front: Vec<&str> = Vec::new();
    let mut closed = false;
    for line in lines {
        consumed += line.len();
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        front.push(line.trim_end_matches(['\n', '\r']));
    }
    if !closed {
        return Err("its frontmatter has no closing `---` line".into());
    }
    Ok((fields(&front), &text[consumed..]))
}

fn fields(lines: &[&str]) -> Fields {
    let indented = |line: &str| line.starts_with(' ') || line.starts_with('\t');
    let mut fields = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        index += 1;
        if line.trim().is_empty() || line.trim_start().starts_with('#') || indented(line) {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let mut continued = Vec::new();
        while index < lines.len() && (indented(lines[index]) || lines[index].trim().is_empty()) {
            continued.push(lines[index].trim());
            index += 1;
        }
        while continued.last().is_some_and(|line| line.is_empty()) {
            continued.pop();
        }
        fields.push((key.trim().to_owned(), value_of(value.trim(), &continued)));
    }
    fields
}

fn value_of(value: &str, continued: &[&str]) -> String {
    let block = value.trim_end_matches(['-', '+']);
    if block == ">" || block == "|" {
        let separator = if block == ">" { " " } else { "\n" };
        return continued.join(separator).trim().to_owned();
    }
    if let Some(inner) = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        return inner.replace("\\\"", "\"").replace("\\\\", "\\");
    }
    if let Some(inner) = value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        return inner.replace("''", "'");
    }
    if value.is_empty() {
        // A nested map or list: no value of its own.
        return String::new();
    }
    let plain = value.split(" #").next().unwrap_or(value).trim();
    std::iter::once(plain)
        .chain(continued.iter().copied())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A file's text, at most `max` bytes, and whether it was cut there.
fn read_text(path: &Path, max: u64) -> Result<(String, bool), String> {
    let file = std::fs::File::open(path).map_err(|error| format!("unreadable: {error}"))?;
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("unreadable: {error}"))?;
    let cut = bytes.len() as u64 > max;
    bytes.truncate(max as usize);
    if bytes.contains(&0) {
        return Err("not a text file".into());
    }
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if cut {
        // WHY trimmed: the cut may fall inside a character.
        while text.ends_with('\u{FFFD}') {
            text.pop();
        }
    }
    Ok((text, cut))
}

impl Skills {
    /// The skills the model may load: every one found but those kept to the
    /// user's command.
    pub(crate) fn offered(&self) -> impl Iterator<Item = &Skill> {
        self.found.iter().filter(|skill| skill.model_invocable)
    }

    /// The skill named `name` the model may load.
    pub(crate) fn offered_named(&self, name: &str) -> Option<&Skill> {
        self.offered().find(|skill| skill.name == name)
    }

    /// The catalog for a turn, or `None` when the model may load no skill.
    ///
    /// WHY untrusted data: it carries a project's descriptions; what to do
    /// with a skill is the `skill` tool's description, which is the
    /// system's.
    pub(crate) fn catalog(&self) -> Option<ChatMessage> {
        let offered: Vec<&Skill> = self.offered().collect();
        if offered.is_empty() {
            return None;
        }
        let mut text = String::from(
            "Skills: instructions for particular tasks, each loaded with the `skill` tool. \
             The description says when a skill applies.\n",
        );
        let mut listed = 0;
        for skill in &offered {
            let full = format!(
                "\n- {} ({}): {}",
                skill.name,
                skill.scope.as_str(),
                skill.description
            );
            let short = format!("\n- {} ({})", skill.name, skill.scope.as_str());
            let line = if text.len() + full.len() <= MAX_CATALOG_BYTES {
                full
            } else if text.len() + short.len() <= MAX_CATALOG_BYTES {
                short
            } else {
                break;
            };
            text.push_str(&line);
            listed += 1;
        }
        if listed < offered.len() {
            text.push_str(&format!(
                "\n- and {} more not listed",
                offered.len() - listed
            ));
        }
        Some(ChatMessage::untrusted_user(text, CATALOG_SOURCE))
    }
}

impl Skills {
    /// The guidance for a turn the user started with `/<name>`: the skill's
    /// instructions, labelled as `skill` returns them (D26). Any skill found
    /// runs, one kept to the user's command included.
    pub(crate) fn run(&self, name: &str) -> Result<ChatMessage, String> {
        let Some(skill) = self.found.iter().find(|skill| skill.name == name) else {
            let names: Vec<&str> = self.found.iter().map(|skill| skill.name.as_str()).collect();
            return Err(if names.is_empty() {
                format!("no skill named `{name}`: no skill is installed here")
            } else {
                format!(
                    "no skill named `{name}`; the skills are: {}",
                    names.join(", ")
                )
            });
        };
        let body = skill.instructions()?;
        let text = format!(
            "The user ran the skill `{}` ({}) for this request: follow it.\n\n{body}",
            skill.name,
            skill.scope.as_str()
        );
        Ok(match skill.scope {
            SkillScope::User => ChatMessage::user_instruction(text, skill.source()),
            SkillScope::Project => ChatMessage::untrusted_user(text, skill.source()),
        })
    }
}

/// `skills.list`'s answer for `skills`.
pub(crate) fn summary(skills: &Skills) -> koteli_protocol::SkillsListResult {
    koteli_protocol::SkillsListResult {
        skills: skills
            .found
            .iter()
            .map(|skill| koteli_protocol::SkillSummary {
                name: skill.name.clone(),
                scope: skill.scope.as_str().into(),
                folder: skill.folder.display().to_string(),
                description: skill.description.clone(),
                model_invocable: skill.model_invocable,
            })
            .collect(),
        skipped: skills
            .skipped
            .iter()
            .map(|skipped| koteli_protocol::SkippedSkillSummary {
                path: skipped.path.display().to_string(),
                reason: skipped.reason.clone(),
            })
            .collect(),
        hidden: skills
            .hidden
            .iter()
            .map(|hidden| koteli_protocol::HiddenSkillSummary {
                name: hidden.skill.name.clone(),
                scope: hidden.skill.scope.as_str().into(),
                folder: hidden.skill.folder.display().to_string(),
                by: hidden.by.display().to_string(),
            })
            .collect(),
    }
}

impl Skill {
    /// The source label of what this skill's tool call returns.
    pub(crate) fn source(&self) -> String {
        format!("skill:{}:{}", self.scope.as_str(), self.name)
    }

    /// Its `SKILL.md` without the frontmatter, at most [`MAX_LOAD_BYTES`].
    pub(crate) fn instructions(&self) -> Result<String, String> {
        let path = self.inside(SKILL_FILE)?;
        let (text, _) = read_text(&path, MAX_SKILL_FILE_BYTES)?;
        let body = split_frontmatter(&text)
            .map(|(_, body)| body)?
            .trim_start_matches(['\n', '\r']);
        Ok(bounded(body))
    }

    /// The text of `relative`, a file in the skill's folder, at most
    /// [`MAX_LOAD_BYTES`].
    pub(crate) fn file(&self, relative: &str) -> Result<String, String> {
        let path = self.inside(relative)?;
        if !path.is_file() {
            return Err(format!(
                "`{relative}` is not a file in skill `{}`",
                self.name
            ));
        }
        let (text, cut) = read_text(&path, MAX_LOAD_BYTES as u64)?;
        Ok(if cut { with_cut_note(text) } else { text })
    }

    /// `relative` resolved inside the skill's folder, refusing an absolute
    /// path, `..`, and a link on the way.
    fn inside(&self, relative: &str) -> Result<PathBuf, String> {
        let refuse = |why: &str| Err(format!("`{relative}`: {why}"));
        let path = Path::new(relative);
        if relative.trim().is_empty() {
            return refuse("an empty path");
        }
        let mut resolved = self.folder.clone();
        for component in path.components() {
            match component {
                Component::Normal(part) => resolved.push(part),
                Component::CurDir => {}
                Component::ParentDir => return refuse("`..` leaves the skill's folder"),
                Component::RootDir | Component::Prefix(_) => {
                    return refuse("an absolute path; name a file inside the skill's folder");
                }
            }
            if is_link(&resolved) {
                return refuse("a link, which a skill's file may not be");
            }
        }
        Ok(resolved)
    }
}

fn bounded(text: &str) -> String {
    if text.len() <= MAX_LOAD_BYTES {
        return text.to_owned();
    }
    let mut end = MAX_LOAD_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    with_cut_note(text[..end].to_owned())
}

fn with_cut_note(text: String) -> String {
    format!("{text}\n\n[cut at {} KiB]", MAX_LOAD_BYTES / 1024)
}

#[cfg(test)]
mod tests {
    use koteli_shared::context::ContextTrust;
    use tempfile::TempDir;

    use super::*;

    /// A scratch home with `~/.koteli` and a project repository inside it.
    struct Fixture {
        _temp: TempDir,
        home: PathBuf,
        project: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = TempDir::new().unwrap();
            let home = temp.path().join("home");
            let project = temp.path().join("repo");
            std::fs::create_dir_all(home.join(".koteli")).unwrap();
            std::fs::create_dir_all(project.join(".git")).unwrap();
            Self {
                _temp: temp,
                home,
                project,
            }
        }

        fn koteli_home(&self) -> PathBuf {
            self.home.join(".koteli")
        }

        fn find(&self) -> Skills {
            self.find_in(&self.project)
        }

        fn find_in(&self, project_root: &Path) -> Skills {
            SkillFolders::new(&self.koteli_home(), project_root).find()
        }
    }

    fn write_skill(folder: &Path, name: &str, front: &str, body: &str) -> PathBuf {
        let dir = folder.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SKILL_FILE), format!("---\n{front}\n---\n{body}")).unwrap();
        dir
    }

    fn skill(folder: &Path, name: &str, description: &str) -> PathBuf {
        write_skill(
            folder,
            name,
            &format!("name: {name}\ndescription: {description}"),
            &format!("# {name}\n\nSteps of {name}.\n"),
        )
    }

    fn names(skills: &Skills) -> Vec<(String, &'static str)> {
        skills
            .found
            .iter()
            .map(|skill| (skill.name.clone(), skill.scope.as_str()))
            .collect()
    }

    #[test]
    fn the_users_folders_then_the_projects_two_are_read() {
        let fixture = Fixture::new();
        skill(
            &fixture.koteli_home().join("skills"),
            "own",
            "koteli's own.",
        );
        skill(
            &fixture.home.join(".agents/skills"),
            "shared",
            "the shared folder's.",
        );
        skill(
            &fixture.project.join(".agents/skills"),
            "agents",
            "the project's.",
        );
        skill(
            &fixture.project.join(".claude/skills"),
            "claude",
            "Claude Code's folder.",
        );

        let skills = fixture.find();

        assert_eq!(
            names(&skills),
            [
                ("own".into(), "user"),
                ("shared".into(), "user"),
                ("agents".into(), "project"),
                ("claude".into(), "project"),
            ]
        );
        assert_eq!(skills.found[2].description, "the project's.");
        assert_eq!(
            skills.found[2].folder,
            fixture.project.join(".agents/skills/agents")
        );
        assert!(
            skills.skipped.is_empty() && skills.hidden.is_empty(),
            "{skills:?}"
        );
    }

    /// An extension `name` in the fixture's koteli home with the skills
    /// `skills`, as `koteli-cli extension add` leaves it.
    fn extension(fixture: &Fixture, name: &str, skills: &[&str]) -> PathBuf {
        let folder = fixture.koteli_home().join("extensions").join(name);
        std::fs::create_dir_all(folder.join(".claude-plugin")).unwrap();
        std::fs::write(
            folder.join(".claude-plugin/plugin.json"),
            format!(r#"{{"name": "{name}"}}"#),
        )
        .unwrap();
        for skill_name in skills {
            skill(&folder.join("skills"), skill_name, &format!("{name}'s."));
        }
        folder
    }

    #[test]
    fn an_extensions_skills_are_the_users_after_the_users_own_and_before_the_projects() {
        let fixture = Fixture::new();
        skill(&fixture.koteli_home().join("skills"), "own", "the user's.");
        skill(
            &fixture.project.join(".agents/skills"),
            "shared",
            "the project's.",
        );
        let folder = extension(
            &fixture,
            "release-tools",
            &["release-notes", "own", "shared"],
        );
        extension(&fixture, "off", &["never"]);
        koteli_infrastructure::extensions::set_enabled(&fixture.koteli_home(), "off", false)
            .unwrap();

        let skills = fixture.find();

        assert_eq!(
            names(&skills),
            [
                ("own".into(), "user"),
                ("release-notes".into(), "user"),
                ("shared".into(), "user"),
            ],
            "a disabled extension's skill is never found"
        );
        assert_eq!(
            skills.found[0].description, "the user's.",
            "the user's own wins"
        );
        assert_eq!(
            skills.found[2].description, "release-tools's.",
            "an extension's wins over a project's"
        );
        assert_eq!(skills.found[1].folder, folder.join("skills/release-notes"));
        assert_eq!(skills.found[1].source(), "skill:user:release-notes");
        let hidden: Vec<(&str, &str)> = skills
            .hidden
            .iter()
            .map(|hidden| (hidden.skill.name.as_str(), hidden.skill.scope.as_str()))
            .collect();
        assert_eq!(hidden, [("own", "user"), ("shared", "project")]);
    }

    #[test]
    fn the_nearest_project_folder_wins_and_none_above_the_repository_is_read() {
        let fixture = Fixture::new();
        let sub = fixture.project.join("crates/app");
        skill(&fixture.project.join(".agents/skills"), "fmt", "outer");
        skill(&sub.join(".agents/skills"), "fmt", "inner");
        let outside = fixture.project.parent().unwrap().join(".agents/skills");
        skill(&outside, "beyond", "above the repository");

        let skills = fixture.find_in(&sub);

        assert_eq!(names(&skills), [("fmt".into(), "project")]);
        assert_eq!(skills.found[0].description, "inner");
        assert_eq!(skills.hidden.len(), 1);
        assert_eq!(skills.hidden[0].skill.description, "outer");
        assert_eq!(skills.hidden[0].by, sub.join(".agents/skills/fmt"));
    }

    #[test]
    fn with_no_repository_only_the_project_root_is_read() {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home/.koteli");
        let project = temp.path().join("loose/project");
        std::fs::create_dir_all(&home).unwrap();
        skill(&project.join(".agents/skills"), "here", "in the project");
        skill(
            &temp.path().join("loose/.agents/skills"),
            "above",
            "above it",
        );

        let skills = SkillFolders::new(&home, &project).find();

        assert_eq!(names(&skills), [("here".into(), "project")]);
    }

    #[test]
    fn the_users_skill_hides_the_projects_of_the_same_name() {
        let fixture = Fixture::new();
        let mine = skill(&fixture.home.join(".agents/skills"), "release", "mine");
        skill(
            &fixture.project.join(".agents/skills"),
            "release",
            "the repository's",
        );

        let skills = fixture.find();

        assert_eq!(names(&skills), [("release".into(), "user")]);
        assert_eq!(skills.found[0].description, "mine");
        assert_eq!(skills.hidden[0].skill.scope, SkillScope::Project);
        assert_eq!(skills.hidden[0].by, mine);
    }

    #[test]
    fn a_malformed_skill_md_is_skipped_with_its_reason_and_other_entries_are_ignored() {
        let fixture = Fixture::new();
        let folder = fixture.project.join(".agents/skills");
        std::fs::create_dir_all(folder.join("no-front")).unwrap();
        std::fs::write(folder.join("no-front/SKILL.md"), "# no frontmatter\n").unwrap();
        write_skill(&folder, "no-name", "description: nameless", "");
        write_skill(&folder, "no-description", "name: no-description", "");
        write_skill(&folder, "bad-name", "name: Bad_Name\ndescription: x", "");
        std::fs::create_dir_all(folder.join("unclosed")).unwrap();
        std::fs::write(folder.join("unclosed/SKILL.md"), "---\nname: unclosed\n").unwrap();
        std::fs::create_dir_all(folder.join("not-a-skill")).unwrap();
        std::fs::write(folder.join("README.md"), "the folder's notes").unwrap();
        skill(&folder, "good", "the one that reads");

        let skills = fixture.find();

        assert_eq!(names(&skills), [("good".into(), "project")]);
        let reasons: Vec<(String, &str)> = skills
            .skipped
            .iter()
            .map(|skipped| {
                let dir = skipped.path.parent().unwrap().file_name().unwrap();
                (dir.to_string_lossy().into_owned(), skipped.reason.as_str())
            })
            .collect();
        assert_eq!(reasons.len(), 5, "{reasons:?}");
        let reason = |dir: &str| reasons.iter().find(|(name, _)| name == dir).unwrap().1;
        assert!(reason("no-front").contains("must start with a `---` line"));
        assert!(reason("no-name").contains("no `name`"));
        assert!(reason("no-description").contains("no `description`"));
        assert!(reason("bad-name").contains("`Bad_Name`"));
        assert!(reason("unclosed").contains("no closing `---`"));
    }

    #[test]
    fn the_frontmatter_forms_skills_use_are_read() {
        let fixture = Fixture::new();
        let folder = fixture.project.join(".agents/skills");
        write_skill(
            &folder,
            "quoted",
            "# a comment\nname: \"quoted\"\ndescription: 'It''s quoted.'\nlicense: MIT",
            "",
        );
        write_skill(
            &folder,
            "folded",
            "name: folded\ndescription: >-\n  Folded over\n  two lines.\nmetadata:\n  author: someone\n  version: \"2\"",
            "",
        );
        write_skill(
            &folder,
            "plain",
            "name: plain # its name\ndescription: A plain value\n  continued here.\ndisable-model-invocation: true",
            "",
        );
        let long = "x".repeat(MAX_DESCRIPTION_CHARS + 10);
        write_skill(
            &folder,
            "long",
            &format!("name: long\ndescription: {long}"),
            "",
        );

        let skills = fixture.find();
        let described = |name: &str| {
            skills
                .found
                .iter()
                .find(|skill| skill.name == name)
                .unwrap_or_else(|| panic!("{name} not found: {skills:?}"))
                .clone()
        };

        assert_eq!(described("quoted").description, "It's quoted.");
        assert_eq!(described("folded").description, "Folded over two lines.");
        assert_eq!(
            described("plain").description,
            "A plain value continued here."
        );
        assert!(!described("plain").model_invocable);
        assert!(described("quoted").model_invocable);
        assert_eq!(
            described("long").description.chars().count(),
            MAX_DESCRIPTION_CHARS + 1
        );
        assert!(described("long").description.ends_with('…'));
        assert!(skills.skipped.is_empty(), "{:?}", skills.skipped);
    }

    #[test]
    fn the_catalog_lists_what_the_model_may_load_as_untrusted_data() {
        let fixture = Fixture::new();
        let folder = fixture.project.join(".agents/skills");
        skill(
            &fixture.home.join(".agents/skills"),
            "release",
            "Prepares a release.",
        );
        skill(&folder, "add-command", "Adds a command.");
        write_skill(
            &folder,
            "manual",
            "name: manual\ndescription: Only by command.\ndisable-model-invocation: true",
            "",
        );

        let skills = fixture.find();
        let catalog = skills.catalog().expect("a catalog");

        assert_eq!(catalog.trust, ContextTrust::UntrustedData);
        assert_eq!(catalog.source.as_deref(), Some(CATALOG_SOURCE));
        assert!(
            catalog
                .content
                .contains("\n- release (user): Prepares a release."),
            "{}",
            catalog.content
        );
        assert!(
            catalog
                .content
                .contains("\n- add-command (project): Adds a command.")
        );
        assert!(!catalog.content.contains("manual"), "{}", catalog.content);
        assert!(skills.offered_named("manual").is_none());
        assert!(skills.offered_named("release").is_some());
    }

    #[test]
    fn no_catalog_when_the_model_may_load_no_skill() {
        let fixture = Fixture::new();
        assert_eq!(fixture.find().catalog(), None, "no skill at all");
        write_skill(
            &fixture.project.join(".agents/skills"),
            "manual",
            "name: manual\ndescription: x\ndisable-model-invocation: true",
            "",
        );
        assert_eq!(
            fixture.find().catalog(),
            None,
            "only a skill kept to the user"
        );
    }

    #[test]
    fn past_the_bound_the_catalog_lists_names_only() {
        let fixture = Fixture::new();
        let folder = fixture.project.join(".agents/skills");
        let description = "d".repeat(900);
        for index in 0..40 {
            skill(&folder, &format!("skill-{index:02}"), &description);
        }

        let catalog = fixture.find().catalog().unwrap().content;

        assert!(catalog.len() <= MAX_CATALOG_BYTES, "{}", catalog.len());
        assert!(catalog.contains(&format!("\n- skill-00 (project): {description}")));
        assert!(
            catalog.contains("\n- skill-39 (project)"),
            "every name still listed"
        );
        assert!(!catalog.contains(&format!("\n- skill-39 (project): {description}")));
    }

    #[cfg(unix)]
    #[test]
    fn a_projects_linked_skill_is_refused_and_the_users_is_followed() {
        let fixture = Fixture::new();
        let elsewhere = fixture.project.parent().unwrap().join("elsewhere");
        skill(&elsewhere, "linked", "kept elsewhere");
        let project_folder = fixture.project.join(".agents/skills");
        std::fs::create_dir_all(&project_folder).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("linked"), project_folder.join("linked"))
            .unwrap();
        let user_folder = fixture.home.join(".agents/skills");
        std::fs::create_dir_all(&user_folder).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("linked"), user_folder.join("mine")).unwrap();

        let skills = fixture.find();

        assert_eq!(names(&skills), [("linked".into(), "user")]);
        assert_eq!(skills.found[0].folder, user_folder.join("mine"));
        assert_eq!(skills.skipped.len(), 1, "{:?}", skills.skipped);
        assert!(skills.skipped[0].reason.contains("a link"));
    }

    #[cfg(unix)]
    #[test]
    fn a_project_whose_skill_folder_is_a_link_has_no_skill() {
        let fixture = Fixture::new();
        let elsewhere = fixture.project.parent().unwrap().join("elsewhere");
        skill(&elsewhere.join("skills"), "far", "outside the project");
        std::os::unix::fs::symlink(&elsewhere, fixture.project.join(".agents")).unwrap();

        let skills = fixture.find();

        assert!(skills.found.is_empty(), "{skills:?}");
        assert!(skills.skipped[0].reason.contains("a link"));
    }

    #[test]
    fn a_skill_loads_its_instructions_and_the_files_in_its_folder() {
        let fixture = Fixture::new();
        let dir = skill(
            &fixture.project.join(".agents/skills"),
            "add-command",
            "Adds a command.",
        );
        std::fs::create_dir_all(dir.join("references")).unwrap();
        std::fs::write(dir.join("references/style.md"), "Use short names.\n").unwrap();
        let skills = fixture.find();
        let found = skills.offered_named("add-command").unwrap();

        assert_eq!(
            found.instructions().unwrap(),
            "# add-command\n\nSteps of add-command.\n"
        );
        assert_eq!(
            found.file("references/style.md").unwrap(),
            "Use short names.\n"
        );
        assert_eq!(
            found.file("./references/style.md").unwrap(),
            "Use short names.\n"
        );
        assert_eq!(found.source(), "skill:project:add-command");
    }

    #[test]
    fn a_skills_file_outside_its_folder_or_not_text_is_refused() {
        let fixture = Fixture::new();
        let dir = skill(&fixture.project.join(".agents/skills"), "tool", "x");
        std::fs::write(dir.join("blob.bin"), [0u8, 1, 2]).unwrap();
        std::fs::write(fixture.project.join("secret.txt"), "outside").unwrap();
        let skills = fixture.find();
        let found = skills.offered_named("tool").unwrap();

        for (path, why) in [
            ("../../../secret.txt", "`..`"),
            ("/etc/hostname", "absolute"),
            ("", "empty"),
            ("missing.md", "not a file"),
            ("references", "not a file"),
            ("blob.bin", "not a text file"),
        ] {
            let refused = found.file(path).unwrap_err();
            assert!(refused.contains(why), "{path}: {refused}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_inside_a_skills_folder_is_refused() {
        let fixture = Fixture::new();
        let dir = skill(&fixture.home.join(".agents/skills"), "mine", "x");
        std::fs::write(fixture.home.join("private.txt"), "private").unwrap();
        std::os::unix::fs::symlink(fixture.home.join("private.txt"), dir.join("notes.md")).unwrap();
        let skills = fixture.find();

        let refused = skills
            .offered_named("mine")
            .unwrap()
            .file("notes.md")
            .unwrap_err();

        assert!(refused.contains("a link"), "{refused}");
    }

    #[test]
    fn a_skill_the_user_runs_is_labelled_by_whose_it_is_and_an_unknown_name_is_refused() {
        let fixture = Fixture::new();
        assert_eq!(
            fixture.find().run("release").unwrap_err(),
            "no skill named `release`: no skill is installed here"
        );
        skill(
            &fixture.home.join(".agents/skills"),
            "release",
            "Prepares a release.",
        );
        skill(
            &fixture.project.join(".agents/skills"),
            "add-command",
            "Adds a command.",
        );
        write_skill(
            &fixture.project.join(".agents/skills"),
            "manual",
            "name: manual\ndescription: Only by command.\ndisable-model-invocation: true",
            "Run it by hand.\n",
        );
        let skills = fixture.find();

        let user = skills.run("release").unwrap();
        assert_eq!(user.trust, ContextTrust::UserInstruction);
        assert_eq!(user.source.as_deref(), Some("skill:user:release"));
        assert_eq!(
            user.content,
            "The user ran the skill `release` (user) for this request: follow it.\n\n# release\n\nSteps of release.\n"
        );
        let project = skills.run("add-command").unwrap();
        assert_eq!(project.trust, ContextTrust::UntrustedData);
        assert_eq!(project.source.as_deref(), Some("skill:project:add-command"));
        let manual = skills.run("manual").unwrap();
        assert!(
            manual.content.ends_with("Run it by hand.\n"),
            "a skill kept to the user runs by its command"
        );
        assert_eq!(
            skills.run("deploy").unwrap_err(),
            "no skill named `deploy`; the skills are: release, add-command, manual"
        );
    }

    #[test]
    fn the_listing_names_each_skill_and_each_skipped_or_hidden_one() {
        let fixture = Fixture::new();
        let mine = skill(&fixture.home.join(".agents/skills"), "release", "Mine.");
        let theirs = skill(
            &fixture.project.join(".agents/skills"),
            "release",
            "Theirs.",
        );
        write_skill(
            &fixture.project.join(".agents/skills"),
            "broken",
            "name: broken",
            "",
        );

        let listed = summary(&fixture.find());

        assert_eq!(listed.skills.len(), 1);
        assert_eq!(
            (
                listed.skills[0].name.as_str(),
                listed.skills[0].scope.as_str(),
                listed.skills[0].description.as_str()
            ),
            ("release", "user", "Mine.")
        );
        assert_eq!(listed.skills[0].folder, mine.display().to_string());
        assert!(listed.skills[0].model_invocable);
        assert_eq!(listed.hidden.len(), 1);
        assert_eq!(listed.hidden[0].folder, theirs.display().to_string());
        assert_eq!(listed.hidden[0].by, mine.display().to_string());
        assert_eq!(listed.skipped.len(), 1);
        assert!(listed.skipped[0].path.ends_with("broken/SKILL.md"));
        assert_eq!(
            listed.skipped[0].reason,
            "no `description` in its frontmatter"
        );
    }

    #[test]
    fn a_long_skill_is_cut_at_the_bound() {
        let fixture = Fixture::new();
        let body = "é".repeat(MAX_LOAD_BYTES);
        write_skill(
            &fixture.project.join(".agents/skills"),
            "long",
            "name: long\ndescription: x",
            &body,
        );
        std::fs::write(
            fixture.project.join(".agents/skills/long/big.md"),
            "a".repeat(MAX_LOAD_BYTES + 100),
        )
        .unwrap();
        let skills = fixture.find();
        let found = skills.offered_named("long").unwrap();

        let instructions = found.instructions().unwrap();
        assert!(
            instructions.ends_with("[cut at 32 KiB]"),
            "{}",
            &instructions[instructions.len() - 40..]
        );
        assert!(instructions.len() <= MAX_LOAD_BYTES + 32);
        let file = found.file("big.md").unwrap();
        assert!(file.ends_with("[cut at 32 KiB]"));
        assert!(file.starts_with(&"a".repeat(MAX_LOAD_BYTES)));
    }
}
