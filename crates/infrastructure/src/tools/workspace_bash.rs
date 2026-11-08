use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::repository::{Repository, WorkspaceRepository};
use koteli_core::tool::{Tool, ToolCall, ToolDef, ToolOutputSink, ToolResult};
use serde_json::{Value, json};

use crate::process::{CommandPolicy, OciSandboxRunner, ProcessOutput, ProcessRunner, ShellPolicy};
use crate::project_path::ProjectPathResolver;

use super::AgentIgnorePolicy;
use super::render_process_output;

/// OCI-backed shell tool whose filesystem changes are reconciled into the
/// same per-turn overlay used by repository file tools.
pub struct WorkspaceBash {
    executor: WorkspaceExecutor,
}

/// What a [`WorkspaceExecutor`] runs.
pub enum Invocation {
    /// A command line for the platform shell (`/bin/sh -lc` in OCI).
    Shell(String),
    /// A bare program name and its arguments, passed as argv with no shell.
    Program { program: String, args: Vec<String> },
}

/// Runs a process in a private copy of a turn's workspace and stages the
/// files it changed back into that workspace's overlay.
///
/// WHY shared: `bash` and operator-declared command tools must stage
/// changes the same way, so a turn's commit and `/undo` cover both.
pub struct WorkspaceExecutor {
    workspace: Arc<WorkspaceRepository>,
    policy: Arc<AgentIgnorePolicy>,
    runner: WorkspaceShellRunner,
}

enum WorkspaceShellRunner {
    Oci(OciSandboxRunner),
    UntrustedHost,
}

impl WorkspaceBash {
    pub fn new(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        runner: OciSandboxRunner,
    ) -> Self {
        Self {
            executor: WorkspaceExecutor::oci(workspace, policy, runner),
        }
    }

    pub fn untrusted_host(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
    ) -> Self {
        Self {
            executor: WorkspaceExecutor::untrusted_host(workspace, policy),
        }
    }
}

impl WorkspaceExecutor {
    /// Run in the OCI sandbox `runner` describes.
    pub fn oci(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        runner: OciSandboxRunner,
    ) -> Self {
        Self {
            workspace,
            policy,
            runner: WorkspaceShellRunner::Oci(runner),
        }
    }

    /// Run on the host, with the daemon's privileges.
    pub fn untrusted_host(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
    ) -> Self {
        Self {
            workspace,
            policy,
            runner: WorkspaceShellRunner::UntrustedHost,
        }
    }

    /// Whether processes run in the OCI sandbox rather than on the host.
    pub fn is_sandboxed(&self) -> bool {
        matches!(self.runner, WorkspaceShellRunner::Oci(_))
    }

    /// Run `invocation` in a fresh copy of the workspace and stage what it
    /// changed. A nonzero exit is output, not an error.
    pub async fn execute(
        &self,
        invocation: Invocation,
        workdir: Option<&Path>,
        timeout: Duration,
    ) -> Result<ProcessOutput, String> {
        self.execute_with_sink(invocation, workdir, timeout, None)
            .await
    }

    /// [`Self::execute`], reporting output to `sink` while it runs.
    pub async fn execute_streaming(
        &self,
        invocation: Invocation,
        workdir: Option<&Path>,
        timeout: Duration,
        sink: &dyn ToolOutputSink,
    ) -> Result<ProcessOutput, String> {
        self.execute_with_sink(invocation, workdir, timeout, Some(sink))
            .await
    }

