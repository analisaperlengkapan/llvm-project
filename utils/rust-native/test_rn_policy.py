#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Unit tests for rn_policy.py, on a small repository. That this one follows
the rules is for `rn_policy.py --check`, which `cargo xtask ci` runs, too."""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import rn_policy as policy

HASH = "0123456789abcdef0123456789abcdef01234567"
STARTED = f"""
[[component]]
id = "ir"
milestone = "M1"
status = "partial"
cpp = ["llvm/lib/IR"]
tests = []
rust = ["llvm-rs/crates/ir/src/a"]
synced_upstream = "{HASH}"
"""
PLANNED = """
[[component]]
id = "mc"
milestone = "M3"
status = "planned"
cpp = []
tests = []
rust = []
synced_upstream = "none"
"""
WORKSPACE = """
[workspace]
members = ["crates/*", "xtask"]
[workspace.package]
rust-version = "1.100"
[workspace.dependencies]
ir = { path = "crates/ir" }
serde = "1"
"""


class Policy(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        # RN_BASE is a commit of the repository that runs the tests.
        base = mock.patch.object(policy, "BASE", "origin/rust-native")
        base.start()
        self.addCleanup(base.stop)
        self.write("docs/rust-native/ROADMAP.md", "- **Open milestone:** M1. The owner closes it.\n")
        self.write("docs/rust-native/port-map.toml", STARTED + PLANNED)
        self.write("llvm/lib/IR/x.cpp")
        self.write("llvm-rs/crates/ir/src/a/b.rs")
        self.write("llvm-rs/Cargo.toml", WORKSPACE)
        self.write("llvm-rs/rust-toolchain.toml", '[toolchain]\nchannel = "1.100.0"\n')
        self.write("AGENTS.md", "- **R6: Stable Rust 1.100.0** for the core.\n")
        self.write("llvm-rs/crates/ir/Cargo.toml", '[dev-dependencies]\nproptest = "1"\n')
        self.write("llvm-rs/xtask/Cargo.toml", "[dependencies]\nir.workspace = true\n")

    def write(self, path: str, text: str = ""):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text)

    def fails(self, check, *parts: str):
        """There is one failure, with these parts."""
        failures = check(self.root)
        self.assertEqual(len(failures), 1, failures)
        for part in parts:
            self.assertIn(part, failures[0])


class PortMap(Policy):
    def map(self, text: str):
        self.write("docs/rust-native/port-map.toml", text)

    def test_a_right_map_passes(self):
        self.assertEqual(policy.check_port_map(self.root), [])

    def test_a_source_file_without_a_component(self):
        # A new crate is new work, and has to say of which milestone it is.
        self.write("llvm-rs/crates/codegen/Cargo.toml")
        self.write("llvm-rs/crates/codegen/src/isel.rs")
        self.fails(policy.check_port_map, "llvm-rs/crates/codegen/src/isel.rs")

    def test_a_crate_that_is_one_file(self):
        self.write("llvm-rs/crates/codegen/Cargo.toml")
        self.write("llvm-rs/crates/codegen/src/lib.rs")
        self.fails(policy.check_port_map, "llvm-rs/crates/codegen/src/lib.rs")

    def test_a_crate_outside_crates(self):
        self.write("llvm-rs/rustc-backend/Cargo.toml")
        self.write("llvm-rs/rustc-backend/src/a/b.rs")
        self.fails(policy.check_port_map, "llvm-rs/rustc-backend/src/a/b.rs")

    def test_developer_tools_port_nothing(self):
        for crate in ("xtask", "fuzz"):
            self.write(f"llvm-rs/{crate}/Cargo.toml", "[dependencies]\n")
            self.write(f"llvm-rs/{crate}/src/main.rs")
        self.assertEqual(policy.check_port_map(self.root), [])

    def test_a_component_named_fuzz_is_not_the_fuzz_harness(self):
        self.write("llvm-rs/crates/fuzz/Cargo.toml")
        self.write("llvm-rs/crates/fuzz/src/lib.rs")
        self.fails(policy.check_port_map, "llvm-rs/crates/fuzz/src/lib.rs")

    def test_a_name_that_only_starts_alike_is_another(self):
        self.write("llvm-rs/crates/ir/src/ab.rs")
        self.fails(policy.check_port_map, "ir/src/ab.rs")

    def test_a_component_of_a_later_milestone(self):
        self.write("llvm-rs/crates/mc/src/x.rs")
        mc = PLANNED.replace("planned", "partial").replace("rust = []", 'rust = ["llvm-rs/crates/mc"]').replace("none", HASH)
        self.map(STARTED + mc)
        self.fails(policy.check_port_map, "mc", "M1 is open")
        self.map(STARTED + mc + 'needed_by = "M2"\n')
        self.fails(policy.check_port_map, "mc", "M1 is open")
        self.map(STARTED + mc + 'needed_by = "M1"\n')
        self.assertEqual(policy.check_port_map(self.root), [])
        self.map(STARTED + mc)
        self.write("docs/rust-native/ROADMAP.md", "- **Open milestone:** M10.\n")
        self.assertEqual(policy.check_port_map(self.root), [])

    def test_a_planned_component_has_no_code(self):
        self.map(STARTED + PLANNED.replace("rust = []", 'rust = ["llvm-rs/crates/ir"]'))
        self.fails(policy.check_port_map, "mc", "is planned")

    def test_a_started_component_has_code_and_a_revision(self):
        self.map(STARTED.replace(HASH, HASH[:12]))
        self.fails(policy.check_port_map, "ir", "full hash")

    def test_a_path_that_is_gone(self):
        self.map(STARTED.replace("llvm/lib/IR", "llvm/lib/Gone"))
        self.fails(policy.check_port_map, "llvm/lib/Gone")

    def test_an_id_twice(self):
        self.map(STARTED + STARTED)
        self.fails(policy.check_port_map, "two components have the id ir")

    def test_a_broken_map_is_a_policy_error(self):
        for text in ('component = "x"\n', '[[component]]\nid = "ir"\n'):
            with self.subTest(text=text):
                self.map(text)
                with self.assertRaisesRegex(policy.PolicyError, "port-map.toml"):
                    policy.check_port_map(self.root)

    def test_no_open_milestone_is_an_error(self):
        self.write("docs/rust-native/ROADMAP.md", "")
        with self.assertRaises(policy.PolicyError):
            policy.check_port_map(self.root)


class Dependencies(Policy):
    def test_crates_of_the_workspace_and_test_tools_pass(self):
        self.assertEqual(policy.check_dependencies(self.root), [])

    def test_an_external_crate_in_any_table(self):
        for text in ('[dependencies]\nserde = "1"\n',
                     "[dependencies]\nserde.workspace = true\n",
                     '[dependencies]\nserde = { git = "https://x.org/serde" }\n',
                     '[dependencies]\nserde = { path = "../../../vendor/serde" }\n',
                     '[build-dependencies]\nserde = "1"\n',
                     '[target."cfg(unix)".dependencies]\nserde = "1"\n'):
            with self.subTest(text):
                self.write("llvm-rs/crates/ir/Cargo.toml", text)
                self.fails(policy.check_dependencies, "serde", "llvm-rs/crates/ir/Cargo.toml")

    def test_a_broken_manifest_is_a_policy_error(self):
        for path, text in (("llvm-rs/Cargo.toml", "[workspace]\n"),
                           ("llvm-rs/Cargo.toml", "[workspace\n"),
                           ("llvm-rs/crates/ir/Cargo.toml", "[target]\nunix = 1\n")):
            with self.subTest(path=path, text=text):
                self.setUp()
                self.write(path, text)
                with self.assertRaisesRegex(policy.PolicyError, Path(path).name):
                    policy.check_dependencies(self.root)


class Toolchain(Policy):
    def test_a_broken_manifest_is_a_policy_error(self):
        for path, text in (("llvm-rs/rust-toolchain.toml", "[toolchain]\n"),
                           ("llvm-rs/Cargo.toml", "[workspace]\n"),
                           ("llvm-rs/Cargo.toml", "[workspace\n")):
            with self.subTest(path=path, text=text):
                self.setUp()
                self.write(path, text)
                with self.assertRaisesRegex(policy.PolicyError, Path(path).name):
                    policy.check_toolchain(self.root)

    def test_a_stable_release_passes(self):
        self.assertEqual(policy.check_toolchain(self.root), [])

    def test_others(self):
        for channel, part in (("nightly-2026-12-01", "not a stable"), ("stable", "not a stable"),
                              ("1.101.0-beta.1", "not a stable")):
            self.write("llvm-rs/rust-toolchain.toml", f'[toolchain]\nchannel = "{channel}"\n')
            self.fails(policy.check_toolchain, part)

    def test_a_new_release_changes_all_places(self):
        self.write("llvm-rs/rust-toolchain.toml", '[toolchain]\nchannel = "1.101.0"\n')
        self.assertEqual(len(policy.check_toolchain(self.root)), 2)


class Subjects(Policy):
    def git(self, *args: str):
        return subprocess.run(["git", "-C", self.root, "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
                              check=True, stdout=subprocess.PIPE)

    def commit(self, subject: str):
        self.git("commit", "-q", "--allow-empty", "-m", subject)

    def test_titles(self):
        for subject in ("llvm-rs(ir): x", "llvm-rs(ir,bitcode): x", "rust-native: x", 'Revert "llvm-rs(ir): x"'):
            self.assertTrue(policy.is_titled(subject, 1), subject)
        for subject in ("x", "llvm-rs: x", "llvm-rs(ir) x", "rust-native:", "Merge the parsers", "[clang] x"):
            self.assertFalse(policy.is_titled(subject, 1), subject)
        self.assertTrue(policy.is_titled("Merge pull request #1 from a/b", 2))

    def test_only_what_the_branch_adds_and_llvm_did_not(self):
        self.git("init", "-q", "-b", "main")
        self.commit("[IR] of LLVM")
        self.git("switch", "-q", "-c", "topic")
        self.commit("old and wrong")
        self.git("update-ref", "refs/remotes/origin/rust-native", "HEAD")
        self.commit("rust-native: right")
        self.git("switch", "-q", "main")
        self.commit("[clang] new in LLVM")
        self.git("switch", "-q", "topic")
        self.git("merge", "-q", "--no-ff", "-m", "rust-native: merge upstream", "main")
        self.assertEqual(policy.check_subjects(self.root), [])
        self.commit("wrong")
        self.fails(policy.check_subjects, "R8", "wrong")

    def test_without_a_base_ci_fails(self):
        self.git("init", "-q", "-b", "main")
        for base in ("origin/rust-native", HASH):
            with (self.subTest(base), mock.patch.object(policy, "BASE", base),
                  mock.patch.dict(os.environ, {"CI": "true"}),
                  self.assertRaisesRegex(policy.PolicyError, f"no {base} to compare with")):
                policy.check_subjects(self.root)

    def test_a_local_clone_without_main_checks_the_base_it_has(self):
        self.git("init", "-q", "-b", "topic")
        self.commit("rust-native: base")
        self.git("update-ref", "refs/remotes/origin/rust-native", "HEAD")
        self.commit("bad subject")
        self.fails(policy.check_subjects, "bad subject")

    def test_a_push_compares_with_the_tip_before_it(self):
        self.git("init", "-q", "-b", "rust-native")
        self.commit("rust-native: base")
        before = self.git("rev-parse", "HEAD").stdout.decode().strip()
        self.commit("bad subject")
        with mock.patch.object(policy, "BASE", before):
            self.fails(policy.check_subjects, "bad subject")


class Actions(Policy):
    def assert_reusable(self, shared: str) -> None:
        self.write(".github/workflows/shared.yml", shared)
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  call:\n    uses: ./.github/workflows/shared.yml\n")
        self.assertEqual(policy.check_actions(self.root), [])

    def test_every_way_to_name_an_action(self):
        self.write(".github/actions/a/action.yml")
        self.write(".github/actions/docker/Dockerfile")
        self.write(".github/workflows/shared.yml", "on: workflow_call\n")
        for step, pinned in ((f"      - uses: actions/checkout@{HASH} # v7", True),
                             (f"        uses: actions/checkout@{HASH}", True),
                             ("        uses: ./.github/actions/a", True),
                             ("        \"uses\": ./.github/actions/a", True),
                             ("        uses: ./.github/actions/docker", True),
                             ("        uses: ./.github/actions/gone", False),
                             ("      - uses: actions/checkout@v7", False),
                             ("        uses: actions/checkout@v7", False),
                             ('      - uses: "actions/checkout@main"', False),
                             (f"      - uses: actions/checkout@{HASH[:12]}", False),
                             ("      - uses: actions/checkout", False)):
            with self.subTest(step):
                self.write(".github/workflows/a.yaml", f"steps:\n{step}\n")
                self.assertEqual(policy.check_actions(self.root) == [], pinned)

    def test_job_level_uses_is_a_reusable_workflow(self):
        self.assert_reusable("on: workflow_call\n")
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  call:\n    uses: ./.github/workflows/gone.yml\n")
        self.fails(policy.check_actions, "there is no reusable workflow ./.github/workflows/gone.yml")
        self.write(".github/actions/a/action.yml")
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  call:\n    uses: ./.github/actions/a\n")
        self.fails(policy.check_actions, "there is no reusable workflow ./.github/actions/a")

    def test_a_reusable_workflow_is_not_limited_to_four_spaces(self):
        self.write(".github/workflows/shared.yml", "on: workflow_call\n")
        self.write(".github/workflows/a.yaml",
                   "jobs:\n    call:\n        uses: ./.github/workflows/shared.yml\n")
        self.assertEqual(policy.check_actions(self.root), [])

    def test_document_markers_and_unsupported_shapes_fail_closed(self):
        cases = (
            "jobs:\n  t:\n    steps:\n      - &step\n        uses: actions/checkout@v4\n      - *step\n",
            "jobs:\n  t:\n    steps:\n      - run: echo hi\n        more text\n      - uses: actions/checkout@v4\n",
        )
        for workflow in cases:
            with self.subTest(workflow=workflow):
                self.write(".github/workflows/a.yaml", workflow)
                self.fails(policy.check_actions, "cannot parse YAML")

    def test_a_document_marker_does_not_hide_a_step(self):
        self.write(".github/workflows/a.yaml",
                   "---\njobs:\n  t:\n    steps:\n      - uses: actions/checkout@v4\n")
        self.fails(policy.check_actions, "not pinned to a full commit hash")

    def test_top_level_flow_and_runs_flow_are_parsed(self):
        for workflow in (
            "{on: push, jobs: {t: {steps: [{uses: actions/checkout@v4}]}}}\n",
            "name: x\nruns: {using: composite, steps: [{uses: actions/checkout@v4}]}\n",
        ):
            with self.subTest(workflow=workflow):
                self.write(".github/workflows/a.yaml", workflow)
                self.fails(policy.check_actions, "not pinned to a full commit hash")

    def test_extra_indent_after_a_sequence_dash_keeps_its_step(self):
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  t:\n    steps:\n      -   name: x\n"
                   "          uses: actions/checkout@v4\n")
        self.fails(policy.check_actions, "not pinned to a full commit hash")

    def test_flow_run_string_with_uses_is_not_an_action(self):
        self.write(".github/workflows/a.yaml",
                   'jobs:\n  t:\n    steps:\n      - {run: "echo uses: x"}\n')
        self.assertEqual(policy.check_actions(self.root), [])

    def test_uses_in_a_flow_step_is_checked(self):
        self.write(".github/actions/a/action.yml")
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  t:\n    steps: [{uses: ./.github/actions/a}]\n")
        self.assertEqual(policy.check_actions(self.root), [])
        for workflow, part in (
            ("jobs:\n  t:\n    steps: [{uses: ./.github/actions/gone}]\n",
             "there is no action ./.github/actions/gone"),
            ("jobs:\n  t:\n    steps:\n      - {uses: actions/checkout@v7}\n",
             "not pinned to a full commit hash"),
        ):
            with self.subTest(workflow=workflow):
                self.write(".github/workflows/a.yaml", workflow)
                self.fails(policy.check_actions, part)

    def test_a_flow_uses_in_a_block_scalar_is_only_text(self):
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  t:\n    steps:\n"
                   "      - run: |\n"
                   "          printf '%s\\n' 'steps: [{uses: example}]'\n")
        self.assertEqual(policy.check_actions(self.root), [])

    def test_indentless_and_quoted_steps_are_steps(self):
        self.write(".github/actions/a/action.yml")
        for workflow in (
            "jobs:\n  t:\n    steps:\n    - uses: ./.github/actions/a\n",
            "jobs:\n  t:\n    \"steps\":\n    - uses: ./.github/actions/a\n",
            "jobs:\n  t:\n    'steps':\n      - uses: ./.github/actions/a\n",
            "jobs:\n  t:\n    steps:\n    - name: x\n      uses: ./.github/actions/a\n",
        ):
            with self.subTest(workflow=workflow):
                self.write(".github/workflows/a.yaml", workflow)
                self.assertEqual(policy.check_actions(self.root), [])

    def test_anchor_and_explicit_key_in_a_step_are_actions(self):
        for step in ("      - &a uses: actions/checkout@v4\n",
                     "      - ? uses\n        : actions/checkout@v4\n"):
            with self.subTest(step):
                self.write(".github/workflows/a.yaml", "jobs:\n  t:\n    steps:\n" + step)
                self.fails(policy.check_actions, "not pinned to a full commit hash")

    def test_anchor_and_explicit_key_on_a_job_are_reusable_workflows(self):
        for line in ("    &a uses: org/repo/.github/workflows/x.yml@v1\n",
                     "    ? uses\n    : org/repo/.github/workflows/x.yml@v1\n"):
            with self.subTest(line):
                self.write(".github/workflows/a.yaml", "jobs:\n  call:\n" + line)
                self.fails(policy.check_actions, "not a reusable workflow")

    def test_anchor_on_a_local_action_is_checked(self):
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  t:\n    steps:\n      - &b uses: ./.github/actions/gone\n")
        self.fails(policy.check_actions, "there is no action ./.github/actions/gone")

    def test_uses_outside_a_step_or_job_is_not_an_action(self):
        for body in (
            "    strategy:\n      matrix:\n        uses: [actions/checkout@v4]\n",
            "    steps:\n      - uses: ./.github/actions/a\n        with:\n          uses: hello\n",
            "    env:\n      uses: hello\n    steps:\n      - run: echo hi\n",
            "    outputs:\n      uses: x\n    steps:\n      - run: echo hi\n",
            "    steps:\n      - run: |\n          uses: ./.github/actions/gone\n",
            "    steps:\n      - run: >\n          echo hi\n          uses: ./.github/actions/gone\n",
        ):
            with self.subTest(body):
                self.write(".github/actions/a/action.yml")
                self.write(".github/workflows/a.yaml", "jobs:\n  t:\n" + body)
                self.assertEqual(policy.check_actions(self.root), [])

    def test_flow_uses_in_with_is_not_an_action(self):
        self.write(".github/actions/a/action.yml")
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  t:\n    steps:\n      - uses: ./.github/actions/a\n"
                   "        with: { uses: hello }\n")
        self.assertEqual(policy.check_actions(self.root), [])

    def test_pin_grammar_is_type_aware(self):
        for action, ok in (
            (f"actions/checkout@{HASH}", True),
            (f"actions/checkout@sha256:{'a' * 64}", False),
            (f"docker://alpine@{HASH}", False),
            (f"docker://alpine@sha256:{'b' * 64}", True),
        ):
            with self.subTest(action):
                self.write(".github/workflows/a.yaml",
                           f"jobs:\n  t:\n    steps:\n      - uses: {action}\n")
                self.assertEqual(policy.check_actions(self.root) == [], ok)

    def test_lowercase_dockerfile_is_a_local_action(self):
        self.write(".github/actions/lower/dockerfile")
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  t:\n    steps:\n      - uses: ./.github/actions/lower\n")
        self.assertEqual(policy.check_actions(self.root), [])

    def test_a_local_workflow_must_be_direct_and_callable(self):
        self.write(".github/workflows/callable.yml", "on: workflow_call\n")
        self.write(".github/workflows/not-callable.yml", "on: push\n")
        self.write(".github/workflows/sub/callable.yml", "on: workflow_call\n")
        self.write(".github/actions/not-a-workflow.yml", "on: workflow_call\n")
        for target in ("not-callable.yml", "sub/callable.yml", "../actions/not-a-workflow.yml"):
            with self.subTest(target=target):
                self.write(".github/workflows/a.yaml",
                           f"jobs:\n  call:\n    uses: ./.github/workflows/{target}\n")
                self.fails(policy.check_actions, "there is no reusable workflow")
        self.write(".github/workflows/a.yaml",
                   "jobs:\n  call:\n    uses: ./.github/workflows/callable.yml\n")
        self.assertEqual(policy.check_actions(self.root), [])

    def test_workflow_call_in_a_flow_sequence_is_valid(self):
        self.assert_reusable("on: [push, workflow_call]\n")

    def test_workflow_call_in_a_block_sequence_is_valid(self):
        self.assert_reusable("on:\n  - push\n  - workflow_call\n")

    def test_workflow_call_in_an_indentless_block_sequence_is_valid(self):
        self.assert_reusable("on:\n- workflow_call\n")

    def test_workflow_call_in_a_multiline_flow_sequence_is_valid(self):
        self.assert_reusable("on: [\n  push,\n  workflow_call,\n]\n")

    def test_workflow_call_in_a_multiline_flow_mapping_is_valid(self):
        self.assert_reusable("on: {\n  push: {},\n  workflow_call: {},\n}\n")

    def test_a_hash_inside_a_quoted_description_is_not_a_comment(self):
        self.assert_reusable(
            "on: {workflow_call: {inputs: {label: {type: string, description: 'Issue #123'}}}}\n"
            "jobs:\n  t:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo hello\n")

    def test_an_apostrophe_inside_a_description_is_not_a_quote(self):
        self.assert_reusable(
            "on: {workflow_call: {inputs: {label: {type: string, description: Runner's label}}}}\n"
            "jobs:\n  t:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo hello\n")

    def test_an_escaped_apostrophe_does_not_hide_a_trigger(self):
        self.assert_reusable(
            "on: {workflow_dispatch: {inputs: {label: {description: 'Parser''s expected delimiter is \"[\"'}}}, "
            "workflow_call: {}}\n"
            "jobs:\n  t:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo hello\n")

    def test_workflow_call_inside_a_filter_is_not_a_trigger(self):
        for workflow in (
            "on: {\n  push: {branches: [workflow_call]},\n}\n",
            "on:\n  push:\n    branches:\n      - workflow_call\n",
        ):
            with self.subTest(workflow=workflow):
                self.write(".github/workflows/shared.yml", workflow)
                self.write(".github/workflows/a.yaml",
                           "jobs:\n  call:\n    uses: ./.github/workflows/shared.yml\n")
                self.fails(policy.check_actions, "there is no reusable workflow")

    def test_workflow_call_in_a_block_mapping_is_valid(self):
        self.assert_reusable("on:\n  push:\n  workflow_call:\n")

    def test_a_local_workflow_file_is_not_a_step_action(self):
        self.write(".github/workflows/shared.yml", "on: workflow_call\n")
        self.write(".github/workflows/a.yaml",
                   "steps:\n  - uses: ./.github/workflows/shared.yml\n")
        self.fails(policy.check_actions, "there is no action ./.github/workflows/shared.yml")




if __name__ == "__main__":
    unittest.main()
