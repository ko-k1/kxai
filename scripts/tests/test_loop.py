"""Tests for the self-improvement loop's bookkeeping, .agents/skills/improve-agents/scripts/loop.py."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from support import TODAY, ScratchRepo, entry

AGENT_SKILL = (
    "---\nname: fix-flaky-port\ndescription: Fixes tests that collide on a fixed port. Use when a test fails "
    "with address already in use.\nmetadata:\n  origin: agent\n---\n\n# Fix a flaky port\n\n"
    "Done when the test binds a port the OS assigned.\n\n1. Bind port 0.\n"
)
ROUTING_ROW = "| a port conflict in tests | skill [fix-flaky-port](.agents/skills/fix-flaky-port/SKILL.md) |\n"


def history() -> list[str]:
    """Forty days of synthetic journal history that exercises every suggestion."""
    lines = [entry(40, "curate", "set up", changed="fix-flaky-port, debug-issue, L3")]
    lines += [entry(39 - i, "task", f"routine task {i}", used="verify-change") for i in range(25)]
    lines += [
        entry(10, "task", "used L1", used="L1", helped="L1"),
        entry(9, "task", "used L1 again", used="L1", helped="L1"),
        entry(8, "curate", "weekly pass"),
        entry(5, "task", "L2 misled", used="L2", misled="L2"),
        entry(3, "task", "routine task", used="verify-change"),
    ]
    return lines


def line_for(output: str, name: str) -> str:
    return next((line for line in output.splitlines() if line.strip().startswith(name + " ")), "")


class LoopTest(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.repo = ScratchRepo(Path(scratch.name))

    def seed(self) -> None:
        """Three lessons, an agent-made skill, and the synthetic history."""
        self.repo.add_lessons(
            "- L1: Quote YAML values that contain a colon followed by a space.",
            "- L2: Run the boundary script right after adding a crate dependency.",
            "- L3: Restart kotelid after rebuilding it, or clients keep the old binary.",
        )
        self.repo.edit("AGENTS.md", "| editing `.agents/` or this file |", ROUTING_ROW + "| editing `.agents/` or this file |")
        self.repo.write(".agents/skills/fix-flaky-port/SKILL.md", AGENT_SKILL)
        self.repo.set_journal(*history())

    def assert_ok(self, result: tuple[int, str]) -> str:
        code, output = result
        self.assertEqual(code, 0, output)
        return output

    def assert_refused(self, result: tuple[int, str], expected: str) -> None:
        code, output = result
        self.assertEqual(code, 2, output)
        self.assertIn(expected, output)

    # Evidence and suggestions.

    def test_curation_is_due_seven_days_after_the_last_pass(self) -> None:
        self.seed()
        output = self.assert_ok(self.repo.loop("status"))
        self.assertIn("8 days and 2 tasks since the last curation; curation due", output)

    def test_suggests_promoting_a_lesson_that_helped_twice(self) -> None:
        self.seed()
        self.assertIn("propose promotion into its rule: helped 2x", line_for(self.assert_ok(self.repo.loop("status")), "L1"))

    def test_suggests_revising_an_instruction_that_misled(self) -> None:
        self.seed()
        self.assertIn("propose a revision or removal: misled 1x", line_for(self.assert_ok(self.repo.loop("status")), "L2"))

    def test_suggests_retiring_an_idle_lesson(self) -> None:
        self.seed()
        self.assertIn("propose retirement: unused for 40 days and 29 tasks", line_for(self.assert_ok(self.repo.loop("status")), "L3"))

    def test_suggests_retiring_an_idle_agent_made_skill(self) -> None:
        self.seed()
        line = line_for(self.assert_ok(self.repo.loop("status")), "fix-flaky-port")
        self.assertIn("agent", line)
        self.assertIn("propose retirement", line)

    def test_never_suggests_retiring_a_pinned_skill(self) -> None:
        self.seed()
        line = line_for(self.assert_ok(self.repo.loop("status")), "debug-issue")
        self.assertIn("pinned", line)
        self.assertNotIn("->", line)

    def test_a_logged_change_restarts_an_items_counts(self) -> None:
        self.seed()
        self.assert_ok(self.repo.loop("log", "revise L2", "--used", "L2", "--changed", "L2"))
        self.assertNotIn("->", line_for(self.assert_ok(self.repo.loop("status")), "L2"))

    def test_a_curate_entry_restarts_the_curation_clock(self) -> None:
        self.seed()
        self.assert_ok(self.repo.loop("log", "pass", "--kind", "curate"))
        output = self.assert_ok(self.repo.loop("status"))
        self.assertIn("0 days and 0 tasks since the last curation", output)
        self.assertNotIn("curation due", output)

    def test_the_scratch_loop_starts_without_the_checkouts_skill_drafts(self) -> None:
        output = self.assert_ok(self.repo.loop("status"))
        self.assertFalse(self.repo.path(".agents/pending/skills").exists())
        self.assertIn("proposals waiting for approval: 0", output)

    def test_nudge_reminds_announces_and_flags(self) -> None:
        self.seed()
        self.repo.add_proposals("- P1: rules/rust.md: add a lesson.")
        output = self.assert_ok(self.repo.loop("nudge"))
        self.assertIn("journal this task", output)
        self.assertIn("curation due", output)
        self.assertIn("L2 misled 1x", output)
        self.assertIn("proposals waiting for the user's approval: 1", output)

    # Journal entries.

    def test_log_appends_one_well_formed_entry(self) -> None:
        self.assert_ok(self.repo.loop("log", "fix | thing", "--used", "verify-change", "--helped", "verify-change"))
        last = self.repo.journal_entries()[-1]
        self.assertTrue(last.startswith(f"- {TODAY.isoformat()} | task | fix / thing | used: verify-change"), last)
        self.assert_ok(self.repo.check())

    def test_each_entry_is_a_file_of_its_own(self) -> None:
        # Two branches that each log a task then add two files, which merge
        # anywhere; a line each at the end of one file conflicts on GitHub.
        history = self.repo.read(".agents/journal.md")
        self.assert_ok(self.repo.loop("log", "first task"))
        first = self.repo.entry_files()
        self.assert_ok(self.repo.loop("log", "second task"))
        both = self.repo.entry_files()
        self.assertEqual(self.repo.read(".agents/journal.md"), history)
        self.assertEqual((len(first), len(both)), (1, 2))
        self.assertEqual(both[0], first[0], "a later entry's file sorts after an earlier one's")
        self.assertIn("| second task |", both[1].read_text(encoding="utf-8"))
        self.assert_ok(self.repo.check())

    def test_entries_in_files_count_after_the_history(self) -> None:
        self.repo.set_journal(entry(9, "curate", "old pass"), entry(8, "task", "old task", used="debug-issue", misled="debug-issue"))
        self.repo.write(".agents/journal/20260102T000000000000Z.md", entry(1, "task", "newer task", used="debug-issue"))
        self.repo.write(".agents/journal/20260101T000000000000Z.md", entry(2, "curate", "newer pass", changed="debug-issue"))
        output = self.assert_ok(self.repo.loop("status"))
        self.assertIn("1 tasks since the last curation", output)
        line = line_for(output, "debug-issue")
        self.assertIn("uses 1", line)
        self.assertIn("misled 0", line)

    def test_an_id_used_only_in_an_entry_file_is_never_used_again(self) -> None:
        self.repo.write(".agents/journal/20260101T000000000000Z.md", entry(1, "review", "reject L7", changed="L7"))
        self.assertIn("- L8: ", self.assert_ok(self.repo.loop("propose", "lesson", "Quote YAML values that contain a colon.")))

    def test_log_refuses_unknown_names(self) -> None:
        self.assert_refused(self.repo.loop("log", "x", "--used", "L9"), "unknown names L9")

    def test_log_refuses_an_empty_outcome(self) -> None:
        self.assert_refused(self.repo.loop("log", "   "), "must not be empty")

    def test_log_refuses_a_newline_in_changed(self) -> None:
        before = self.repo.journal_entries()
        forged = "x\n- 2026-01-01 | task | forged | used: - | helped: - | misled: - | changed: -"
        self.assert_refused(self.repo.loop("log", "real task", "--changed", forged), "names or paths")
        self.assertEqual(before, self.repo.journal_entries())

    def test_log_refuses_control_and_invisible_characters(self) -> None:
        for character in (chr(0x1B), chr(0x202E)):
            with self.subTest(character=hex(ord(character))):
                self.assert_refused(self.repo.loop("log", f"task {character}x"), "control or invisible")

    def test_log_refuses_without_a_journal(self) -> None:
        self.repo.path(".agents/journal.md").unlink()
        self.assert_refused(self.repo.loop("log", "x"), "journal.md is missing")

    # Proposals and approval.

    def test_propose_lesson_takes_the_next_never_used_id(self) -> None:
        self.repo.set_journal(entry(1, "review", "reject L7", changed="L7"))
        output = self.assert_ok(self.repo.loop("propose", "lesson", "Quote YAML values that contain a colon."))
        self.assertIn("- L8: Quote YAML values that contain a colon.", output)
        self.assertIn("- L8: Quote YAML", self.repo.read(".agents/pending.md"))
        self.assertNotIn("L8", self.repo.read("AGENTS.md"))

    def test_propose_collapses_multi_line_text_into_one_line(self) -> None:
        self.assert_ok(self.repo.loop("propose", "lesson", "first\nsecond"))
        self.assertIn("- L1: first second\n", self.repo.read(".agents/pending.md"))

    def test_propose_refuses_control_characters(self) -> None:
        self.assert_refused(self.repo.loop("propose", "lesson", f"first{chr(0x1B)}second"), "control or invisible")
        self.assertNotIn("first", self.repo.read(".agents/pending.md"))

    def test_approving_a_lesson_moves_it_into_learned_and_journals_the_review(self) -> None:
        self.assert_ok(self.repo.loop("propose", "lesson", "Quote YAML values that contain a colon."))
        self.assert_ok(self.repo.loop("approve", "L1"))
        self.assertIn("- L1: Quote YAML values that contain a colon.\n<!-- learned:end -->", self.repo.read("AGENTS.md"))
        self.assertNotIn("L1:", self.repo.read(".agents/pending.md"))
        self.assertIn("| review | approve lesson L1 |", self.repo.journal_entries()[-1])
        self.assert_ok(self.repo.check())

    def test_approve_refuses_when_learned_is_full(self) -> None:
        self.repo.add_lessons(*(f"- L{i}: Topic {i} has its own distinct lesson {i * 7919}." for i in range(1, 6)))
        self.repo.add_proposals("- L6: One lesson too many.")
        self.assert_refused(self.repo.loop("approve", "L6"), "Learned already holds 5 lessons; curate before approving")
        self.assertIn("- L6: One lesson too many.", self.repo.read(".agents/pending.md"))

    def test_approve_refuses_when_learned_would_exceed_its_character_budget(self) -> None:
        self.repo.add_lessons("- L1: " + "x" * 880)
        self.repo.add_proposals("- L2: " + "y" * 50)
        self.assert_refused(
            self.repo.loop("approve", "L2"),
            "Learned would use 942 characters with L2 (max 900)",
        )
        self.assertIn("- L2: ", self.repo.read(".agents/pending.md"))

    def test_approving_a_change_clears_it(self) -> None:
        self.repo.add_proposals("- P1: rules/rust.md: add a lesson.")
        self.assert_ok(self.repo.loop("approve", "P1"))
        self.assertNotIn("P1:", self.repo.read(".agents/pending.md"))
        self.assertIn("| review | approve change P1, applied by hand |", self.repo.journal_entries()[-1])

    def test_approving_a_change_restarts_the_counts_of_what_it_names(self) -> None:
        self.repo.set_journal(entry(2, "task", "followed a wrong step", used="debug-issue", misled="debug-issue"))
        self.repo.add_proposals("- P1: .agents/skills/debug-issue/SKILL.md: fix step 2; rules/rust.md: add a line.")
        self.assertIn("misled 1", line_for(self.assert_ok(self.repo.loop("status")), "debug-issue"))
        self.assert_ok(self.repo.loop("approve", "P1"))
        self.assertTrue(self.repo.journal_entries()[-1].endswith("| changed: P1, debug-issue, rules/rust"))
        self.assertIn("misled 0", line_for(self.assert_ok(self.repo.loop("status")), "debug-issue"))

    def test_approving_a_change_ignores_names_inside_longer_words(self) -> None:
        self.repo.add_proposals("- P1: a note about debug-issues and rules/rusty in general.")
        self.assert_ok(self.repo.loop("approve", "P1"))
        self.assertTrue(self.repo.journal_entries()[-1].endswith("| changed: P1"))

    def test_rejecting_drops_a_proposal(self) -> None:
        self.repo.add_proposals("- L1: A lesson nobody wants.")
        self.assert_ok(self.repo.loop("reject", "L1"))
        self.assertNotIn("L1:", self.repo.read(".agents/pending.md"))
        self.assertIn("| review | reject L1 |", self.repo.journal_entries()[-1])

    def test_approving_a_skill_draft_moves_it_into_skills(self) -> None:
        self.repo.write(".agents/pending/skills/fix-flaky-port/SKILL.md", AGENT_SKILL)
        output = self.assert_ok(self.repo.loop("approve", "fix-flaky-port"))
        self.assertIn("add a row for fix-flaky-port", output)
        self.assertTrue(self.repo.path(".agents/skills/fix-flaky-port/SKILL.md").is_file())
        self.assertFalse(self.repo.path(".agents/pending/skills/fix-flaky-port").exists())

    def test_rejecting_a_skill_draft_deletes_it(self) -> None:
        self.repo.write(".agents/pending/skills/fix-flaky-port/SKILL.md", AGENT_SKILL)
        self.assert_ok(self.repo.loop("reject", "fix-flaky-port"))
        self.assertFalse(self.repo.path(".agents/pending/skills/fix-flaky-port").exists())

    def test_approve_and_reject_refuse_path_like_names(self) -> None:
        for command in ("approve", "reject"):
            for name in ("../skills/verify-change", "..", "verify-change/../plan-change"):
                with self.subTest(command=command, name=name):
                    self.assert_refused(self.repo.loop(command, name), "not a lesson ID")
        self.assertTrue(self.repo.path(".agents/skills/verify-change/SKILL.md").is_file())

    def test_approve_refuses_an_id_that_is_not_pending(self) -> None:
        self.assert_refused(self.repo.loop("approve", "L5"), "L5 is not pending")


if __name__ == "__main__":
    unittest.main()
