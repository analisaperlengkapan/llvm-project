#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Tests for utils/rust-native/rn_progress.py.

Run by `cargo xtask ci` through `python3 -m unittest discover -s
utils/rust-native -p 'test_*.py'`, or directly:
    python3 -m unittest utils/rust-native/test_rn_progress.py
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import rn_progress

SCRIPT = Path(__file__).resolve().with_name("rn_progress.py")


class ProgressModel(unittest.TestCase):
    def test_model_is_valid(self):
        errors = rn_progress.validate_model(rn_progress.load_toml(rn_progress.MODEL_PATH))
        self.assertEqual(errors, [])

    def test_report_is_deterministic(self):
        model = rn_progress.load_toml(rn_progress.MODEL_PATH)
        first = rn_progress.build_report(model)
        second = rn_progress.build_report(model)
        self.assertEqual(rn_progress.canonical_json(first), rn_progress.canonical_json(second))
        self.assertEqual(rn_progress.markdown_report(first), rn_progress.markdown_report(second))

    def test_cli_is_deterministic_across_hash_seeds(self):
        outputs = []
        with tempfile.TemporaryDirectory() as root:
            for seed in ("0", "1"):
                directory = Path(root) / seed
                environment = os.environ.copy()
                environment["PYTHONHASHSEED"] = seed
                subprocess.run(
                    [sys.executable, str(SCRIPT), "--update", "--out", str(directory), "--quiet"],
                    check=True, env=environment, cwd=rn_progress.REPO_ROOT,
                )
                outputs.append((directory / "progress.json", directory / "progress.md"))
            for index, name in enumerate(("progress.json", "progress.md")):
                self.assertEqual(outputs[0][index].read_bytes(),
                                 outputs[1][index].read_bytes(), name)

    def test_scores_are_bounded_and_ordered(self):
        report = rn_progress.build_report(rn_progress.load_toml(rn_progress.MODEL_PATH))
        for milestone in report["milestones"]:
            score = milestone["score"]
            self.assertGreaterEqual(score["lower"], 0.0, milestone["id"])
            self.assertLessEqual(score["lower"], score["upper"], milestone["id"])
            self.assertLessEqual(score["upper"], 1.0, milestone["id"])
            self.assertGreaterEqual(score["coverage"], 0.0, milestone["id"])
            self.assertLessEqual(score["coverage"], 1.0, milestone["id"])
            self.assertIn(milestone["status"], rn_progress.STATUSES)

    def test_unmeasured_criteria_score_zero(self):
        report = rn_progress.build_report(rn_progress.load_toml(rn_progress.MODEL_PATH))
        for milestone in report["milestones"]:
            for dimension in rn_progress.DIMENSIONS:
                for criterion in milestone[dimension]["criteria"]:
                    if not criterion["measured"]:
                        self.assertEqual(criterion["score"], 0.0, criterion["id"])

    def test_milestones_are_in_roadmap_order(self):
        report = rn_progress.build_report(rn_progress.load_toml(rn_progress.MODEL_PATH))
        numbers = [int(m["id"][1:]) for m in report["milestones"]]
        self.assertEqual(numbers, sorted(numbers))

    def test_report_has_required_sections(self):
        report = rn_progress.build_report(rn_progress.load_toml(rn_progress.MODEL_PATH))
        markdown = rn_progress.markdown_report(report)
        for heading in ("# rust-native progress report", "## Snapshot", "## Formula",
                        "## Executive summary", "## Milestones", "## Criteria",
                        "## Warnings", "## Inputs"):
            self.assertIn(heading, markdown)

    def test_no_absolute_paths_in_report(self):
        report = rn_progress.build_report(rn_progress.load_toml(rn_progress.MODEL_PATH))
        text = rn_progress.canonical_json(report)
        self.assertNotIn(str(rn_progress.REPO_ROOT), text)
        self.assertNotIn("/workspace/", text)
        self.assertNotIn("/tmp/", text)

    def test_committed_report_is_current(self):
        run = subprocess.run(
            [sys.executable, str(SCRIPT), "--check"],
            cwd=rn_progress.REPO_ROOT, text=True, capture_output=True,
        )
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
