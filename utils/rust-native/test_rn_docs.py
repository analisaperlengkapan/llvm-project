#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Unit tests for rn_docs.py, on a small repository. That the documents of this
one are right is for `rn_docs.py --check`, which `cargo xtask ci` runs, too."""

import json
import subprocess
import tempfile
import unittest
from pathlib import Path

import rn_docs

XTASK = '''\
const USAGE: &str = "\\
usage: cargo xtask <command> [args]

  ci              everything
  lit [args]      the tests
  fuzz <target>   random input
                  hidden   is no command
";
fn main() {
    let result = match command.to_str().unwrap_or("") {
        "ci" => ci(),
        "lit" => lit(&rest),
        "fuzz" => fuzz(&rest),
        "help" | "-h" | "--help" => {}
        other => Err(other),
    };
    match result {
        "other" => {}
    }
}
'''
RULESET = {"rules": [{"type": "deletion"}, {"type": "required_status_checks", "parameters": {
    "required_status_checks": [{"context": "gate"}, {"context": "tests"}]}}]}
TESTS = """\
jobs:
  tests:
    steps:
      # cargo xtask scale is not run.
      - run: python3 utils/rust-native/rn_changed.py >> "$GITHUB_OUTPUT"
      - run: python3 utils/rust-native/gen.py --check
      - run: |
          cargo xtask lit --check 2>&1
          cargo xtask fuzz all --seconds "$S"
          cargo xtask lit --check
"""
STATUS = "| File | Producer |\n| --- | --- |\n| `a.json`, `perf-baseline.md` | `cargo xtask lit` |\n"


class Docs(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        subprocess.run(["git", "init", "-q", self.root], check=True)
        self.write("AGENTS.md", "Run `cargo xtask ci`, see [the tests](docs/rust-native/TESTING.md#x).\n")
        self.write("llvm-rs/xtask/src/main.rs", XTASK)
        self.write("utils/rust-native/rulesets/rust-native.json", json.dumps(RULESET))
        self.write("utils/rust-native/gen.py", "")
        self.write(".github/workflows/rn-ci.yml", "jobs:\n  gate:\n    steps:\n      - run: cargo xtask ci\n")
        self.write(".github/workflows/rn-tests.yml", TESTS)
        self.write("docs/rust-native/status/README.md", STATUS)
        self.write("docs/rust-native/status/a.json", "{}")
        self.write("docs/rust-native/adr/0001-one.md", "# 0001: One\n\n- Status: Accepted\n")
        for path, name, _ in rn_docs.GENERATED:
            self.write(path, f"before\n<!-- BEGIN GENERATED: {name} -->\n\n<!-- END GENERATED: {name} -->\nafter\n")
        rn_docs.update(self.root)

    def write(self, path: str, text: str):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text)

    def fails(self, *parts: str):
        """There is one failure, with these parts."""
        failures = rn_docs.check(self.root)
        self.assertEqual(len(failures), 1, failures)
        for part in parts:
            self.assertIn(part, failures[0])

    def test_right_documents_pass(self):
        self.assertEqual(rn_docs.check(self.root), [])

    def test_a_broken_ruleset_is_a_docs_error(self):
        for text in ("{", "{}", '{"rules": [{"type": "required_status_checks"}]}'):
            with self.subTest(text=text):
                self.setUp()
                self.write("utils/rust-native/rulesets/rust-native.json", text)
                with self.assertRaisesRegex(rn_docs.DocsError, "rust-native.json"):
                    rn_docs.check(self.root)

    def test_the_tables(self):
        self.assertEqual((self.root / "docs/rust-native/TESTING.md").read_text(), """\
