#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""The checks that the rust-native ruleset requires cannot be passed by not
running them: each is a job that runs on every pull request, in full, and
fails when a step of it fails, or a job that does so for all others of its
workflow.

Run by `cargo xtask ci`, or directly:
    python3 -m unittest discover -s utils/rust-native -p 'test_*.py'
"""

import json
import re
import subprocess
import textwrap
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

# Conditions that steps of a required job may have, by job. Any other could
# skip a gate, and the job would pass without it.
MAY_SKIP = {
    "oracle": {"steps.oracle.outputs.cached != 'true'"},
    "gate": {"steps.changed.outputs.gate == 'true'",
             "steps.changed.outputs.gate != 'true'"},
    "fuzz": {"steps.changed.outputs.fuzz == 'true'",
             "steps.changed.outputs.fuzz != 'true'",
             "always() && steps.changed.outputs.fuzz == 'true'"},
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


def jobs_of(check: str) -> dict[str, str]:
    """The jobs of the workflow of a required check, with their text."""
    jobs = block(workflow_of(check).read_text(), "jobs", 0)
    return {name: block(jobs, name, 2) for name in re.findall(r"(?m)^  ([\w-]+):", jobs)}


class RequiredChecks(unittest.TestCase):
    def test_every_gate_is_required(self):
        self.assertEqual(required_checks(), ["gate", "oracle-gates", "fuzz"])
        ruleset = json.loads(RULESET.read_text())
        self.assertEqual(ruleset["enforcement"], "active")
        self.assertEqual(ruleset["conditions"]["ref_name"], {"include": ["refs/heads/rust-native"], "exclude": []})
        self.assertEqual(ruleset["bypass_actors"], [])

    def test_they_run_on_every_pull_request(self):
        # A job that a filter or a condition skips never reports, or reports
        # success.
        for check in required_checks():
            text = workflow_of(check).read_text()
            trigger = block(block(text, "on", 0), "pull_request", 2)
            self.assertIn("branches: [rust-native]", trigger, check)
            self.assertNotRegex(trigger, r"paths|types|branches-ignore", check)
            jobs = jobs_of(check)
            self.assertNotRegex(jobs[check], r"(?m)^    name:", check)
            for name, job in jobs.items():
                condition = block(job, "if", 4).strip()
                if self.waits(jobs, check, name):
                    self.assertEqual(condition, "${{ always() }}", name)
                elif name == check:
                    self.assertEqual(condition, "", name)
                else:
                    # Optional expensive jobs may be skipped by a classifier;
                    # the required aggregate job still reports.
                    self.assertIn(condition, {"", "needs.changes.outputs.oracle == 'true'"}, name)

    @staticmethod
    def waits(jobs: dict[str, str], check: str, name: str) -> bool:
        """Whether this job is a required check that stands for other jobs."""
        return name == check and len(jobs) > 1

    def test_one_that_stands_for_other_jobs_needs_all_of_them_to_pass(self):
        standing = [check for check in required_checks() if len(jobs_of(check)) > 1]
        self.assertEqual(standing, ["oracle-gates"])
        for check in standing:
            jobs = jobs_of(check)
            needs = re.findall(r"[\w-]+", block(jobs[check], "needs", 4))
            self.assertEqual(sorted([*needs, check]), sorted(jobs))
            self.assertIn("RESULTS: ${{ join(needs.*.result, ' ') }}", jobs[check])
            script = textwrap.dedent(jobs[check].split("run: |\n", 1)[1])
            for results, passes in [
                ("success success", True),
                ("success", True),
                ("", False),
                ("failure success", False),
                ("success skipped", True),
                ("skipped skipped", True),
                ("cancelled success", False),
            ]:
                run = subprocess.run(["bash", "-e", "-c", script], env={"RESULTS": results},
                                     stdout=subprocess.DEVNULL)
                self.assertEqual(run.returncode == 0, passes, results)

    def test_a_failing_step_fails_them(self):
        for check in required_checks():
            for name, job in jobs_of(check).items():
                self.assertNotRegex(job, r"(?m)^    continue-on-error:", name)
                steps = re.split(r"(?m)^      - ", block(job, "steps", 4))[1:]
                self.assertTrue(steps, name)
                for step in steps:
                    for condition in re.findall(r"(?m)^(?: {8})?if: *(.*)$", step):
                        self.assertIn(condition, {"always()"} | MAY_SKIP.get(name, set()), f"{name}: {step[:80]}")
                    title = re.match(r"name: (.*)", step)
                    if title and title[1] in MAY_FAIL:
                        continue
                    self.assertNotRegex(step, r"continue-on-error|\|\| true\b", f"{name}: {step[:80]}")

    def test_every_gate_of_rule_r2_is_a_step_of_one(self):
        for check, commands in {
            "gate": ["ci"],
            "oracle-gates": ["diff", "lit --check", "sweep --check", "perf-guard", "scale --check"],
            "fuzz": ["fuzz all"],
        }.items():
            steps = "\n".join(jobs_of(check).values())
            for command in commands:
                self.assertRegex(steps, rf"(?m)^ +(run: )?cargo xtask {command}( |$)", check)

    def test_every_shape_is_in_a_shard(self):
        shards = re.search(r"shard: \[(.*)\]", jobs_of("oracle-gates")["scaling"])[1].split(", ")
        self.assertEqual(shards, [f"{k}/{len(shards)}" for k in range(1, len(shards) + 1)])

    def test_a_newer_commit_cancels_them(self):
        for check in required_checks():
            concurrency = block(workflow_of(check).read_text(), "concurrency", 0)
            self.assertIn("group: ${{ github.workflow }}-${{ github.ref }}", concurrency, check)
            self.assertIn("cancel-in-progress: true", concurrency, check)

    def test_a_resumed_sync_branch_merges_the_current_rust_native_tip(self):
        sync = (WORKFLOWS / "rn-upstream-sync.yml").read_text()
        upstream = "ci-fetch-base.sh https://github.com/llvm/llvm-project.git main"
        self.assertLess(sync.index(upstream), sync.index("git merge --no-edit --no-ff refs/remotes/origin/rust-native"))
        self.assertIn("ci-fetch-base.sh origin rust-native refs/remotes/origin/rust-native", sync)
        self.assertIn("git merge --no-edit --no-ff refs/remotes/origin/rust-native", sync)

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
