"""The release check, on stand-in programs."""

import contextlib
import io
import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

GOOD = {
    "koteli-cli": "echo koteli-cli 1.2.3",
    "kotelid": "echo kotelid 1.2.3",
    "koteli": "test -t 0 && printf '\\033[?1049h' && sleep 30",
}


@unittest.skipIf(os.name == "nt", "the release check needs a Unix terminal")
class ReleaseBinaries(unittest.TestCase):
    def problems(self, **changed):
        from check_release_binaries import check

        programs = {**GOOD, **{name.replace("_", "-"): body for name, body in changed.items()}}
        with tempfile.TemporaryDirectory() as directory:
            for name, body in programs.items():
                if body is None:
                    continue
                path = Path(directory) / name
                path.write_text(f"#!/bin/sh\n{body}\n", encoding="utf-8")
                path.chmod(0o755)
            with contextlib.redirect_stdout(io.StringIO()):
                return [line.split(":")[0] for line in check(Path(directory), "1.2.3")]

    def test_programs_that_start_pass(self):
        self.assertEqual(self.problems(), [])

    def test_each_program_that_does_not_start_is_named(self):
        self.assertEqual(self.problems(koteli_cli="echo koteli-cli 1.2.2"), ["koteli-cli"])
        self.assertEqual(self.problems(kotelid="echo kotelid 1.2.3; exit 1"), ["kotelid"])
        self.assertEqual(self.problems(koteli="echo no screen; exit 1"), ["koteli"])
        self.assertEqual(self.problems(koteli=None, kotelid=None), ["kotelid", "koteli"])


if __name__ == "__main__":
    unittest.main()
