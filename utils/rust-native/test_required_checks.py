#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""The checks that the rust-native ruleset requires cannot be passed by not
running them: each is a job that runs on every pull request, in full, and
fails when a step of it fails.

Run by `cargo xtask ci`, or directly:
    python3 -m unittest discover -s utils/rust-native -p 'test_*.py'
"""

import json
import re
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = REPO_ROOT / ".github/workflows"
RULESET = REPO_ROOT / "utils/rust-native/rulesets/rust-native.json"
WAIT_FOR_MERGE = REPO_ROOT / "utils/rust-native/wait-for-merge.sh"

# Steps of a required job that may fail without failing it, and why.
MAY_FAIL = {
    # rustc's C++ wrapper against upstream's API: no change on this branch can
    # fix it (R1).
    "rustc llvm-wrapper compiles against the oracle",
}


def block(text: str, key: str, indent: int) -> str:
    """The lines under `key:` at `indent` in a YAML file, without comments."""
    lines = iter(text.splitlines())
    start = " " * indent + key + ":"
    for line in lines:
        if line.startswith(start):
            break
    else:
        return ""
    found = [line[len(start):]]
    for line in lines:
        if line.strip() and not line.lstrip().startswith("#"):
            if len(line) - len(line.lstrip()) <= indent:
                break
            found.append(line)
    return "\n".join(found)


def required_checks() -> list[str]:
    rules = json.loads(RULESET.read_text())["rules"]
    parameters = next(rule["parameters"] for rule in rules if rule["type"] == "required_status_checks")
    return [check["context"] for check in parameters["required_status_checks"]]


def workflow_of(check: str) -> Path:
    found = [path for path in sorted(WORKFLOWS.glob("rn-*.yml"))
             if block(block(path.read_text(), "jobs", 0), check, 2)]
    if len(found) != 1:
        raise AssertionError(f"required check {check} is a job of {len(found)} workflows")
    return found[0]


class RequiredChecks(unittest.TestCase):
    def test_every_gate_is_required(self):
        self.assertEqual(required_checks(), ["gate", "oracle-gates", "fuzz"])

    def test_they_run_on_every_pull_request(self):
        # A job that a filter or a condition skips never reports, or reports
        # success.
        for check in required_checks():
            text = workflow_of(check).read_text()
            trigger = block(block(text, "on", 0), "pull_request", 2)
            self.assertIn("branches: [rust-native]", trigger, check)
            self.assertNotRegex(trigger, r"paths|types|branches-ignore", check)
            job = block(block(text, "jobs", 0), check, 2)
            self.assertNotRegex(job, r"(?m)^    if:", check)
            self.assertNotRegex(job, r"(?m)^    name:", check)

    def test_a_failing_step_fails_them(self):
        for check in required_checks():
            job = block(block(workflow_of(check).read_text(), "jobs", 0), check, 2)
            self.assertNotRegex(job, r"(?m)^    continue-on-error:", check)
            for step in re.split(r"(?m)^      - ", block(job, "steps", 4))[1:]:
                name = re.match(r"name: (.*)", step)
                if name and name[1] in MAY_FAIL:
                    continue
                self.assertNotRegex(step, r"continue-on-error|\|\| true\b", f"{check}: {step[:80]}")

    def test_the_sync_starts_and_awaits_them(self):
        # GITHUB_TOKEN's pushes start no workflow, so the sync starts each.
        checks = required_checks()
        self.assertIn("${RN_REQUIRED_CHECKS:-" + " ".join(checks) + "}", WAIT_FOR_MERGE.read_text())
        sync = (WORKFLOWS / "rn-upstream-sync.yml").read_text()
        runs = [len(re.findall(rf'gh workflow run {re.escape(workflow_of(check).name)} --ref "\$SYNC_BRANCH"', sync))
                for check in checks]
        self.assertEqual(runs, [3] * len(checks))


if __name__ == "__main__":
    unittest.main()