    async fn execute_with_sink(
        &self,
        invocation: Invocation,
        workdir: Option<&Path>,
        timeout: Duration,
        sink: Option<&dyn ToolOutputSink>,
    ) -> Result<ProcessOutput, String> {
        let materialization = tempfile::tempdir().map_err(|error| error.to_string())?;
        let baseline = self.materialize(materialization.path()).await?;
        let output = match (&self.runner, invocation) {
            (WorkspaceShellRunner::Oci(runner), Invocation::Shell(command)) => match sink {
                Some(sink) => {
                    runner
                        .run_streaming(materialization.path(), &command, workdir, timeout, sink)
                        .await
                }
                None => {
                    runner
                        .run(materialization.path(), &command, workdir, timeout)
                        .await
                }
            },
            (WorkspaceShellRunner::Oci(runner), Invocation::Program { program, args }) => {
                runner
                    .run_program(materialization.path(), &program, &args, workdir, timeout)
                    .await
            }
            (WorkspaceShellRunner::UntrustedHost, invocation) => {
                let paths = ProjectPathResolver::new(materialization.path())
                    .map_err(|error| error.to_string())?;
                match invocation {
                    Invocation::Shell(command) => {
                        let runner = ProcessRunner::new_shell(
                            paths,
                            ShellPolicy::development_tools().with_sandbox(false),
                        );
                        match sink {
                            Some(sink) => {
                                runner
                                    .run_shell_streaming(&command, workdir, timeout, sink)
                                    .await
                            }
                            None => runner.run_shell(&command, workdir, timeout).await,
                        }
                    }
                    Invocation::Program { program, args } => {
                        ProcessRunner::new(paths, CommandPolicy::single_program(&program))
                            .run(&program, &args, workdir, timeout)
                            .await
                    }
                }
            }
        }
        .map_err(|error| error.to_string())?;
        self.reconcile(materialization.path(), baseline)
            .await
            .map_err(|error| format!("failed to stage sandbox changes: {error}"))?;
        Ok(output)
    }

    async fn materialize(&self, root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>, String> {
        let mut baseline = BTreeMap::new();
        for path in self
            .workspace
            .glob("**/*")
            .await
            .map_err(|error| error.to_string())?
        {
            if !self.policy.allows(&path, false) {
                continue;
            }
            let content = self
                .workspace
                .read_unrecorded(&path)
                .await
                .map_err(|error| error.to_string())?;
            let target = root.join(&path);
            if let Some(parent) = target.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|error| error.to_string())?;
            }
            tokio::fs::write(&target, &content)
                .await
                .map_err(|error| error.to_string())?;
            baseline.insert(path, content);
        }
        Ok(baseline)
    }

    async fn reconcile(
        &self,
        root: &Path,
        baseline: BTreeMap<PathBuf, Vec<u8>>,
    ) -> Result<(), String> {
        let current_paths = walk_files(root)?;
        let mut current = BTreeMap::new();
        for path in current_paths {
            if !self.policy.allows(&path, false) {
                continue;
            }
            let content = tokio::fs::read(root.join(&path))
                .await
                .map_err(|error| error.to_string())?;
            current.insert(path, content);
        }

        let paths: BTreeSet<_> = baseline.keys().chain(current.keys()).cloned().collect();
        for path in paths {
            let before = baseline.get(&path);
            let after = current.get(&path);
            if before == after {
                continue;
            }
            // WHY: the command changed the copy it was given, so its change is
            // based on those bytes; the commit then refuses it only if the
            // file moved on after the copy was taken.
            if let Some(before) = before {
                self.workspace
                    .base_on(&path, before)
                    .map_err(|error| error.to_string())?;
            }
            match after {
                Some(after) => self.workspace.write_file(&path, after).await,
                None => self.workspace.delete_file(&path).await,
            }
            .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[async_trait]
impl Tool for WorkspaceBash {
    fn def(&self) -> ToolDef {
        let description = match &self.executor.runner {
            WorkspaceShellRunner::Oci(_) => {
                "Execute a shell command in a networkless OCI sandbox at stable /workspace. Normal command results, including nonzero exits, stage filesystem changes for the current turn."
            }
            WorkspaceShellRunner::UntrustedHost => {
                "WARNING: UNTRUSTED HOST COMMAND. This runs with your operating-system permissions and may access or modify files, credentials, processes, or network resources outside the transactional workspace. External side effects cannot be detected or rolled back. Relative workspace changes are staged for the current turn."
            }
        };
        ToolDef {
            name: "bash".into(),
            description: description.into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" },
                    "timeout_secs": { "type": "integer", "default": 60 },
                    "workdir": { "type": "string", "description": "Project-relative working directory" }
                },
                "required": ["command"]
            }),
            is_destructive: true,
        }
    }

    fn requires_confirmation(&self, args: &Value) -> bool {
        match &self.executor.runner {
            WorkspaceShellRunner::Oci(_) => false,
            WorkspaceShellRunner::UntrustedHost => args
                .get("command")
                .and_then(Value::as_str)
                .is_none_or(command_requires_confirmation),
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        self.run(args, None).await
    }

    async fn invoke_streaming(&self, call: &ToolCall, output: &dyn ToolOutputSink) -> ToolResult {
        self.run(call.args.clone(), Some(output)).await
    }
}

