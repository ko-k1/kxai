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


class CheckDocsTest(unittest.TestCase):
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


if __name__ == "__main__":
    unittest.main()