before
<!-- BEGIN GENERATED: required-checks -->
| Required check | Workflow | Runs |
| --- | --- | --- |
| `gate` | `rn-ci.yml` | `cargo xtask ci` |
| `tests` | `rn-tests.yml` | `python3 utils/rust-native/gen.py --check`, `cargo xtask lit --check`, `cargo xtask fuzz` |
<!-- END GENERATED: required-checks -->
after
""")
        self.assertIn("\n| [0001](0001-one.md) | One | Accepted |\n",
                      (self.root / "docs/rust-native/adr/README.md").read_text())

    def test_a_new_adr_makes_the_index_old(self):
        self.write("docs/rust-native/adr/0002-two.md", "# 0002: Two\n\n- Status: Proposed\n")
        self.fails("adr/README.md", "adr-index is out of date")
        rn_docs.update(self.root)
        self.assertEqual(rn_docs.check(self.root), [])

    def test_a_gate_that_a_workflow_no_longer_runs_makes_the_table_old(self):
        self.write(".github/workflows/rn-tests.yml", TESTS.replace("gen.py --check", "gen.py"))
        self.fails("TESTING.md", "required-checks is out of date")

    def test_what_no_table_can_be_made_from(self):
        for path, text in (("docs/rust-native/adr/0001-one.md", "# 0002: One\n\n- Status: Accepted\n"),
                           ("docs/rust-native/adr/0001-one.md", "# 0001: One\n"),
                           ("docs/rust-native/adr/README.md", "no block\n"),
                           (".github/workflows/rn-ci.yml", "jobs:\n  other:\n"),
                           (".github/workflows/rn-ci.yml", "jobs:\n  gate:\n    steps: []\n"),
                           ("llvm-rs/xtask/src/main.rs", "fn main() {}\n")):
            with self.subTest(path, text=text):
                self.setUp()
                self.write(path, text)
                with self.assertRaises(rn_docs.DocsError):
                    rn_docs.check(self.root)

    def test_links(self):
        self.write("docs/rust-native/a.md", "[a](b.md) [b](TESTING.md) [c](https://x.org/y) [d](#e) [f](../../AGENTS.md)\n"
                                            "`[g](h.md)`\n```\n[i](j.md)\n```\n")
        self.fails("docs/rust-native/a.md", "b.md leads nowhere")

    def test_links_with_parentheses_and_titles(self):
        self.write("docs/rust-native/a(b).md", "")
        self.write("docs/rust-native/c.md", '[a](a(b).md) [b](a(c).md) [c](TESTING.md "title") ([d](a(b).md))')
        self.fails("docs/rust-native/c.md", "a(c).md leads nowhere")
        self.write("docs/rust-native/c.md", '[c](gone.md "title")')
        self.fails("docs/rust-native/c.md", "gone.md leads nowhere")

    def test_footnotes_and_unrendered_html_are_not_links(self):
        self.write("docs/rust-native/x.md", "[^note]: See the appendix.\n")
        self.assertEqual(rn_docs.check_links(self.root, {"docs/rust-native/x.md": (self.root / "docs/rust-native/x.md").read_text()}), [])
        for text in ("~~~html\n<img src=\"example.png\">\n~~~\n",
                     "<!-- <img src=\"example.png\"> -->\n",
                     "    <img src=\"example.png\">\n"):
            with self.subTest(text):
                self.assertEqual(rn_docs.check_links(self.root, {"docs/rust-native/x.md": text}), [])
        self.write("docs/rust-native/x.md", "[^note]: [x](./gone.md)\n")
        failures = rn_docs.check_links(self.root, {"docs/rust-native/x.md": (self.root / "docs/rust-native/x.md").read_text()})
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("gone.md leads nowhere", failures[0])

    def test_indented_code_and_container_continuations(self):
        path = "docs/rust-native/x.md"
        for text in ("    [x](./gone.md)\n",
                     "    - [x](./gone.md)\n",
                     "An example:\n\n    [x](./gone.md)\n",
                     "- Example:\n\n      [x](./gone.md)\n",
                     "10. Example:\n\n        [x](./gone.md)\n",
                     "   - Example:\n\n    [x](./gone.md)\n"):
            with self.subTest(text=text):
                self.assertEqual(rn_docs.check_links(self.root, {path: text}), [])
        for text in ("1. References\n    - [Guide](./gone.md)\n",
                     "10. Example:\n    [Guide](./gone.md)\n",
                     "[^1]: Footnote.\n    continuation [x](./gone.md)\n"):
            with self.subTest(text=text):
                failures = rn_docs.check_links(self.root, {path: text})
                self.assertEqual(len(failures), 1, failures)
                self.assertIn("gone.md leads nowhere", failures[0])

    def test_nested_markers_are_relative_to_the_container(self):
        path = "docs/rust-native/x.md"
        text = "1. Outer\n    - Nested\n\n        [Guide](./missing.md)\n"
        failures = rn_docs.check_links(self.root, {path: text})
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("missing.md leads nowhere", failures[0])
        text = "1. Outer\n    - Nested\n\n          [Guide](./missing.md)\n"
        self.assertEqual(rn_docs.check_links(self.root, {path: text}), [])

    def test_tabs_use_visual_columns(self):
        path = "docs/rust-native/x.md"
        self.assertEqual(rn_docs.check_links(
            self.root, {path: "\t[Guide](./missing.md)\n"}), [])
        failures = rn_docs.check_links(
            self.root, {path: "-\tExample\n\n      [Guide](./missing.md)\n"})
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("missing.md leads nowhere", failures[0])

    def test_indented_code_after_a_heading(self):
        path = "docs/rust-native/x.md"
        self.assertEqual(rn_docs.check_links(
            self.root, {path: "# Example\n    [Guide](./missing.md)\n"}), [])
        failures = rn_docs.check_links(
            self.root, {path: "Paragraph\n    [Guide](./missing.md)\n"})
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("missing.md leads nowhere", failures[0])

    def test_a_heading_closes_an_under_indented_list(self):
        path = "docs/rust-native/x.md"
        text = "- Intro\n# Example\n\n    [Guide](./missing.md)\n"
        self.assertEqual(rn_docs.check_links(self.root, {path: text}), [])

    def test_wide_marker_padding_starts_code_on_the_marker_line(self):
        path = "docs/rust-native/x.md"
        text = "10.     [Code](./placeholder.md)\n\n    [Guide](./missing.md)\n"
        failures = rn_docs.check_links(self.root, {path: text})
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("missing.md leads nowhere", failures[0])
        self.assertNotIn("placeholder.md", failures[0])

    def test_wrapped_reference_definition(self):
        self.write("docs/rust-native/exists.md", "")
        self.write("docs/rust-native/x.md", "[x][g]\n\n[g]:\n  ./exists.md\n")
        self.assertEqual(rn_docs.check_links(self.root, {"docs/rust-native/x.md": (self.root / "docs/rust-native/x.md").read_text()}), [])
        self.write("docs/rust-native/x.md", "[x][g]\n\n[g]:\n  ./missing.md\n")
        failures = rn_docs.check_links(self.root, {"docs/rust-native/x.md": (self.root / "docs/rust-native/x.md").read_text()})
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("missing.md leads nowhere", failures[0])

    def test_reference_links_and_html(self):
        self.write("docs/rust-native/a b.md", "")
        cases = (
            ("[x][l]\n\n[l]: ./gone.md\n", "gone.md leads nowhere"),
            ("![x][l]\n\n[l]: ./gone.png\n", "gone.png leads nowhere"),
            ('<a href="./gone.md">x</a>\n', "gone.md leads nowhere"),
            ('<img src="./gone.png">\n', "gone.png leads nowhere"),
        )
        for text, part in cases:
            with self.subTest(text):
                failures = rn_docs.check_links(self.root, {"docs/rust-native/x.md": text})
                self.assertEqual(len(failures), 1, failures)
                self.assertIn(part, failures[0])

    def test_uri_normalization_and_root_containment(self):
        self.write("docs/rust-native/a b.md", "")
        self.write("docs/rust-native/exists.md", "")
        for text in ("[x](HTTPS://example.com)\n", "[x](MAILTO:a@b.c)\n",
                     "[x](./a%20b.md)\n", "[x](./exists.md?x#y)\n", "[x](//example.com/x)\n"):
            with self.subTest(text):
                self.assertEqual(rn_docs.check_links(self.root, {"docs/rust-native/x.md": text}), [])
        failures = rn_docs.check_links(self.root, {"docs/rust-native/x.md": "[x](../../../secret)\n"})
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("leaves the repository", failures[0])

    def test_links_wrapped_before_the_destination_or_title(self):
        self.write("docs/rust-native/a.md", "")
        self.write("docs/rust-native/c.md", '[a](\n  a.md) [b](a.md\n  "title")')
        self.assertEqual(rn_docs.check_links(self.root, rn_docs.documents(self.root)), [])
        self.write("docs/rust-native/c.md", '[a](\n  gone.md)')
        self.fails("docs/rust-native/c.md", "gone.md leads nowhere")
        self.write("docs/rust-native/c.md", '[a](missing.md\n  "title")')
        self.fails("docs/rust-native/c.md", "missing.md leads nowhere")

    def test_links_with_nested_parentheses(self):
        self.write("docs/rust-native/a(b(c)).md", "")
        self.write("docs/rust-native/c.md",
                   '[a](a(b(c)).md) [b](a(b(c)).gone.md) [c](<a(b(c)).md> "title")')
        self.fails("docs/rust-native/c.md", "a(b(c)).gone.md leads nowhere")
        self.write("docs/rust-native/c.md",
                   '[a](a(b(c)).md) [c](<a(b(c)).md> "title")')
        self.assertEqual(rn_docs.check_links(self.root, rn_docs.documents(self.root)), [])

    def test_links_with_angle_brackets_and_markdown_escapes(self):
        self.write("docs/rust-native/a(b).md", "")
        self.write("docs/rust-native/c.md",
                   '[a](<TESTING.md> "guide") [b](a\\(b\\).md) [c](<a(b).md>)')
        self.assertEqual(rn_docs.check_links(self.root, rn_docs.documents(self.root)), [])

    def test_links_from_the_root_of_the_repository(self):
        self.write("docs/rust-native/a.md", "[a](/AGENTS.md) [b](/docs/rust-native/a.md#b) [c](//x.org/y) [d](/etc/passwd)\n")
        self.fails("docs/rust-native/a.md", "/etc/passwd leads nowhere")

    def test_commands_and_scripts(self):
        self.write(".claude/skills/a/SKILL.md", "`cargo xtask lit --check`, `cargo xtask help`, `cargo xtask <command>`")
        self.assertEqual(rn_docs.check(self.root), [])
        self.write(".claude/skills/a/SKILL.md", "`cargo xtask scope`")
        self.fails("SKILL.md", "`cargo xtask scope`")
        self.write(".claude/skills/a/SKILL.md", "utils/rust-native/gen.py and utils/rust-native/gone.sh")
        self.fails("SKILL.md", "utils/rust-native/gone.sh")

    def test_a_command_without_help(self):
        self.write("llvm-rs/xtask/src/main.rs", XTASK.replace('"ci" =>', '"ci" => ci(),\n        "hidden" =>'))
        self.fails("USAGE", "hidden")

    def test_generated_backlog_commands_are_not_project_commands(self):
        self.assertEqual(rn_docs.check_commands(
            self.root, {"docs/rust-native/status/upstream-backlog.md":
                        "| `abc` | 2026-01-01 | fix `cargo xtask gone` |\n"}), [])

    def test_status_files_and_their_list_are_the_same(self):
        self.write("docs/rust-native/status/b.md", "")
        self.fails("status/README.md", "b.md")
        (self.root / "docs/rust-native/status/b.md").unlink()
        (self.root / "docs/rust-native/status/a.json").unlink()
        self.fails("status/README.md", "lists a.json")


if __name__ == "__main__":
    unittest.main()
