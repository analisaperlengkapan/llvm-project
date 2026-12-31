#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Unit tests for rn_changed.py: only prose may skip a gate."""

import subprocess
import tempfile
import unittest
from pathlib import Path

import rn_changed


class Prose(unittest.TestCase):
    def test_documents_are_prose(self):
        for path in ("AGENTS.md", "README.md", "docs/rust-native/ROADMAP.md", "docs/rust-native/adr/0001-x.md",
                     ".claude/skills/rn-port/SKILL.md"):
            self.assertTrue(rn_changed.is_prose(path), path)

    def test_what_a_gate_reads_or_nobody_thought_of_is_not(self):
        for path in (
                # The ledgers that lit and the sweep are compared with.
                "docs/rust-native/status/lit-ledger.json", "docs/rust-native/status/ir-sweep.txt",
                "docs/rust-native/port-map.toml", "docs/rust-native/status/upstream-backlog.md",
                ".claude/hooks/guard_oracle.py", ".claude/settings.json",
                "llvm-rs/crates/ir/src/lib.rs", "llvm-rs/README.md", "utils/rust-native/rn_lit.py",
                ".github/workflows/rn-ci.yml", "llvm/docs/LangRef.md", "clang/README.md", "docs/other.md",
                "new.sh", "sub/AGENTS.md"):
            self.assertFalse(rn_changed.is_prose(path), path)


class PullRequest(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.git("init", "-q", "-b", "base")
        self.commit("README.md", "docs/rust-native/a.md", "llvm-rs/a.rs")

    def git(self, *args: str):
        subprocess.run(["git", "-C", self.root, "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
                       check=True, stdout=subprocess.DEVNULL)

    def commit(self, *paths: str):
        for path in paths:
            file = self.root / path
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(f"{file.read_text() if file.exists() else ''}{path}\n" * 9)
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "x")

    def changes_code(self, *paths: str) -> bool:
        """What it says of a pull request with these paths, on the merge that
        GitHub makes of it, with a base that has moved."""
        self.git("switch", "-q", "-C", "topic")
        if paths:
            self.commit(*paths)
        self.git("switch", "-q", "base")
        self.commit("llvm-rs/of-the-base.rs")
        self.git("merge", "-q", "--no-ff", "-m", "Merge", "topic")
        return rn_changed.changes_code("pull_request", self.root)

    def test_prose_and_not_what_the_base_got_meanwhile(self):
        self.assertFalse(self.changes_code("README.md", "docs/rust-native/new.md"))

    def test_one_other_file_is_enough(self):
        self.assertTrue(self.changes_code("README.md", "docs/rust-native/status/lit-ledger.json"))

    def test_code_that_becomes_a_document(self):
        (self.root / "llvm-rs/a.rs").rename(self.root / "docs/rust-native/b.md")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "x")
        self.assertTrue(rn_changed.changes_code("pull_request", self.root))

    def test_no_change_at_all_is_no_reason_to_skip(self):
        self.git("commit", "-q", "--allow-empty", "-m", "x")
        self.assertTrue(rn_changed.changes_code("pull_request", self.root))

    def test_other_events_run_everything(self):
        self.assertFalse(self.changes_code("README.md"))
        for event in ("push", "workflow_dispatch", "schedule", ""):
            self.assertTrue(rn_changed.changes_code(event, self.root), event)

    def test_a_clone_without_the_base_is_an_error(self):
        with self.assertRaises(subprocess.CalledProcessError):
            rn_changed.changes_code("pull_request", self.root)


if __name__ == "__main__":
    unittest.main()
