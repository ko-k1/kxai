use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use super::*;

/// A Claude Code plugin folder named `name` in `parent`: a manifest, a
/// skill, and a stdio server whose script sits in the folder.
fn plugin(parent: &Path, name: &str) -> PathBuf {
    let folder = parent.join(name);
    write(
        &folder.join(MANIFEST),
        &format!(
            r#"{{"name": "{name}", "version": "0.1.0", "description": "Release tools.", "author": {{"name": "t"}}}}"#
        ),
    );
    write(
        &folder.join("skills/release-notes/SKILL.md"),
        "---\nname: release-notes\ndescription: How a release entry is written.\n---\nSteps.\n",
    );
    write(&folder.join("mcp/server.py"), "print('hi')\n");
    write(
        &folder.join(".mcp.json"),
        r#"{"mcpServers": {"release-info": {
            "command": "python3",
            "args": ["${CLAUDE_PLUGIN_ROOT}/mcp/server.py"],
            "allow": ["codename"]
        }}}"#,
    );
    folder
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn names(installed: &InstalledExtensions) -> Vec<&str> {
    installed
        .extensions
        .iter()
        .map(|extension| extension.name.as_str())
        .collect()
}

#[test]
fn a_plugin_folder_is_read_for_its_skills_and_servers_its_root_its_folder() {
    let home = TempDir::new().unwrap();
    let folder = plugin(&home.path().join(EXTENSIONS_DIR), "release-tools");
    std::fs::create_dir_all(folder.join("commands")).unwrap();
    write(&folder.join("hooks/hooks.json"), "{}");

    let installed = installed(home.path());

    assert_eq!(installed.error, None);
    let extension = &installed.extensions[0];
    assert_eq!(extension.name, "release-tools");
    assert!(extension.loaded(), "{extension:?}");
    assert_eq!(extension.version.as_deref(), Some("0.1.0"));
    assert_eq!(extension.description.as_deref(), Some("Release tools."));
    assert_eq!(extension.skills_folder(), Some(folder.join(SKILLS_DIR)));
    assert_eq!(extension.servers.len(), 1);
    let server = &extension.servers[0];
    assert_eq!(server.name, "release-info");
    assert_eq!(
        server.config.args,
        [folder.join("mcp/server.py").display().to_string()],
        "${{CLAUDE_PLUGIN_ROOT}} is the extension's folder"
    );
    assert!(server.config.allow.is_empty(), "its allow is never read");
    assert_eq!(extension.not_loaded, ["commands", "hooks"]);
    assert_eq!(extension.source, None, "copied by hand: no record");
}

#[test]
fn a_broken_extension_is_skipped_with_why_and_the_others_load() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join(EXTENSIONS_DIR);
    plugin(&dir, "good");
    write(&plugin(&dir, "bad-manifest").join(MANIFEST), "{ not json");
    write(&plugin(&dir, "bad-servers").join(".mcp.json"), "[]");
    std::fs::create_dir_all(dir.join("no-manifest")).unwrap();
    plugin(&dir, "renamed");
    std::fs::rename(dir.join("renamed"), dir.join("moved")).unwrap();
    plugin(&dir, ".staging-x");

    let installed = installed(home.path());

    assert_eq!(
        names(&installed),
        [
            "bad-manifest",
            "bad-servers",
            "good",
            "moved",
            "no-manifest"
        ],
        "a folder starting with `.` is never read"
    );
    let reason = |name: &str| {
        let extension = installed
            .extensions
            .iter()
            .find(|extension| extension.name == name)
            .unwrap();
        assert!(!extension.loaded(), "{name} loaded");
        extension.error.clone().unwrap()
    };
    assert!(reason("bad-manifest").contains("not valid JSON"));
    assert!(reason("bad-servers").contains(".mcp.json"));
    assert!(reason("no-manifest").contains("no .claude-plugin/plugin.json"));
    assert!(reason("moved").contains("names `renamed`"));
    assert_eq!(
        installed
            .loaded()
            .map(|extension| extension.name.as_str())
            .collect::<Vec<_>>(),
        ["good"]
    );
}

#[test]
fn a_disabled_extension_and_unreadable_records_load_nothing() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join(EXTENSIONS_DIR);
    plugin(&dir, "one");
    plugin(&dir, "two");
    assert!(set_enabled(home.path(), "two", false).unwrap());
    assert!(
        !set_enabled(home.path(), "two", false).unwrap(),
        "already disabled"
    );

    let read = installed(home.path());
    assert_eq!(
        read.loaded()
            .map(|extension| extension.name.as_str())
            .collect::<Vec<_>>(),
        ["one"]
    );
    assert!(!read.extensions[1].enabled);

    assert!(set_enabled(home.path(), "two", true).unwrap());
    assert_eq!(installed(home.path()).loaded().count(), 2);

    for broken in ["schema_version = 2\n", "not toml ["] {
        std::fs::write(home.path().join(EXTENSIONS_FILE), broken).unwrap();
        let read = installed(home.path());
        assert!(read.error.is_some(), "{broken}");
        assert_eq!(read.loaded().count(), 0, "{broken}: nothing loads");
        assert_eq!(names(&read), ["one", "two"], "still listed");
    }
    assert_eq!(
        set_enabled(home.path(), "missing", true),
        Err(ExtensionError::NotInstalled("missing".into()))
    );
}

