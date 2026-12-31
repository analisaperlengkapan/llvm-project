#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""The checks that the rust-native ruleset requires cannot be passed by not
running them: each is a job that runs on every pull request, in full, and
fails when a step of it fails, or a job that does so for all others of its
workflow. Such a one passes without them only when the pull request changes
nothing but prose (test_rn_changed.py).

Run by `cargo xtask ci`, or directly:
    python3 -m unittest discover -s utils/rust-native -p 'test_*.py'
"""

import json
import re
import subprocess
import textwrap
import tomllib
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
MAY_SKIP = {"oracle": {"steps.oracle.outputs.cached != 'true'"}}

# The one condition that a job may have, and only if a required check that
# knows the reason waits for it.
UNLESS_PROSE = "needs.changes.outputs.code != 'false'"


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

    def test_every_ruleset_parameter_is_locked(self):
        ruleset = json.loads(RULESET.read_text())
        rules = {rule["type"]: rule["parameters"] for rule in ruleset["rules"] if "parameters" in rule}
        self.assertEqual(rules["pull_request"], {
            "required_approving_review_count": 0,
            "dismiss_stale_reviews_on_push": False,
            "require_code_owner_review": False,
            "require_last_push_approval": False,
            "required_review_thread_resolution": True,
            "allowed_merge_methods": ["merge"],
        })
        checks = rules["required_status_checks"]
        self.assertTrue(checks["strict_required_status_checks_policy"])
        self.assertFalse(checks["do_not_enforce_on_create"])
        self.assertEqual([(check["context"], check["integration_id"])
                          for check in checks["required_status_checks"]],
                         [("gate", 15368), ("oracle-gates", 15368), ("fuzz", 15368)])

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
                elif condition:
                    self.assertTrue(self.waits(jobs, check, check), name)
                    self.assertEqual(condition, UNLESS_PROSE, name)
                    # Without this the output is empty, and the job always runs.
                    self.assertEqual(block(job, "needs", 4).strip(), "changes", name)

    def test_the_job_that_can_skip_the_others_asks_rn_changed(self):
        for check in ("oracle-gates", "fuzz", "gate"):
            job = jobs_of(check)["changes"]
            self.assertIn("code: ${{ steps.changes.outputs.code }}", block(job, "outputs", 4), check)
            self.assertIn('run: python3 utils/rust-native/rn_changed.py >> "$GITHUB_OUTPUT"', job, check)
            self.assertIn("fetch-depth: 2", job, check)

    @staticmethod
    def waits(jobs: dict[str, str], check: str, name: str) -> bool:
        """Whether this job is a required check that stands for other jobs."""
        return name == check and len(jobs) > 1

    def test_one_that_stands_for_other_jobs_needs_all_of_them_to_pass(self):
        standing = [check for check in ("oracle-gates", "fuzz", "gate") if len(jobs_of(check)) > 1]
        self.assertEqual(standing, ["oracle-gates", "fuzz", "gate"])
        for check in standing:
            jobs = jobs_of(check)
            needs = re.findall(r"[\w-]+", block(jobs[check], "needs", 4))
            self.assertEqual(sorted([*needs, check]), sorted(jobs))
            self.assertIn("RESULTS: ${{ join(needs.*.result, ' ') }}", jobs[check])
            self.assertIn("CODE: ${{ needs.changes.outputs.code }}", jobs[check])
            script = textwrap.dedent(jobs[check].split("run: |\n", 1)[1])
            for code, results, passes in [
                ("true", "success success", True),
                ("true", "success", True),
                ("true", "", False),
                ("true", "failure success", False),
                ("true", "success skipped", False),
                ("true", "cancelled success", False),
                ("false", "success skipped", True),
                ("false", "success failure", False),
                ("false", "success cancelled", False),
                ("false", "", False),
                # No answer is not the answer that only prose changed.
                ("", "success skipped", False),
                ("", "failure skipped", False),
                ("", "success success", True),
            ]:
                run = subprocess.run(["bash", "-e", "-c", script], env={"RESULTS": results, "CODE": code},
                                     stdout=subprocess.DEVNULL)
                self.assertEqual(run.returncode == 0, passes, (check, code, results))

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
            "gate": [
                "python3 utils/rust-native/audit_tree.py",
                "python3 utils/rust-native/rn_docs.py --check",
                "python3 utils/rust-native/rn_policy.py --check",
                "python3 utils/rust-native/rn_progress.py --check",
                "python3 utils/rust-native/upstream_delta.py --check",
                "python3 -m unittest discover",
                "cargo xtask ci --rust-only",
            ],
            "oracle-gates": ["cargo xtask diff", "cargo xtask lit --check", "cargo xtask sweep --check",
                             "cargo xtask perf-guard", "cargo xtask scale --check"],
            "fuzz": ["cargo xtask fuzz"],
        }.items():
            steps = "\n".join(jobs_of(check).values())
            for command in commands:
                self.assertRegex(steps, rf"(?m)^ +(run: )?{re.escape(command)}( |$)", check)

    def test_every_shape_is_in_a_shard(self):
        shards = re.search(r"shard: \[(.*)\]", jobs_of("oracle-gates")["scaling"])[1].split(", ")
        self.assertEqual(shards, [f"{k}/{len(shards)}" for k in range(1, len(shards) + 1)])

    def test_every_fuzz_target_has_a_job_and_five_minutes(self):
        job = jobs_of("fuzz")["targets"]
        targets = re.search(r"target: \[(.*)\]", job)[1].split(", ")
        # What `cargo xtask fuzz all` runs, and what cargo-fuzz can build.
        xtask = (REPO_ROOT / "llvm-rs/xtask/src/main.rs").read_text()
        seeds = re.search(r"^const FUZZ_SEEDS: .*?^\];", xtask, re.MULTILINE | re.DOTALL)[0]
        self.assertEqual(sorted(targets), sorted(re.findall(r'^ {4}(?:\(| {4})"(\w+)",', seeds, re.MULTILINE)))
        manifest = tomllib.loads((REPO_ROOT / "llvm-rs/fuzz/Cargo.toml").read_text())
        self.assertEqual(sorted(targets), sorted(binary["name"] for binary in manifest["bin"]))
        self.assertIn("fail-fast: false", job)
        self.assertIn("${{ github.event_name == 'pull_request' && '300' || inputs.seconds || '900' }}", job)
        sync = (WORKFLOWS / "rn-upstream-sync.yml").read_text()
        self.assertEqual(set(re.findall(r"rn-fuzz\.yml .*-f seconds=(\d+)", sync)), {"300"})

    def test_the_gate_checks_a_push_against_the_tip_before_it(self):
        text = workflow_of("gate").read_text()
        self.assertIn(
            "RN_BASE: ${{ github.event_name == 'push' && github.event.before || 'origin/rust-native' }}",
            text,
        )

    def test_a_newer_commit_cancels_them(self):
        for check in required_checks():
            concurrency = block(workflow_of(check).read_text(), "concurrency", 0)
            self.assertIn("group: ${{ github.workflow }}-${{ github.ref }}", concurrency, check)
            self.assertIn("cancel-in-progress: true", concurrency, check)

    def test_the_sync_makes_the_table_that_oracle_gates_wants(self):
        self.assertIn("run: python3 utils/rust-native/gen_intrinsics.py --check\n", jobs_of("oracle-gates")["correctness"])
        steps = (WORKFLOWS / "rn-upstream-sync.yml").read_text()
        order = ["uses: ./.github/actions/rn-oracle", "python3 utils/rust-native/gen_intrinsics.py\n",
                 "cargo xtask lit --check"]
        self.assertEqual(sorted(order, key=steps.index), order)

    def test_the_sync_does_not_commit_a_stale_backlog(self):
        sync = (WORKFLOWS / "rn-upstream-sync.yml").read_text()
        self.assertIn("cargo xtask upstream-delta --write)", sync)
        self.assertNotIn("upstream-delta --write) ||", sync)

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
