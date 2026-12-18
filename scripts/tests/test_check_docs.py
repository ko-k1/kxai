"""Tests for scripts/check_docs.py.

Each test writes a small docs/ tree into a scratch repository, plants one
problem, and expects a clean failure that names it.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from support import ROOT

DASH = "—"
DONE = "\U0001f7e2 Done"
PARTIAL = "\U0001f7e1 Partial"
DESIGN = "⚪ Design"
START = "<!-- index:start -->"
END = "<!-- index:end -->"


def page(
    title: str,
    status: str = "Status: **Current** as of 2026-01-02.",
    body: str = "## Goal\n\nText.\n",
    frontmatter: str | None = None,
    heading: str | None = None,
    related: str = "## Related documents\n\n- None.\n",
) -> str:
    if frontmatter is None:
        frontmatter = f"title: {title}\ntags: [one, two]\nrelated: []\npriority: required\nreading_order: 1\n"
    parts = [f"---\n{frontmatter}---\n", f"# {heading or title}\n", status, body, related]
    return "\n".join(part for part in parts if part)


def gaps(*sections: tuple[str, str, str]) -> str:
    """A ledger of (heading, Pages line or '', row status) sections with one row each."""
    text = "# Implementation Gaps\n"
    for heading, pages, status in sections:
        text += f"\n## {heading}\n\n" + (f"{pages}\n\n" if pages else "")
        text += f"| Component | Status | Reality |\n|---|---|---|\n| A part | {status} | Words. |\n"
    return text


MANIFEST_BODY = (
    "## Where a document lives\n\n| Directory | Contents |\n|---|---|\n"
    "| `core/` | Runtime components |\n| `generated/` | Script output |\n"
)
TASKS_PAGES = "Pages: [Tasks](../docs/core/tasks.md)"
PLANNER_PAGES = "Pages: [Planner](../docs/core/planner.md)"


WORKSPACE_MANIFEST_BODY = MANIFEST_BODY + (
    "| `agents/` | Agents |\n| `architecture/` | Structure |\n| `operations/` | Operations |\n| `quality/` | Quality |\n"
)
# The smallest sources the surface extractors read, shaped as rustfmt and clap write them.
SOURCES = {
    "Cargo.toml": "[workspace]\n",
    "crates/protocol/Cargo.toml": "[package]\n",
    "crates/shared/Cargo.toml": "[package]\n",
    "apps/kotelid/Cargo.toml": "[package]\n",
    "crates/protocol/src/method.rs": (
        "impl RpcMethod {\n    pub const fn as_str(self) -> &'static str {\n        match self {\n"
        '            Self::ListTasks => "list_tasks",\n            Self::GraphNode => "graph.node",\n'
        "        }\n    }\n}\n"
    ),
    "apps/kotelid/src/http.rs": (
        'fn router() {\n    Router::new()\n        .route("/api/tasks", get(list))\n        .route("/healthz", get(health));\n}\n'
    ),
    "apps/cli/src/help_snapshot.txt": (
        "Usage: koteli-cli [COMMAND]\n\nCommands:\n  task  Watch tasks\n  help  Print this message\n\n"
        "Options:\n  -h, --help  Print help\n"
    ),
    "apps/tui/src/model/chat/input.rs": (
        'pub const SLASH_COMMANDS: &[SlashCommand] = &[\n    slash_command("/help", "Show slash commands"),\n'
        '    slash_command_with_args(\n        "/rename",\n        "<title>",\n        "Rename it",\n    ),\n];\n\n'
        'pub const SLASH_ALIASES: &[(&str, &str)] = &[\n    ("/q", "/exit"),\n];\n'
    ),
    "apps/cli/src/commands/chat/render.rs": (
        "pub(super) const COMMANDS: &[SlashCommand] = &[\n"
        '    SlashCommand::new("/undo", "", slash::UNDO),\n'
        '    SlashCommand::new(\n        "/thinking",\n        "",\n        "Show the thinking in full",\n    ),\n];\n'
    ),
    "apps/gui/src/model.rs": (
        "pub const SLASH_COMMANDS: &[SlashCommandSpec] = &[\n    SlashCommandSpec {\n"
        '        name: "/stop",\n        description: koteli_protocol::wording::slash::STOP,\n    },\n];\n'
    ),
    "crates/shared/src/event.rs": "pub enum Event {\n    /// A task was created.\n    TaskCreated(Task),\n    Tick,\n}\n",
    "crates/application/src/daemon/config.rs": (
        "pub struct DaemonFileConfig {\n    pub port: Option<u16>,\n    pub workers: Option<usize>,\n}\n"
    ),
    "apps/kotelid/src/config.rs": (
        "struct RawCli {\n    #[arg(long)]\n    port: u16,\n    #[arg(long)]\n    http_port: Option<u16>,\n}\n"
    ),
    "crates/shared/src/error.rs": (
        "pub enum SystemError {\n    Task(TaskError),\n}\n\npub enum TaskError {\n    Cancelled,\n}\n\n"
        "pub enum BudgetKind {\n    Tokens,\n}\n"
    ),
    "apps/kotelid/src/metrics.rs": (
        'const NAMES: [&str; 2] = ["koteli_uptime_seconds", "koteli_task_queue_seconds_bucket"];\n'
    ),
    "crates/shared/src/task.rs": "pub enum TaskState {\n    Pending,\n    Merged,\n}\n",
    "crates/shared/src/lifecycle.rs": "pub enum LifecycleState {\n    Created,\n    Archived,\n}\n",
}
METHODS = "## TCP\n\n### Supported Methods\n\n| Method | Returns |\n|---|---|\n| `list_tasks` | tasks |\n| `graph.node` | a node |\n\n"
INTERACTION = (
    METHODS
    + "## HTTP\n\n`/api/tasks` and `/healthz`.\n\n## CLI\n\n`koteli-cli task list`; in `koteli-cli chat`, `/undo` and `/thinking`.\n\n"
    + "## TUI (`koteli`)\n\n`/help`, `/rename`, and `/q`.\n\n## GUI\n\n`/stop`.\n"
)
CONFIGURATION = (
    "## Keys\n\nThe accepted top-level fields are exactly:\n\n```text\nport, workers\n```\n\n"
    "## Daemon CLI\n\n```text\n      --port <PORT>\n      --http-port <HTTP_PORT>\n```\n"
)
# Each owning page with the body that names everything SOURCES declares.
OWNERS = {
    "docs/agents/interaction-model.md": ("Interaction Model", INTERACTION),
    "docs/core/event-system.md": ("Event system", "## Events\n\n`TaskCreated` and `Tick`.\n"),
    "docs/architecture/configuration.md": ("Configuration", CONFIGURATION),
    "docs/quality/error-handling.md": ("Error Handling", "## Errors\n\n```text\nSystemError\n  Task: Cancelled\n```\n"),
    "docs/operations/observability.md": (
        "Observability",
        "## Metrics\n\n`koteli_uptime_seconds` and `koteli_task_queue_seconds`.\n",
    ),
    "docs/core/task-system.md": ("Task system", "## States\n\nPending, then Merged.\n"),
    "docs/core/execution-runtime.md": ("Execution Runtime", "## Lifecycle\n\n`created` to `archived`.\n"),
    "docs/architecture/project-structure.md": (
        "Project structure",
        "## Packages\n\n```text\ncrates/\n  protocol/\n  shared/\napps/\n  kotelid/\n```\n",
    ),
}


class ScratchRepository(unittest.TestCase):
    """A scratch repository holding the checker and a small docs/ tree that passes."""

    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name) / "repo"
        (self.root / "scripts").mkdir(parents=True)
        shutil.copy2(ROOT / "scripts" / "check_docs.py", self.root / "scripts")
        self.write("docs/document-manifest.md", page("Document Manifest", body=MANIFEST_BODY))
        self.write("docs/INDEX.md", page("Documentation Index", body=f"## Pages\n\n{START}\n{END}\n"))
        self.write("docs/core/tasks.md", page("Tasks", status=f"Status: **Current {DASH} task model** as of 2026-03-04."))
        self.write("docs/core/planner.md", page("Planner", status="Status: **Future** as of 2026-05-06."))
        self.write("docs/generated/graph.md", "# Graph\n\nScript output without a skeleton.\n")
        self.write("dev/gaps.md", gaps(("Tasks", TASKS_PAGES, DONE), ("Planner", PLANNER_PAGES, DESIGN)))
        code, output = self.run_check("--write-index")
        self.assertEqual(code, 0, output)

    def write(self, relative: str, text: str) -> None:
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    def read(self, relative: str) -> str:
        return (self.root / relative).read_text(encoding="utf-8")

    def run_check(self, *args: str, root: Path | None = None) -> tuple[int, str]:
        result = subprocess.run(
            [sys.executable, "-B", "scripts/check_docs.py", *args],
            cwd=root or self.root,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            env={**os.environ, "PYTHONIOENCODING": "utf-8"},
            check=False,
        )
        return result.returncode, result.stdout + result.stderr

    def assert_passes(self) -> None:
        code, output = self.run_check()
        self.assertEqual(code, 0, output)

    def assert_fails_with(self, expected: str) -> None:
        code, output = self.run_check()
        self.assertEqual(code, 1, output)
        self.assertIn(expected, output)
        self.assertNotIn("Traceback", output)


class CheckDocsTest(ScratchRepository):
    def set_status(self, status: str) -> None:
        self.write("docs/core/tasks.md", page("Tasks", status=status))

    # Baseline and the checker's own source.

    def test_repository_docs_pass(self) -> None:
        code, output = self.run_check(root=ROOT)
        self.assertEqual(code, 0, output)

    def test_scratch_docs_pass(self) -> None:
        self.assert_passes()

    def test_checker_source_is_ascii(self) -> None:
        text = (ROOT / "scripts" / "check_docs.py").read_text(encoding="utf-8")
        self.assertTrue(text.isascii(), "keep check_docs.py ASCII-only; write other characters as escapes")

    # The skeleton.

    def test_rejects_page_without_frontmatter(self) -> None:
        self.write("docs/core/tasks.md", "# Tasks\n\nStatus: **Current** as of 2026-01-02.\n\n## Related documents\n")
        self.assert_fails_with("docs/core/tasks.md: needs YAML frontmatter")

    def test_rejects_missing_frontmatter_key(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", frontmatter="title: Tasks\ntags: [a]\nrelated: []\nreading_order: 1\n"))
        self.assert_fails_with("docs/core/tasks.md: frontmatter is missing 'priority'")

    def test_rejects_empty_frontmatter(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", frontmatter=""))
        self.assert_fails_with("docs/core/tasks.md: frontmatter is missing 'title'")

    def test_rejects_unknown_priority(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", frontmatter="title: Tasks\ntags: [a]\nrelated: []\npriority: urgent\nreading_order: 1\n"))
        self.assert_fails_with("priority 'urgent' is not one of required, recommended, optional")

    def test_rejects_reading_order_that_is_not_a_number(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", frontmatter="title: Tasks\ntags: [a]\nrelated: []\npriority: optional\nreading_order: first\n"))
        self.assert_fails_with("reading_order 'first' is not a whole number")

    def test_rejects_related_path_that_is_not_a_file(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", frontmatter="title: Tasks\ntags: [a]\nrelated: [planner.md, gone.md]\npriority: optional\nreading_order: 1\n"))
        self.assert_fails_with("docs/core/tasks.md: related 'gone.md' is not a file")

    def test_rejects_related_path_that_leaves_the_repository(self) -> None:
        (self.root.parent / "outside.md").write_text("# Outside\n", encoding="utf-8")
        self.write("docs/core/tasks.md", page("Tasks", frontmatter="title: Tasks\ntags: [a]\nrelated: [../../../outside.md]\npriority: optional\nreading_order: 1\n"))
        self.assert_fails_with("related '../../../outside.md' is not a file in this repository")

    def test_accepts_related_written_as_a_list_of_lines(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", frontmatter='title: "Tasks"\ntags:\n  - a\nrelated:\n  - planner.md\n  - ../../dev/gaps.md\npriority: optional\nreading_order: 1\n'))
        self.run_check("--write-index")
        self.assert_passes()

    def test_rejects_title_that_differs_from_the_heading(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", heading="Task system"))
        self.assert_fails_with("the '# ' title 'Task system' differs from frontmatter title 'Tasks'")

    def test_rejects_page_without_related_documents(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", related=""))
        self.assert_fails_with("docs/core/tasks.md: needs a '## Related documents' section")

    def test_generated_directory_needs_no_skeleton(self) -> None:
        self.write("docs/generated/evidence.md", "No title, no frontmatter, no status.\n")
        self.run_check("--write-index")
        self.assert_passes()

    # The Status line.

    def test_rejects_page_without_status(self) -> None:
        self.set_status("")
        self.assert_fails_with("docs/core/tasks.md: needs a Status line")

    def test_rejects_status_that_exists_only_inside_a_code_fence(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", status="", body="## Template\n\n```markdown\nStatus: **Current** as of 2026-01-02.\n```\n"))
        self.assert_fails_with("docs/core/tasks.md: needs a Status line")

    def test_rejects_label_outside_the_four(self) -> None:
        self.set_status("Status: **Accepted decision; Current behavior** as of 2026-01-02.")
        self.assert_fails_with("Status must start with one of Current, Partial, Experimental, Future")

    def test_rejects_label_run_into_its_detail(self) -> None:
        self.set_status("Status: **Current task behavior** as of 2026-01-02.")
        self.assert_fails_with("found 'Current task behavior'")

    def test_rejects_status_without_a_date(self) -> None:
        self.set_status("Status: **Current**.")
        self.assert_fails_with("docs/core/tasks.md: the Status line must read")

    def test_rejects_status_whose_date_is_not_a_day(self) -> None:
        self.set_status("Status: **Current** as of 2026-13-40.")
        self.assert_fails_with("Status date '2026-13-40' is not a calendar date")

    def test_rejects_status_below_the_first_section(self) -> None:
        self.write("docs/core/tasks.md", page("Tasks", status="", body="## Goal\n\nText.\n\nStatus: **Current** as of 2026-01-02.\n"))
        self.assert_fails_with("the Status line belongs under the title")

    def test_accepts_status_wrapped_over_lines_with_sentences_after_the_date(self) -> None:
        self.set_status(f"Status: **Partial {DASH} the queue is built;\nthe planner is not** as of\n2026-01-02. More is in [gaps](../../dev/gaps.md).")
        self.run_check("--write-index")
        self.assert_passes()
        self.assertIn("| [Tasks](core/tasks.md) | Partial | 2026-01-02 |", self.read("docs/INDEX.md"))

    # The generated index.

    def test_index_lists_each_page_with_its_label_and_date(self) -> None:
        index = self.read("docs/INDEX.md")
        self.assertIn("| [Tasks](core/tasks.md) | Current | 2026-03-04 | required | 1 | one, two |", index)
        self.assertIn("| [Planner](core/planner.md) | Future | 2026-05-06 |", index)
        self.assertIn("### core/\n\nRuntime components\n", index)
        self.assertIn("- [`graph.md`](generated/graph.md)", index)
        self.assertNotIn("(INDEX.md)", index)

    def test_rejects_index_that_lags_a_relabelled_page(self) -> None:
        self.set_status("Status: **Partial** as of 2026-03-04.")
        self.assert_fails_with("docs/INDEX.md: the generated block is stale; run `python scripts/check_docs.py --write-index`")

    def test_write_index_brings_the_index_up_to_date_and_keeps_the_rest(self) -> None:
        self.set_status("Status: **Partial** as of 2026-03-04.")
        self.write("docs/INDEX.md", self.read("docs/INDEX.md").replace("## Related documents", "## Reading paths\n\nBy hand.\n\n## Related documents"))
        code, output = self.run_check("--write-index")
        self.assertEqual(code, 0, output)
        index = self.read("docs/INDEX.md")
        self.assertIn("| [Tasks](core/tasks.md) | Partial | 2026-03-04 |", index)
        self.assertIn("## Reading paths\n\nBy hand.\n", index)
        self.assert_passes()
        self.run_check("--write-index")
        self.assertEqual(index, self.read("docs/INDEX.md"), "writing a current index must change nothing")

    def test_rejects_hand_edit_inside_the_generated_block(self) -> None:
        self.write("docs/INDEX.md", self.read("docs/INDEX.md").replace("| Future |", "| Current |"))
        self.assert_fails_with("docs/INDEX.md: the generated block is stale")

    def test_rejects_page_missing_from_the_index(self) -> None:
        self.write("docs/core/events.md", page("Events"))
        self.assert_fails_with("docs/INDEX.md: the generated block is stale")

    def test_rejects_index_without_markers(self) -> None:
        self.write("docs/INDEX.md", page("Documentation Index"))
        self.assert_fails_with("docs/INDEX.md: needs the <!-- index:start --> and <!-- index:end --> markers")

    def test_write_index_still_reports_page_problems(self) -> None:
        self.set_status("Status: **Done** as of 2026-01-02.")
        code, output = self.run_check("--write-index")
        self.assertEqual(code, 1, output)
        self.assertIn("Status must start with one of", output)

    # Placement.

    def test_rejects_directory_the_manifest_does_not_place(self) -> None:
        self.write("docs/notes/idea.md", page("Idea"))
        self.assert_fails_with("docs/notes/: not in the 'Where a document lives' table of docs/document-manifest.md")

    def test_rejects_placement_row_for_a_directory_that_is_gone(self) -> None:
        self.write("docs/document-manifest.md", page("Document Manifest", body=MANIFEST_BODY + "| `mcp/` | Protocol |\n"))
        self.assert_fails_with("lists `mcp/`, which is not a directory with files under docs/")

    # dev/gaps.md against the pages' labels.

    def test_rejects_ledger_section_without_pages(self) -> None:
        self.write("dev/gaps.md", gaps(("Tasks", "", DONE)))
        self.assert_fails_with("dev/gaps.md: 'Tasks' needs a 'Pages:' line")

    def test_rejects_ledger_section_naming_a_file_that_is_not_a_page(self) -> None:
        self.write("dev/gaps.md", gaps(("Tasks", "Pages: [Tasks](../docs/core/task.md)", DONE)))
        self.assert_fails_with("dev/gaps.md: 'Tasks' names '../docs/core/task.md', which is not a page under docs/")

    def test_rejects_done_row_under_a_page_labelled_future(self) -> None:
        self.write("dev/gaps.md", gaps(("Tasks", TASKS_PAGES, DONE), ("Planner", PLANNER_PAGES, DONE)))
        self.assert_fails_with("dev/gaps.md: 'Planner' has a Done row, but docs/core/planner.md is labelled Future")

    def test_rejects_built_label_without_a_built_row(self) -> None:
        self.write("dev/gaps.md", gaps(("Tasks", TASKS_PAGES, DESIGN), ("Planner", PLANNER_PAGES, DESIGN)))
        self.assert_fails_with("dev/gaps.md: 'Tasks' has no Partial or Done row, but docs/core/tasks.md is labelled Current")

    def test_accepts_partial_row_under_a_page_labelled_future(self) -> None:
        # Scaffolding alone is Partial in the ledger while nothing the page designs works yet.
        self.write("dev/gaps.md", gaps(("Tasks", TASKS_PAGES, DONE), ("Planner", PLANNER_PAGES, PARTIAL)))
        self.assert_passes()

    def test_ledger_sections_without_a_status_table_need_no_pages(self) -> None:
        self.write("dev/gaps.md", self.read("dev/gaps.md") + "\n## Removed rows\n\n| Row | Why |\n|---|---|\n| Old | Gone. |\n")
        self.assert_passes()

    def test_page_named_by_two_sections_is_judged_on_all_its_rows(self) -> None:
        self.write("dev/gaps.md", gaps(("Tasks", TASKS_PAGES, DESIGN), ("Queue", TASKS_PAGES, PARTIAL), ("Planner", PLANNER_PAGES, DESIGN)))
        self.assert_passes()


    # The glossary defines terms; it does not report status.

    def test_rejects_status_tag_in_a_glossary_entry(self) -> None:
        self.write("docs/glossary.md", page("Glossary", body=f"## P\n\n**Planner** {DASH} *(Future)* Chooses work.\n"))
        code, output = self.run_check("--write-index")
        self.assertEqual(code, 1, output)
        self.assertIn("docs/glossary.md: the entry 'Planner' carries the status tag '(Future)'", output)

    def test_accepts_glossary_tags_that_say_what_a_term_is(self) -> None:
        body = (
            f"## B\n\n**Brain** {DASH} *(Legacy term)* The old trait.\n\n"
            f"**Layers** {DASH} *(Superseded by [the tasks page](core/tasks.md))* The old memory.\n\n"
            f"**Planner** {DASH} Chooses work; a Future design.\n"
        )
        self.write("docs/glossary.md", page("Glossary", body=body))
        code, output = self.run_check("--write-index")
        self.assertEqual(code, 0, output)


class CheckSurfacesTest(ScratchRepository):
    """The lists the code owns, held against the page that documents each."""

    def setUp(self) -> None:
        super().setUp()
        self.write("docs/document-manifest.md", page("Document Manifest", body=WORKSPACE_MANIFEST_BODY))
        for relative, text in SOURCES.items():
            self.write(relative, text)
        for relative, (title, body) in OWNERS.items():
            self.write(relative, page(title, body=body))
        code, output = self.run_check("--write-index")
        self.assertEqual(code, 0, output)

    def write_owner(self, relative: str, body: str) -> None:
        self.write(relative, page(OWNERS[relative][0], body=body))

    def append_source(self, relative: str, after: str, line: str) -> None:
        """Add `line` to a source right after the line `after`."""
        text = self.read(relative)
        self.assertEqual(text.count(after), 1, relative)
        self.write(relative, text.replace(after, after + line))

    def test_workspace_with_every_surface_named_passes(self) -> None:
        # Also: `help` is no command to document, and BudgetKind's values are data, not errors.
        self.assert_passes()

    def test_a_tree_that_is_no_workspace_has_no_surfaces(self) -> None:
        (self.root / "Cargo.toml").unlink()
        (self.root / "crates/shared/src/event.rs").unlink()
        self.assert_passes()

    def test_rejects_rpc_method_the_table_lacks(self) -> None:
        self.append_source("crates/protocol/src/method.rs", '"graph.node",\n', '            Self::Subscribe => "subscribe",\n')
        self.assert_fails_with(
            "docs/agents/interaction-model.md: does not name the RPC method `subscribe` "
            "that crates/protocol/src/method.rs declares"
        )

    def test_rpc_method_named_outside_the_table_is_still_missing(self) -> None:
        self.append_source("crates/protocol/src/method.rs", '"graph.node",\n', '            Self::Subscribe => "subscribe",\n')
        self.write_owner("docs/agents/interaction-model.md", INTERACTION + "\nClients `subscribe` first.\n")
        self.assert_fails_with("does not name the RPC method `subscribe`")

    def test_rpc_method_named_in_another_column_is_still_missing(self) -> None:
        self.append_source("crates/protocol/src/method.rs", '"graph.node",\n', '            Self::Subscribe => "subscribe",\n')
        body = INTERACTION.replace("| `list_tasks` | tasks |", "| `list_tasks` | tasks; `subscribe` for changes |")
        self.write_owner("docs/agents/interaction-model.md", body)
        self.assert_fails_with("does not name the RPC method `subscribe`")

    def test_rejects_table_method_the_code_lacks(self) -> None:
        body = INTERACTION.replace("| `graph.node` | a node |\n", "| `graph.node` / `submit_task` | a node |\n")
        self.write_owner("docs/agents/interaction-model.md", body)
        self.assert_fails_with(
            "docs/agents/interaction-model.md: lists the RPC method `submit_task`, "
            "which crates/protocol/src/method.rs does not declare"
        )

    def test_rejects_route_the_page_lacks(self) -> None:
        self.append_source("apps/kotelid/src/http.rs", "get(list))\n", '        .route("/api/graph/nodes/{id}", get(node))\n')
        self.assert_fails_with("docs/agents/interaction-model.md: does not name the HTTP route `/api/graph/nodes/{id}`")

    def test_rejects_cli_command_the_page_lacks(self) -> None:
        self.append_source("apps/cli/src/help_snapshot.txt", "  task  Watch tasks\n", "  audit  List decisions\n")
        self.assert_fails_with("docs/agents/interaction-model.md: does not name the CLI command `audit`")

    def test_rejects_tui_slash_command_the_tui_section_lacks(self) -> None:
        self.append_source(
            "apps/tui/src/model/chat/input.rs",
            '    slash_command("/help", "Show slash commands"),\n',
            '    slash_command("/stop", "Stop the running turn"),\n',
        )
        # Named only in the GUI section: still missing from the TUI's.
        self.assert_fails_with("docs/agents/interaction-model.md: does not name the TUI slash command `/stop`")

    def test_rejects_tui_alias_the_tui_section_lacks(self) -> None:
        self.append_source("apps/tui/src/model/chat/input.rs", '    ("/q", "/exit"),\n', '    ("/resume", "/conversations"),\n')
        self.assert_fails_with("does not name the TUI slash command `/resume`")

    def test_rejects_cli_chat_slash_command_the_cli_section_lacks(self) -> None:
        self.append_source(
            "apps/cli/src/commands/chat/render.rs",
            '    SlashCommand::new("/undo", "", slash::UNDO),\n',
            '    SlashCommand::new("/help", "", slash::HELP),\n',
        )
        # Named only in the TUI section: still missing from the CLI's.
        self.assert_fails_with(
            "docs/agents/interaction-model.md: does not name the koteli-cli chat slash command `/help`"
        )

    def test_reads_only_the_commands_koteli_cli_chat_declares(self) -> None:
        # A command a test builds below the table is not one the chat offers.
        self.append_source(
            "apps/cli/src/commands/chat/render.rs",
            "];\n",
            '\nfn sample() -> SlashCommand {\n    SlashCommand::new("/sample", "", "A test\'s command")\n}\n',
        )
        self.assert_passes()

    def test_rejects_gui_slash_command_the_gui_section_lacks(self) -> None:
        self.append_source(
            "apps/gui/src/model.rs",
            "pub const SLASH_COMMANDS: &[SlashCommandSpec] = &[\n",
            '    SlashCommandSpec {\n        name: "/help",\n        description: "Show slash commands",\n    },\n',
        )
        # Named only in the TUI section: still missing from the GUI's.
        self.assert_fails_with("docs/agents/interaction-model.md: does not name the GUI slash command `/help`")

    def test_rejects_event_the_page_lacks(self) -> None:
        self.append_source("crates/shared/src/event.rs", "    Tick,\n", "    SecurityDecision {\n        allowed: bool,\n    },\n")
        self.assert_fails_with("docs/core/event-system.md: does not name the event `SecurityDecision`")

    def test_rejects_config_key_the_list_lacks(self) -> None:
        self.append_source("crates/application/src/daemon/config.rs", "Option<usize>,\n", "    pub events: Option<Events>,\n")
        self.assert_fails_with("docs/architecture/configuration.md: does not name the daemon config key `events`")

    def test_rejects_listed_config_key_the_code_lacks(self) -> None:
        self.write_owner("docs/architecture/configuration.md", CONFIGURATION.replace("port, workers", "port, workers, queue"))
        self.assert_fails_with(
            "docs/architecture/configuration.md: lists the daemon config key `queue`, "
            "which crates/application/src/daemon/config.rs does not declare"
        )

    def test_rejects_daemon_option_the_page_lacks(self) -> None:
        self.write_owner("docs/architecture/configuration.md", CONFIGURATION.replace("      --http-port <HTTP_PORT>\n", ""))
        self.assert_fails_with("docs/architecture/configuration.md: does not name the daemon option `--http-port`")

    def test_daemon_option_is_not_named_by_a_longer_one(self) -> None:
        self.write_owner("docs/architecture/configuration.md", CONFIGURATION.replace("--port <PORT>", "--port-range <RANGE>"))
        self.assert_fails_with("does not name the daemon option `--port`")

    def test_rejects_error_variant_the_page_lacks(self) -> None:
        self.append_source("crates/shared/src/error.rs", "    Cancelled,\n", "    Interrupted,\n")
        self.assert_fails_with("docs/quality/error-handling.md: does not name the error variant `Interrupted`")

    def test_rejects_metric_the_page_lacks(self) -> None:
        self.write("apps/kotelid/src/metrics.rs", SOURCES["apps/kotelid/src/metrics.rs"] + 'const MORE: &str = "koteli_events_total";\n')
        self.assert_fails_with("docs/operations/observability.md: does not name the metric `koteli_events_total`")

    def test_metric_is_not_named_by_a_longer_name(self) -> None:
        self.write_owner("docs/operations/observability.md", "## Metrics\n\n`koteli_uptime_seconds_total` and `koteli_task_queue_seconds`.\n")
        self.assert_fails_with("does not name the metric `koteli_uptime_seconds`")

    def test_histogram_samples_are_one_metric(self) -> None:
        more = 'const MORE: [&str; 2] = ["koteli_task_queue_seconds_sum", "koteli_task_queue_seconds_count"];\n'
        self.write("apps/kotelid/src/metrics.rs", SOURCES["apps/kotelid/src/metrics.rs"] + more)
        self.assert_passes()

    def test_rejects_task_state_the_page_lacks(self) -> None:
        self.append_source("crates/shared/src/task.rs", "    Pending,\n", "    Queued,\n")
        self.assert_fails_with("docs/core/task-system.md: does not name the task state `Queued`")

    def test_rejects_lifecycle_state_the_page_lacks(self) -> None:
        self.append_source("crates/shared/src/lifecycle.rs", "    Created,\n", "    Waiting,\n")
        self.assert_fails_with("docs/core/execution-runtime.md: does not name the lifecycle state `waiting`")

    def test_rejects_package_the_page_lacks(self) -> None:
        self.write("crates/graph/Cargo.toml", "[package]\n")
        self.assert_fails_with("docs/architecture/project-structure.md: does not name the package `graph`")

    def test_rejects_source_that_yields_nothing(self) -> None:
        # A renamed enum must not turn the rule into one that passes every page.
        self.write("crates/shared/src/event.rs", "pub enum RuntimeEvent {\n    Tick,\n}\n")
        self.assert_fails_with(
            "scripts/check_docs.py: found no event in crates/shared/src/event.rs; it moved or changed shape"
        )

    def test_rejects_source_that_is_gone(self) -> None:
        (self.root / "apps/kotelid/src/metrics.rs").unlink()
        self.assert_fails_with("scripts/check_docs.py: found no metric in apps/kotelid/src/metrics.rs")

    def test_rejects_owning_page_that_is_gone(self) -> None:
        (self.root / "docs/core/event-system.md").unlink()
        self.assert_fails_with("docs/core/event-system.md: does not name the event `TaskCreated`")


if __name__ == "__main__":
    unittest.main()