impl WorkspaceBash {
    async fn run(&self, args: Value, output: Option<&dyn ToolOutputSink>) -> ToolResult {
        let Some(command) = args.get("command").and_then(Value::as_str) else {
            return ToolResult::Error("missing 'command' argument".into());
        };
        let timeout = Duration::from_secs(
            args.get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(60)
                .min(120),
        );
        let workdir = args.get("workdir").and_then(Value::as_str).map(Path::new);
        let executed = match output {
            Some(sink) => {
                self.executor
                    .execute_streaming(
                        Invocation::Shell(command.to_owned()),
                        workdir,
                        timeout,
                        sink,
                    )
                    .await
            }
            None => {
                self.executor
                    .execute(Invocation::Shell(command.to_owned()), workdir, timeout)
                    .await
            }
        };
        let output = match executed {
            Ok(output) => output,
            Err(error) => return ToolResult::Error(error),
        };
        ToolResult::Text(render_process_output(&output))
    }
}

fn command_requires_confirmation(command: &str) -> bool {
    let normalized = command.trim();
    if normalized.is_empty()
        || normalized.contains("..")
        || normalized.contains(":\\")
        || normalized.contains(":/")
        || normalized.starts_with('/')
        || normalized.starts_with("\\\\")
        || normalized.contains('`')
        || normalized.contains("$(")
        || normalized.contains("${")
    {
        return true;
    }

    normalized
        .split([';', '|'])
        .flat_map(|part| part.split("&&"))
        .flat_map(|part| part.split("||"))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .any(segment_requires_confirmation)
}

fn segment_requires_confirmation(segment: &str) -> bool {
    let words: Vec<_> = segment.split_whitespace().collect();
    let Some(program) = words.first().map(|word| {
        word.trim_matches(['\'', '"'])
            .to_ascii_lowercase()
            .replace(".exe", "")
    }) else {
        return true;
    };
    let subcommand = words
        .get(1)
        .map(|word| word.trim_matches(['\'', '"']).to_ascii_lowercase());

    match program.as_str() {
        "pwd" | "ls" | "dir" | "gci" | "get-childitem" | "rg" | "grep" | "find" | "cat"
        | "type" | "gc" | "get-content" | "head" | "tail" | "wc" | "tree" | "echo"
        | "write-output" | "mkdir" | "md" | "new-item" | "touch" | "cp" | "copy" | "copy-item"
        | "mv" | "move" | "move-item" | "sed" | "sort" | "uniq" | "diff" | "where"
        | "where-object" | "select-string" | "jq" | "blake3" | "sha256sum" => false,
        "cargo" => !matches!(
            subcommand.as_deref(),
            Some("build" | "check" | "clippy" | "fmt" | "metadata" | "test" | "tree" | "version")
        ),
        "git" => !matches!(
            subcommand.as_deref(),
            Some("diff" | "log" | "show" | "status" | "version")
        ),
        "npm" | "pnpm" | "yarn" => !matches!(
            subcommand.as_deref(),
            Some("build" | "lint" | "test" | "typecheck")
        ),
        "pytest" | "ruff" | "mypy" | "tsc" | "eslint" | "prettier" => false,
        "python" | "python3" | "node" | "deno" | "bun" => true,
        "rm" | "del" | "erase" | "rmdir" | "rd" | "remove-item" | "curl" | "wget"
        | "invoke-webrequest" | "ssh" | "scp" | "sudo" | "docker" | "podman" | "kubectl"
        | "format" | "mkfs" | "dd" | "shutdown" | "reboot" => true,
        _ => true,
    }
}

