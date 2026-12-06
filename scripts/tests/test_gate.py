"""Tests for the full gate's environment, .agents/skills/verify-change/scripts/gate.py."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GATE = ROOT / ".agents" / "skills" / "verify-change" / "scripts" / "gate.py"

WORKFLOW = """name: Rust

on:
  push:
    branches: [ "dev" ]

env:
  CARGO_TERM_COLOR: always
  # a comment line
  RUST_BACKTRACE: "1"  # trailing comment

jobs:
  build:
    env:
      JOB_ONLY: yes
    steps:
    - run: cargo test
"""


def load_gate():
    spec = importlib.util.spec_from_file_location("koteli_gate_under_test", GATE)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class CiEnvTest(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.dir = Path(scratch.name)
        self.gate = load_gate()

    def test_reads_the_variables_every_job_gets(self) -> None:
        workflow = self.dir / "rust.yml"
        workflow.write_text(WORKFLOW, encoding="utf-8")
        self.assertEqual(
            self.gate.ci_env(workflow),
            {"CARGO_TERM_COLOR": "always", "RUST_BACKTRACE": "1"},
        )

    def test_a_missing_workflow_sets_nothing(self) -> None:
        self.assertEqual(self.gate.ci_env(self.dir / "absent.yml"), {})


if __name__ == "__main__":
    unittest.main()
