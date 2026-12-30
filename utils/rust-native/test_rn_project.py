#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Tests for the documentation, manifest, policy, scope and branch gates."""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

import rn_branch
import rn_changed
import rn_docs
import rn_manifest
import rn_policy
import rn_scope


class GeneratedDocs(unittest.TestCase):
    def test_a_generated_block_replaces_only_its_body(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "doc.md"
            path.write_text("before\n<!-- BEGIN GENERATED: x -->\nold\n<!-- END GENERATED: x -->\nafter\n")
            self.assertEqual(rn_docs.replace_block(path, "x", "new"),
                             "before\n<!-- BEGIN GENERATED: x -->\nnew\n<!-- END GENERATED: x -->\nafter\n")

    def test_a_missing_block_is_an_error(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "doc.md"
            path.write_text("no markers\n")
            with self.assertRaises(rn_docs.DocsError):
                rn_docs.replace_block(path, "x", "new")

    def test_status_table_lists_the_new_scope_file(self):
        table = rn_docs.status_table()
        self.assertIn("| `scope.md` |", table)
        self.assertIn("ADR-0009 trigger", table)

    def test_adr_index_reads_the_status_of_each_file(self):
        index = rn_docs.adr_index()
        self.assertIn("| [0001](0001-scope-compat-contract.md) | Scope and compatibility contract | Accepted |", index)
        self.assertIn("[0011](0011-performance-evidence.md)", index)

    def test_the_checked_in_blocks_links_and_commands_are_current(self):
        self.assertEqual(rn_docs.check_generated(), [])
        self.assertEqual(rn_docs.check_links(), [])
        self.assertEqual(rn_docs.check_commands(), [])

    def test_the_standalone_docs_check_includes_scope_and_manifests(self):
        self.assertEqual(rn_docs.check_all(), [])


class ChangeClassifier(unittest.TestCase):
    def test_docs_only_runs_the_fast_gate_but_not_the_expensive_ones(self):
        self.assertEqual(rn_changed.classify(["docs/rust-native/ROADMAP.md"]),
                         {"oracle": False, "fuzz": False, "gate": True})

    def test_a_seed_change_runs_oracle_and_fuzz(self):
        fields = rn_changed.classify(["llvm/test/Bitcode/a.ll"])
        self.assertTrue(fields["oracle"])
        self.assertTrue(fields["fuzz"])
        self.assertFalse(fields["gate"])

    def test_an_oracle_only_change_skips_fuzz_and_the_fast_gate(self):
        fields = rn_changed.classify(["llvm/test/DebugInfo/a.ll"])
        self.assertTrue(fields["oracle"])
        self.assertFalse(fields["fuzz"])
        self.assertFalse(fields["gate"])

    def test_oracle_build_inputs_and_gate_setup_are_inputs(self):
        for path in ("cmake/LLVMConfig.cmake.in", ".github/actions/rn-oracle/action.yml",
                     ".github/workflows/rn-oracle-gates.yml"):
            self.assertTrue(rn_changed.classify([path])["oracle"], path)
        self.assertTrue(rn_changed.classify([".github/workflows/rn-fuzz.yml"])["fuzz"])

    def test_an_agent_file_runs_the_repository_wide_gate(self):
        self.assertTrue(rn_changed.classify([".claude/agents/rn-build-reviewer.md"])["gate"])

    def test_a_depth_one_checkout_can_diff_its_fetched_base(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "source"
            clone = Path(directory) / "clone"

            def git(root, *args):
                return subprocess.run(["git", "-C", str(root), *args], check=True,
                                      stdout=subprocess.PIPE, text=True).stdout.strip()

            source.mkdir()
            git(source, "init", "-q")
            git(source, "config", "user.name", "test")
            git(source, "config", "user.email", "test@example.com")
            (source / "base").write_text("base")
            git(source, "add", ".")
            git(source, "commit", "-qm", "base")
            base = git(source, "rev-parse", "HEAD")
            (source / "feature").write_text("feature")
            git(source, "add", ".")
            git(source, "commit", "-qm", "feature")
            subprocess.run(["git", "clone", "--quiet", "--depth=1", f"file://{source}", str(clone)],
                           check=True)
            git(clone, "fetch", "--quiet", "--no-tags", "--depth=1", "origin", base)
            old_root = rn_changed.REPO_ROOT
            rn_changed.REPO_ROOT = str(clone)
            try:
                paths = rn_changed.changed(base)
            finally:
                rn_changed.REPO_ROOT = old_root
            self.assertIn("feature", paths)

    def test_an_oracle_only_change_skips_fuzz_and_the_fast_gate(self):
        fields = rn_changed.classify(["llvm/test/DebugInfo/a.ll"])
        self.assertTrue(fields["oracle"])
        self.assertFalse(fields["fuzz"])
        self.assertFalse(fields["gate"])


class Manifests(unittest.TestCase):
    def test_the_current_manifests_are_consistent(self):
        failures = []
        rn_manifest.check_port_map(failures)
        rn_manifest.check_scope(failures)
        rn_manifest.check_rustc_needs(failures)
        rn_manifest.check_gates(failures)
        rn_manifest.check_status(failures)
        self.assertEqual(failures, [])


class Policy(unittest.TestCase):
    def test_the_core_has_no_external_crate(self):
        failures = []
        rn_policy.check_r5(failures)
        self.assertEqual(failures, [])

    def test_the_core_toolchain_is_stable(self):
        failures = []
        rn_policy.check_r6(failures)
        self.assertEqual(failures, [])

    def test_every_external_action_is_pinned(self):
        failures = []
        rn_policy.check_pins(failures)
        self.assertEqual(failures, [])

    def test_a_disabled_live_ruleset_is_reported(self):
        expected = {"enforcement": "active", "rules": [{"type": "required_status_checks", "parameters": {
            "strict_required_status_checks_policy": True,
            "required_status_checks": [{"context": "gate"}]}}]}
        live = {"enforcement": "evaluate", "rules": expected["rules"]}
        self.assertIn("enforcement", rn_policy.ruleset_problem(expected, live))
        live["enforcement"] = "active"
        self.assertIsNone(rn_policy.ruleset_problem(expected, live))

    def test_upstream_commits_in_a_sync_merge_are_not_subject_checked(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            def git(*args):
                return subprocess.run(["git", "-C", str(root), *args], check=True,
                                      stdout=subprocess.PIPE, text=True).stdout.strip()

            git("init", "-q")
            git("config", "user.name", "test")
            git("config", "user.email", "test@example.com")
            (root / "file").write_text("base")
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            git("branch", "main")
            git("checkout", "-q", "main")
            (root / "upstream").write_text("upstream")
            git("add", ".")
            git("commit", "-qm", "clang: Recognize sqrt declarations")
            git("checkout", "-q", "-b", "rust-native")
            (root / "fork").write_text("fork")
            git("add", ".")
            git("commit", "-qm", "rust-native: merge upstream")
            git("merge", "--no-ff", "-m", "Merge upstream", "main")
            old_root, old_base = rn_policy.REPO_ROOT, os.environ.get("RN_BASE")
            rn_policy.REPO_ROOT, os.environ["RN_BASE"] = root, base
            try:
                failures = []
                rn_policy.check_r8(failures)
            finally:
                rn_policy.REPO_ROOT = old_root
                if old_base is None:
                    del os.environ["RN_BASE"]
                else:
                    os.environ["RN_BASE"] = old_base
            self.assertEqual(failures, [])


class Scope(unittest.TestCase):
    ENTRIES = [
        {"id": "ir", "milestone": "M1", "status": "partial", "rust": ["llvm-rs/crates/ir/src"]},
        {"id": "intrinsics", "milestone": "M2", "status": "partial", "rust": ["llvm-rs/crates/ir/src/intrinsic_attrs.rs"]},
        {"id": "codegen", "milestone": "M4", "status": "planned", "rust": ["llvm-rs/crates/codegen"]},
    ]

    def test_the_most_specific_component_wins(self):
        self.assertEqual(rn_scope.component_for("llvm-rs/crates/ir/src/intrinsic_attrs.rs", self.ENTRIES)["id"],
                         "intrinsics")

    def test_a_partial_later_component_is_allowed(self):
        self.assertIsNone(rn_scope.later_planned("llvm-rs/crates/ir/src/intrinsic_attrs.rs", self.ENTRIES, "M1"))

    def test_a_planned_later_component_is_refused(self):
        self.assertEqual(rn_scope.later_planned("llvm-rs/crates/codegen/x.rs", self.ENTRIES, "M1")["id"], "codegen")

    def test_a_path_outside_every_component_has_no_owner(self):
        self.assertIsNone(rn_scope.component_for("llvm-rs/crates/unknown/x.rs", self.ENTRIES))

    def test_a_clean_test_merge_does_not_attribute_inherited_spike_paths(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            def git(*args):
                return subprocess.run(["git", "-C", str(root), *args], check=True,
                                      stdout=subprocess.PIPE, text=True).stdout.strip()

            git("init", "-q")
            git("config", "user.name", "test")
            git("config", "user.email", "test@example.com")
            (root / "base").write_text("base")
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            git("branch", "main")
            git("checkout", "-q", "main")
            (root / "other").write_text("other")
            git("add", ".")
            git("commit", "-qm", "rust-native: upstream main")
            git("checkout", "-q", "-b", "feature", base)
            spike = root / "llvm-rs/crates/codegen/x.rs"
            spike.parent.mkdir(parents=True)
            spike.write_text("spike")
            git("add", ".")
            git("commit", "-qm", "rust-native: spike: prototype TableGen")
            git("checkout", "-q", "-b", "pr", "main")
            git("merge", "--no-ff", "-m", "Merge feature", "feature")
            old_root = rn_scope.REPO_ROOT
            rn_scope.REPO_ROOT = root
            try:
                changes = [(path, rn_scope.commit_subject(sha))
                           for sha in rn_scope.commit_shas(base)
                           for path in rn_scope.commit_paths(sha)]
            finally:
                rn_scope.REPO_ROOT = old_root
            failures, _ = rn_scope.check_changes(changes, self.ENTRIES, "M1")
            self.assertEqual(failures, [])
            self.assertIn("llvm-rs/crates/codegen/x.rs", {path for path, _ in changes})

    def test_a_spike_does_not_exempt_an_unmarked_commit_in_the_same_pr(self):
        failures, _ = rn_scope.check_changes([
            ("llvm-rs/crates/codegen/x.rs", "rust-native: spike: prototype"),
            ("llvm-rs/crates/codegen/x.rs", "rust-native: ordinary change"),
        ], self.ENTRIES, "M1")
        self.assertEqual(len(failures), 1)
        self.assertIn("ordinary change", failures[0])

    def test_a_spike_marker_uses_the_r8_prefix(self):
        self.assertTrue(rn_scope.is_spike("rust-native: spike: prototype TableGen"))
        self.assertTrue(rn_scope.is_spike("llvm-rs(ir): spike: prototype TableGen"))
        self.assertFalse(rn_scope.is_spike("spike: prototype TableGen"))


class BranchBudget(unittest.TestCase):
    def test_the_current_branch_is_within_budget(self):
        data = rn_branch.summarise()
        self.assertEqual(data["failures"], [])
        self.assertEqual(data["triggers"], [])
        self.assertIn("not met", rn_branch.render(data))

    def test_scope_prefixes_do_not_match_a_sibling_name(self):
        self.assertTrue(rn_branch.is_under("llvm/test/a.ll", ["llvm/test"]))
        self.assertFalse(rn_branch.is_under("llvm/testing/a.ll", ["llvm/test"]))

    def test_a_fake_over_budget_is_a_trigger(self):
        data = {"files": 1, "bytes": 1, "categories": {}, "triggers": ["tracked files 1 > 0"],
                "needs": {"monorepo": {"max_tracked_files": 0, "max_tracked_bytes": 1, "max_llvm_test_files": 0},
                          "targets": [], "tools": [], "files": [], "product": []},
                "failures": []}
        self.assertIn("tracked files 1 > 0", rn_branch.render(data))


if __name__ == "__main__":
    unittest.main()