fn walk_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    fn visit(root: &Path, directory: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
        let entries = std::fs::read_dir(directory)
            .map_err(|error| format!("read_dir {}: {error}", directory.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let metadata = entry
                .metadata()
                .map_err(|error| format!("metadata {}: {error}", entry.path().display()))?;
            if metadata.is_dir() {
                visit(root, &entry.path(), paths)?;
            } else if metadata.is_file() {
                paths.push(
                    entry
                        .path()
                        .strip_prefix(root)
                        .map_err(|error| error.to_string())?
                        .to_path_buf(),
                );
            }
        }
        Ok(())
    }
    let mut paths = Vec::new();
    visit(root, root, &mut paths)?;
    paths.sort();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Instant;

    use super::command_requires_confirmation;
    use super::*;
    use crate::repository::WorkingTreeRepository;

    /// A host `bash` over a working tree holding `seed.txt`.
    fn host_bash() -> (tempfile::TempDir, Arc<WorkspaceRepository>, WorkspaceBash) {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("seed.txt"), "seed\n").unwrap();
        let base = Arc::new(WorkingTreeRepository::new(root.path().to_path_buf()));
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let bash = WorkspaceBash::untrusted_host(workspace.clone(), policy);
        (root, workspace, bash)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn host_bash_stages_its_changes_and_reports_nonzero_exits_as_output() {
        let (root, workspace, bash) = host_bash();

        let result = bash
            .call(json!({ "command": "cat seed.txt > copy.txt; rm seed.txt; echo done; exit 3" }))
            .await;

        let ToolResult::Text(text) = result else {
            panic!("a nonzero exit is output: {result:?}");
        };
        assert!(text.starts_with("exit code: 3"), "{text}");
        assert!(text.contains("stdout:\ndone"), "{text}");
        assert_eq!(
            workspace.read_file(Path::new("copy.txt")).await.unwrap(),
            b"seed\n"
        );
        assert!(!workspace.exists(Path::new("seed.txt")).await.unwrap());
        assert!(
            root.path().join("seed.txt").exists(),
            "the project is untouched"
        );
        assert!(
            !root.path().join("copy.txt").exists(),
            "the project is untouched"
        );
    }

    #[derive(Default)]
    struct RecordingSink {
        chunks: Mutex<Vec<Vec<u8>>>,
        first_at: Mutex<Option<Instant>>,
    }

    impl ToolOutputSink for RecordingSink {
        fn output(&self, _stream: koteli_core::tool::ToolOutputStream, bytes: &[u8]) {
            self.first_at
                .lock()
                .expect("recording sink")
                .get_or_insert_with(Instant::now);
            self.chunks
                .lock()
                .expect("recording sink")
                .push(bytes.to_vec());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_streaming_host_bash_call_reports_output_while_it_runs() {
        let (_root, _workspace, bash) = host_bash();
        let call = ToolCall {
            id: "call-1".into(),
            name: "bash".into(),
            args: json!({ "command": "printf 'one\\n'; sleep 0.2; printf 'two\\n'" }),
        };
        let sink = RecordingSink::default();

        let result = bash.invoke_streaming(&call, &sink).await;

        let ToolResult::Text(text) = result else {
            panic!("a zero exit is text: {result:?}");
        };
        assert!(text.contains("one\n"), "{text}");
        assert!(text.contains("two\n"), "{text}");
        let first_at = sink
            .first_at
            .lock()
            .expect("recording sink")
            .expect("the first chunk reached the sink");
        assert!(
            first_at.elapsed() >= Duration::from_millis(150),
            "output arrived before the command finished its sleep"
        );
        assert!(
            !sink.chunks.lock().expect("recording sink").is_empty(),
            "the sink saw the command's output"
        );
    }

    /// A turn transaction over `workspace`, already begun.
    async fn turn(
        workspace: &Arc<WorkspaceRepository>,
    ) -> koteli_core::repository::WorkspaceTurnTransaction {
        use koteli_core::tool::TurnTransaction;
        let transaction = koteli_core::repository::WorkspaceTurnTransaction::new(
            workspace.clone(),
            koteli_shared::id::TaskId::new(),
            koteli_shared::id::AgentId::new(),
        );
        transaction.begin().await.unwrap();
        transaction
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_does_not_move_the_version_a_later_rewrite_is_checked_against() {
        use koteli_core::tool::TurnTransaction;
        let (root, workspace, bash) = host_bash();
        let transaction = turn(&workspace).await;
        workspace.read_file(Path::new("seed.txt")).await.unwrap();
        std::fs::write(root.path().join("seed.txt"), "edited by hand\n").unwrap();

        let result = bash.call(json!({ "command": "true" })).await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        workspace
            .write_file(Path::new("seed.txt"), b"rewritten from the first read\n")
            .await
            .unwrap();

        let error = transaction.commit().await.unwrap_err();
        assert!(error.contains("seed.txt"), "{error}");
        assert_eq!(
            std::fs::read(root.path().join("seed.txt")).unwrap(),
            b"edited by hand\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_edits_the_version_it_was_given() {
        use koteli_core::tool::TurnTransaction;
        let (root, workspace, bash) = host_bash();
        let transaction = turn(&workspace).await;
        workspace.read_file(Path::new("seed.txt")).await.unwrap();
        std::fs::write(root.path().join("seed.txt"), "edited by hand\n").unwrap();

        let result = bash
            .call(json!({ "command": "echo appended >> seed.txt" }))
            .await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");

        transaction.commit().await.unwrap();
        assert_eq!(
            std::fs::read(root.path().join("seed.txt")).unwrap(),
            b"edited by hand\nappended\n",
            "the command built on the edit it was given, so nothing is lost"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_edit_made_while_the_command_runs_conflicts() {
        use koteli_core::tool::TurnTransaction;
        let (root, workspace, bash) = host_bash();
        let transaction = turn(&workspace).await;
        let project = root.path().join("seed.txt");

        let command = format!(
            "echo outside >> '{}'; echo inside >> seed.txt",
            project.display()
        );
        let result = bash.call(json!({ "command": command })).await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");

        let error = transaction.commit().await.unwrap_err();
        assert!(error.contains("seed.txt"), "{error}");
        assert_eq!(std::fs::read(&project).unwrap(), b"seed\noutside\n");
    }

    #[test]
    fn known_project_commands_run_without_confirmation() {
        for command in [
            "rg TODO src",
            "cargo test --workspace",
            "cargo fmt --all",
            "git diff",
            "pnpm lint",
            "echo generated > src/generated.txt",
        ] {
            assert!(!command_requires_confirmation(command), "{command}");
        }
    }

    #[test]
    fn escaping_unknown_and_high_risk_commands_require_confirmation() {
        for command in [
            "type C:\\Users\\person\\.env",
            "cat ../../secret",
            "rm -rf src",
            "curl https://example.com",
            "python script.py",
            "./project-script",
            "echo $(whoami)",
        ] {
            assert!(command_requires_confirmation(command), "{command}");
        }
    }
}