#[test]
fn a_server_name_the_user_or_an_earlier_extension_holds_is_skipped() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join(EXTENSIONS_DIR);
    for name in ["alpha", "beta"] {
        let folder = plugin(&dir, name);
        write(
            &folder.join(".mcp.json"),
            r#"{"mcpServers": {"release-info": {"command": "a"}, "docs": {"command": "b"}, "own": {"command": "c"}}}"#,
        );
    }
    let user: BTreeSet<String> = ["docs".to_owned()].into();

    let servers = extension_servers(&installed(home.path()), &user);

    let standing: Vec<(&str, &str, Option<String>)> = servers
        .iter()
        .map(|server| {
            (
                server.extension.as_str(),
                server.entry.name.as_str(),
                server
                    .taken_by
                    .as_ref()
                    .map(|holder| holder.reason(&server.entry.name)),
            )
        })
        .collect();
    assert_eq!(
        standing,
        [
            (
                "alpha",
                "docs",
                Some("your [mcp_servers.docs] is used instead".into())
            ),
            ("alpha", "own", None),
            ("alpha", "release-info", None),
            (
                "beta",
                "docs",
                Some("your [mcp_servers.docs] is used instead".into())
            ),
            (
                "beta",
                "own",
                Some("the extension `alpha`'s server of that name is used instead".into())
            ),
            (
                "beta",
                "release-info",
                Some("the extension `alpha`'s server of that name is used instead".into())
            ),
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_path_is_staged_without_links_or_git_and_installed_only_when_asked() {
    let home = TempDir::new().unwrap();
    let sources = TempDir::new().unwrap();
    let source = plugin(sources.path(), "release-tools");
    write(&source.join(".git/HEAD"), "ref: refs/heads/main\n");
    let secret = sources.path().join("secret.txt");
    write(&secret, "key");
    std::os::unix::fs::symlink(&secret, source.join("skills/release-notes/key.txt")).unwrap();

    let staged = stage(home.path(), source.to_str().unwrap()).unwrap();

    let target = home.path().join(EXTENSIONS_DIR).join("release-tools");
    assert_eq!(staged.extension.name, "release-tools");
    assert_eq!(staged.commit, None);
    assert_eq!(staged.links_left_out, 1);
    assert_eq!(
        staged.extension.servers[0].config.args,
        [target.join("mcp/server.py").display().to_string()],
        "the command line shown is the one that will run"
    );
    assert_eq!(
        installed(home.path()).extensions,
        Vec::new(),
        "nothing is installed before the yes"
    );

    let extension = staged.install().unwrap();
    assert_eq!(extension.folder, target);
    assert!(target.join("mcp/server.py").is_file());
    assert!(!target.join(".git").exists(), "no .git copied");
    assert!(
        !target.join("skills/release-notes/key.txt").exists(),
        "no link copied"
    );
    let read = installed(home.path());
    assert_eq!(names(&read), ["release-tools"]);
    assert_eq!(
        read.extensions[0].source.as_deref(),
        Some(source.canonicalize().unwrap().to_str().unwrap())
    );
    assert!(read.extensions[0].loaded());

    assert_eq!(
        stage(home.path(), source.to_str().unwrap()).unwrap_err(),
        ExtensionError::AlreadyInstalled("release-tools".into())
    );
    let dropped = std::fs::read_dir(home.path().join(EXTENSIONS_DIR))
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".staging-"))
        .count();
    assert_eq!(dropped, 0, "a refused or installed copy leaves no staging");
}

#[test]
fn a_folder_that_is_no_plugin_and_no_repository_is_refused() {
    let home = TempDir::new().unwrap();
    let sources = TempDir::new().unwrap();
    let error = stage(home.path(), sources.path().to_str().unwrap()).unwrap_err();
    assert!(
        matches!(&error, ExtensionError::Source(reason) if reason.contains("no .claude-plugin/plugin.json") && reason.contains("git could not clone")),
        "{error}"
    );

    let broken = plugin(sources.path(), "broken");
    write(&broken.join(".mcp.json"), "{");
    let error = stage(home.path(), broken.to_str().unwrap()).unwrap_err();
    assert!(
        matches!(&error, ExtensionError::NotAPlugin(reason) if reason.contains("not valid JSON")),
        "{error}"
    );
    assert_eq!(installed(home.path()).extensions, Vec::new());
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(status.status.success(), "git {args:?}: {status:?}");
}

