#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Unit tests for rn_sweep.py, without the oracle."""

import contextlib
import io
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import rn_sweep

# Stands in for llvm-rust-sweep: a file named `die` ends the process, and one
# named `bad` is rejected.
FAKE_TOOL = """#!{python}
import os, sys
for path in sys.stdin.read().split("\\n"):
    name = os.path.basename(path)
    if name == "die":
        os._exit(9)
    status, text = (1, path + ": no") if name == "bad" else (0, "; ModuleID = 'x'\\n" + name)
    data = text.encode()
    sys.stdout.buffer.write(b"%d %d\\n%s\\n" % (status, len(data), data))
    sys.stdout.flush()
"""


class SweepTest(unittest.TestCase):
    def test_module_text_drops_only_the_input_names(self):
        text = "; ModuleID = 'a'\nsource_filename = \"a\"\n\n; note\n@g = global i32 0\n"
        self.assertEqual(rn_sweep.module_text(text), "; note\n@g = global i32 0")

    def test_records_may_hold_anything_and_end_early(self):
        data = b"0 5\na\n\x00b\n\n1 0\n\n0 9\ncut"
        self.assertEqual(rn_sweep.read_records(data), [(0, "a\n\x00b\n"), (1, "")])

    def test_a_dead_process_costs_one_file(self):
        with tempfile.TemporaryDirectory() as scratch:
            tool = Path(scratch) / "tool"
            tool.write_text(FAKE_TOOL.format(python=sys.executable))
            tool.chmod(tool.stat().st_mode | stat.S_IXUSR)
            results = rn_sweep.sweep_chunk(tool, ["a", "die", "bad", "b", "die"])
        self.assertEqual(results["a"], (0, "a"))
        self.assertEqual(results["bad"], (1, "FILE: no"))
        self.assertEqual(results["b"], (0, "b"))
        self.assertEqual(results["die"], (-1, "the process died"))

    def test_states(self):
        same = rn_sweep.digest("t")
        for cxx, rust, state in [
            ([0, same], (0, "t"), "same"),
            ([0, same], (0, "u"), "text"),
            ([1, same], (1, "t"), "same"),
            ([1, same], (1, "u"), "message"),
            ([1, same], (0, "t"), "accepts"),
            ([0, same], (1, "t"), "rejects"),
            ([0, same], (101, "t"), "crash"),
            ([1, same], (-1, "t"), "crash"),
            ([rn_sweep.NO_ANSWER, same], (0, "t"), None),
        ]:
            self.assertEqual(rn_sweep.state_of(cxx, rust), state)

    def check(self, listed: dict, now: dict, synced: bool) -> tuple[int, str]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            status = rn_sweep.compare(listed, now, {path: (1, "why") for path in now}, synced)
        return status, output.getvalue()

    def test_the_ratchet_fails_on_a_worse_file(self):
        listed = {"a": "text", "b": "rejects", "gone": "crash"}
        self.assertEqual(self.check(listed, {"a": "text", "b": "rejects", "c": "same"}, False)[0], 0)
        for path, state in [("a", "accepts"), ("b", "crash"), ("c", "text")]:
            now = {"a": "text", "b": "rejects", "c": "same", path: state}
            status, output = self.check(listed, now, False)
            self.assertEqual(status, 1, path)
            self.assertIn(f"WORSE {path}", output)

    def test_the_ratchet_fails_on_a_better_file_that_is_not_recorded(self):
        for state in ("same", "text"):
            status, output = self.check({"a": "rejects"}, {"a": state}, False)
            self.assertEqual(status, 1, state)
            self.assertIn(f"BETTER a: rejects -> {state}", output)
            self.assertIn("--update", output)
        # These two take turns, as acceptance does not change.
        self.assertEqual(self.check({"a": "text"}, {"a": "message"}, False)[0], 0)

    def test_after_a_sync_only_a_crash_fails(self):
        listed = {"a": "text", "b": "rejects"}
        status, output = self.check(listed, {"a": "rejects", "b": "same", "new": "text"}, True)
        self.assertEqual(status, 0)
        self.assertIn("CHANGED new: same -> text", output)
        self.assertIn("CHANGED a: text -> rejects", output)
        status, output = self.check(listed, {"a": "text", "new": "crash"}, True)
        self.assertEqual(status, 1)
        self.assertIn("crashes on 1 files", output)

    def run_check(self, base: str, *options: str) -> tuple[int, str]:
        """--check on one file that is `same`, with a ledger of upstream `old`
        that says so, in a tree of upstream `base`."""
        same = [0, rn_sweep.digest("t")]
        listed = mock.Mock(stdout=b"a.ll\0")
        output = io.StringIO()
        with tempfile.TemporaryDirectory() as scratch:
            tool = Path(scratch) / "llvm-rust-sweep"
            tool.touch()
            ledger = Path(scratch) / "ledger.txt"
            rn_sweep.write_ledger(ledger, "old", {"a.ll": "same"}, 0)
            argv = ["rn_sweep.py", "--check", "--rust-bin", scratch, "--ledger", str(ledger), *options]
            with (
                mock.patch.object(sys, "argv", argv),
                mock.patch.object(rn_sweep.subprocess, "run", return_value=listed),
                mock.patch.object(rn_sweep, "reference", return_value={"a.ll": same}),
                mock.patch.object(rn_sweep, "sweep_chunk", return_value={"a.ll": (0, "t")}),
                mock.patch.object(rn_sweep, "upstream_base", return_value=base),
                contextlib.redirect_stdout(output),
            ):
                status = rn_sweep.main()
        return status, output.getvalue()

    def test_a_ledger_of_another_upstream_commit_fails(self):
        self.assertEqual(self.run_check("old")[0], 0)
        for base in ("new", ""):
            status, output = self.run_check(base)
            self.assertEqual(status, 1, base)
            self.assertIn("out of date", output)
        self.assertEqual(self.run_check("new", "--synced")[0], 0)

    def test_the_ledger_reads_back(self):
        states = {"b b.ll": "text", "a.ll": "crash", "c.ll": "same"}
        with tempfile.TemporaryDirectory() as scratch:
            ledger = Path(scratch) / "ledger.txt"
            rn_sweep.write_ledger(ledger, "0123456789ab", states, 1)
            base, read = rn_sweep.read_ledger(ledger)
        self.assertEqual(base, "0123456789ab")
        self.assertEqual(read, {"a.ll": "crash", "b b.ll": "text"})

    def test_a_partial_update_is_refused(self):
        with mock.patch.object(sys, "argv", ["rn_sweep.py", "--update", "Verifier"]):
            with self.assertRaises(SystemExit) as caught:
                rn_sweep.main()
        self.assertIn("rn_sweep:", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
