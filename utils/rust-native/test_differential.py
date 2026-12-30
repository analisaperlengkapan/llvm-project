#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Tests that the differential (llvm-rs/tests/differential.sh) cannot pass
without its whole corpus: with stand-ins for the tools of both sides, and by a
comparison of the corpus with that of the base revision.

What a fixture says may change, and no test can tell whether it still tests as
much. That is for the review of a pull request."""

import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
CORPUS = "llvm-rs/tests/corpus"

# Fixtures that went, or have another name, and why.
REMOVED: dict[str, str] = {}

# A tool that copies its input, and fails on one that says "broken".
TOOL = """#!/bin/sh
[ "$1" = --version ] && { echo "LLVM version 24.0.0"; exit 0; }
grep -q broken "$1" && exit 1
[ -z "$3" ] || cp "$1" "$3"
"""


def git(*args: str) -> str | None:
    run = subprocess.run(["git", *args], cwd=REPO_ROOT, capture_output=True, text=True)
    return run.stdout.strip() if run.returncode == 0 else None


def lost(files: list[str], root: Path) -> set[str]:
    """The fixtures among the files that the differential would run no more."""
    fixtures = {file for file in files if re.fullmatch(rf"{CORPUS}/([^/]+\.(ll|bc)|v2/[^/]+\.ll)", file)}
    explained = {fixture for fixture, reason in REMOVED.items() if reason.strip()}
    return {fixture for fixture in fixtures if not (root / fixture).is_file()} - explained


class Differential(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        for name in ("a.ll", "b.bc", "v2/c.ll"):
            self.write(f"{CORPUS}/{name}", "text\n")
        for tool in ("oracle/llvm-as", "oracle/llvm-dis", "oracle/llvm-bcanalyzer",
                     "target/debug/llvm-as-rust", "target/debug/llvm-dis-rust"):
            self.write(tool, TOOL)
        self.write("utils/rust-native/rn_messages.py", "")
        shutil.copy(REPO_ROOT / "llvm-rs/tests/differential.sh", self.root / "llvm-rs/tests")

    def write(self, path: str, text: str):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        path.chmod(0o755)

    def run_it(self) -> tuple[bool, str]:
        run = subprocess.run(
            ["bash", self.root / "llvm-rs/tests/differential.sh"], capture_output=True, text=True,
            env={"PATH": os.environ["PATH"], "CARGO": "true", "LLVM_BIN": str(self.root / "oracle"),
                 "CARGO_TARGET_DIR": str(self.root / "target")})
        return run.returncode == 0, re.search(r"PASS=\d+ FAIL=\d+", run.stdout)[0]

    def test_it_passes_when_every_case_does(self):
        self.assertEqual(self.run_it(), (True, "PASS=4 FAIL=0"))

    def test_a_fixture_that_the_oracle_cannot_read_fails(self):
        for name in ("a.ll", "b.bc", "v2/c.ll"):
            with self.subTest(name):
                self.setUp()
                self.write(f"{CORPUS}/{name}", "broken\n")
                self.assertEqual(self.run_it(), (False, "PASS=3 FAIL=1"))

    def test_a_kind_of_fixture_that_is_gone_fails(self):
        for name in ("a.ll", "b.bc", "v2/c.ll"):
            with self.subTest(name):
                self.setUp()
                (self.root / CORPUS / name).unlink()
                self.assertEqual(self.run_it(), (False, "PASS=3 FAIL=1"))

    def test_an_empty_fixture_fails(self):
        for name in ("a.ll", "b.bc", "v2/c.ll"):
            with self.subTest(name):
                self.setUp()
                self.write(f"{CORPUS}/{name}", "")
                self.assertEqual(self.run_it(), (False, "PASS=3 FAIL=1"))

    def test_other_output_of_rust_fails(self):
        self.write("target/debug/llvm-dis-rust", TOOL + 'echo more >> "$3"\n')
        # Three cases; one of bitcode is compared as read and as written.
        self.assertEqual(self.run_it(), (False, "PASS=1 FAIL=4"))

    def test_a_fixture_is_lost_when_it_is_not_run_under_its_name(self):
        files = [f"{CORPUS}/{name}" for name in ("a.ll", "b.bc", "v2/c.ll", "README.md", "v2/deep/d.ll")]
        self.assertEqual(lost(files, self.root), set())
        for name, new in (("a.ll", "a.ll.off"), ("b.bc", "v2/b.bc"), ("v2/c.ll", "c.ll")):
            (self.root / CORPUS / name).rename(self.root / CORPUS / new)
        self.assertEqual(lost(files, self.root), set(files[:3]))

    def test_a_lost_fixture_needs_a_reason(self):
        gone = f"{CORPUS}/gone.ll"
        for reason, result in (("", {gone}), (" ", {gone}), ("same as a.ll", set())):
            with self.subTest(reason), mock.patch.dict(REMOVED, {gone: reason}):
                self.assertEqual(lost([gone], self.root), result)

    def test_no_fixture_of_the_base_is_lost(self):
        base = git("merge-base", "HEAD", "origin/rust-native")
        if base in (None, git("rev-parse", "HEAD")):
            base = "HEAD^1"  # On rust-native: what it was before.
        files = git("ls-tree", "-r", "--name-only", base, "--", CORPUS)
        self.assertTrue(files, f"no corpus in {base} to compare with")
        self.assertEqual(lost(files.splitlines(), REPO_ROOT), set(), f"in {base}, but not here")


if __name__ == "__main__":
    unittest.main()