#[test]
fn a_git_source_is_cloned_and_pinned_to_its_commit() {
    let home = TempDir::new().unwrap();
    let sources = TempDir::new().unwrap();
    let work = plugin(sources.path(), "release-tools");
    git(&work, &["init", "-q"]);
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "plugin"]);
    let bare = sources.path().join("release-tools.git");
    git(
        sources.path(),
        &[
            "clone",
            "-q",
            "--bare",
            work.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let head = Command::new("git")
        .arg("-C")
        .arg(&bare)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let head = String::from_utf8(head.stdout).unwrap().trim().to_owned();

    let url = format!("file://{}", bare.display());
    let staged = stage(home.path(), &url).unwrap();
    assert_eq!(staged.commit.as_deref(), Some(head.as_str()));
    staged.install().unwrap();

    let read = installed(home.path());
    let extension = &read.extensions[0];
    assert_eq!(extension.source.as_deref(), Some(url.as_str()));
    assert_eq!(extension.commit.as_deref(), Some(head.as_str()));
    assert!(
        !extension.folder.join(".git").exists(),
        "the commit is kept, not the repository"
    );
    assert!(extension.loaded());
}

#[test]
fn remove_takes_the_folder_and_its_record() {
    let home = TempDir::new().unwrap();
    let sources = TempDir::new().unwrap();
    let source = plugin(sources.path(), "release-tools");
    stage(home.path(), source.to_str().unwrap())
        .unwrap()
        .install()
        .unwrap();

    remove(home.path(), "release-tools").unwrap();

    assert_eq!(installed(home.path()).extensions, Vec::new());
    assert!(
        ExtensionRecords::in_home(home.path())
            .load()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        std::fs::read_dir(home.path().join(EXTENSIONS_DIR))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>(),
        [LOCK_FILE],
        "nothing left aside but the lock"
    );
    for name in ["release-tools", "../outside", ""] {
        assert_eq!(
            remove(home.path(), name),
            Err(ExtensionError::NotInstalled(name.into()))
        );
    }
    stage(home.path(), source.to_str().unwrap())
        .unwrap()
        .install()
        .expect("installed again once removed");
}

/// I-097 S5: each change to the records waits for the lock another
/// `koteli-cli extension` holds, so two at once never lose one's change,
/// such as a `disable` that leaves the extension enabled.
#[test]
fn a_records_change_waits_for_the_lock_another_holds() {
    let home = TempDir::new().unwrap();
    let sources = TempDir::new().unwrap();
    let source = plugin(sources.path(), "release-tools");
    stage(home.path(), source.to_str().unwrap())
        .unwrap()
        .install()
        .unwrap();
    let held = std::fs::File::create(home.path().join(EXTENSIONS_DIR).join(LOCK_FILE)).unwrap();
    held.lock().unwrap();
    let enabled =
        |home: &Path| ExtensionRecords::in_home(home).load().unwrap()["release-tools"].enabled;

    let at = home.path().to_path_buf();
    let disabling = std::thread::spawn(move || set_enabled(&at, "release-tools", false));
    std::thread::sleep(std::time::Duration::from_millis(300));

    assert!(
        enabled(home.path()) && !disabling.is_finished(),
        "nothing changes while another holds the lock"
    );
    drop(held);
    assert_eq!(disabling.join().unwrap(), Ok(true));
    assert!(!enabled(home.path()), "changed once the lock is free");
}

#[test]
fn the_records_file_is_pinned() {
    let home = TempDir::new().unwrap();
    let records = ExtensionRecords::in_home(home.path());
    records
        .save(
            &[
                (
                    "a".to_owned(),
                    ExtensionRecord {
                        source: Some("https://example.invalid/a.git".into()),
                        commit: Some("0123abcd".into()),
                        enabled: false,
                    },
                ),
                (
                    "b".to_owned(),
                    ExtensionRecord {
                        source: None,
                        commit: None,
                        enabled: true,
                    },
                ),
            ]
            .into(),
        )
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(home.path().join(EXTENSIONS_FILE)).unwrap(),
        "# The extensions in ~/.koteli/extensions/, kept by `koteli-cli extension`.\n\
         schema_version = 1\n\
         \n\
         [extensions.a]\n\
         source = \"https://example.invalid/a.git\"\n\
         commit = \"0123abcd\"\n\
         enabled = false\n\
         \n\
         [extensions.b]\n\
         enabled = true\n"
    );
    let loaded = records.load().unwrap();
    assert!(!loaded["a"].enabled);
    std::fs::write(
        home.path().join(EXTENSIONS_FILE),
        "schema_version = 1\n[extensions.c]\nsource = \"x\"\n",
    )
    .unwrap();
    assert!(records.load().unwrap()["c"].enabled, "enabled by default");
}
