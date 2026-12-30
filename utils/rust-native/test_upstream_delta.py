#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""The generated upstream backlog is checked against its generator."""

import contextlib
import io
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import upstream_delta


class Backlog(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.git("init", "-q", "-b", "main")
        (self.root / "llvm/lib/IR").mkdir(parents=True)
        (self.root / "llvm/lib/IR/x.cpp").write_text("one\n")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "one")
        first = self.git("rev-parse", "HEAD").stdout.decode().strip()
        (self.root / "docs/rust-native/status").mkdir(parents=True)
        (self.root / "docs/rust-native/port-map.toml").write_text(f'''\
[[component]]
id = "ir"
milestone = "M1"
status = "partial"
cpp = ["llvm/lib/IR"]
tests = []
rust = []
synced_upstream = "{first}"
''')
        (self.root / "llvm/lib/IR/x.cpp").write_text("two\n")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "two")
        self.port_map = self.root / "docs/rust-native/port-map.toml"
        self.backlog = self.root / "docs/rust-native/status/upstream-backlog.md"

    def git(self, *args: str):
        return subprocess.run(["git", "-C", str(self.root), "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
                              check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def call(self, *args: str) -> int:
        with (mock.patch.object(upstream_delta, "REPO_ROOT", self.root),
              mock.patch.object(upstream_delta, "PORT_MAP", self.port_map),
              mock.patch.object(upstream_delta, "BACKLOG", self.backlog),
              mock.patch.object(sys, "argv", ["upstream-delta", *args]),
              contextlib.redirect_stdout(io.StringIO()),
              contextlib.redirect_stderr(io.StringIO())):
            return upstream_delta.main()

    def test_check_accepts_what_write_made_and_rejects_a_stale_file(self):
        self.assertEqual(self.call("--write"), 0)
        self.assertEqual(self.call("--check"), 0)
        self.backlog.write_text(self.backlog.read_text() + "\nstale\n")
        self.assertEqual(self.call("--check"), 1)


if __name__ == "__main__":
    unittest.main()
