#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Tests for the ADR-0010 divergence check of audit_tree.py.

Run by `cargo xtask ci`, or directly:
    python3 -m unittest discover -s utils/rust-native -p 'test_*.py'
"""

import tempfile
import unittest
from pathlib import Path

from audit_tree import check_divergences, read_sources, test_module_spans, unclassified

REGISTRY = """# Observable divergences

## D-0001: an open entry

text

## Closed

### D-0009: a closed entry
"""

IMPLEMENTATION = """fn fold() {
    // divergence D-0001
}
"""

INLINE_TEST = """#[cfg(test)]
fn helper() {}

fn fold() {}

#[cfg(test)]
mod tests {
    // divergence D-0001
}
"""


class CheckDivergences(unittest.TestCase):
    def check(self, sources):
        failures, open_entries = check_divergences(REGISTRY, sources)
        self.assertEqual(open_entries, 1)
        return failures

    def test_an_implementation_citation_is_not_a_test(self):
        failures = self.check({"llvm-rs/crates/ir/src/module.rs": IMPLEMENTATION})
        self.assertEqual(len(failures), 1)
        self.assertIn("D-0001", failures[0])
        self.assertIn("cited by no test", failures[0])

    def test_a_cfg_test_helper_does_not_start_the_test_module(self):
        source = "#[cfg(test)]\nfn helper() {}\n\nfn fold() {\n    // divergence D-0001\n}\n"
        failures = self.check({"llvm-rs/crates/ir/src/parser.rs": source})
        self.assertEqual(len(failures), 1)

    def test_an_inline_test_module_counts(self):
        self.assertEqual(self.check({"llvm-rs/crates/ir/src/parser.rs": INLINE_TEST}), [])

    def test_a_tests_directory_counts(self):
        self.assertEqual(self.check({"llvm-rs/crates/ir/tests/roundtrip.rs": IMPLEMENTATION}), [])

    def test_an_ir_corpus_file_is_checked_but_is_not_evidence(self):
        # The differential suite runs Rust only on fixtures the oracle
        # accepts, so a reproduction of an oracle crash there tests nothing.
        source = "; divergence D-0001\ndefine void @f() {\n  ret void\n}\n"
        failures = self.check({"llvm-rs/tests/corpus/fold.ll": source})
        self.assertEqual(len(failures), 1)
        self.assertIn("cited by no test", failures[0])

    def test_a_fuzz_regression_is_not_evidence(self):
        # The replay only checks that nothing panics, not Rust's result.
        failures = self.check({"llvm-rs/fuzz/regressions/assemble/fold.rs": IMPLEMENTATION})
        self.assertEqual(len(failures), 1)

    def test_implementation_after_a_test_module_is_not_a_test(self):
        source = INLINE_TEST.replace("    // divergence D-0001\n", "") + (
            "\npub fn after() {\n    // divergence D-0001\n}\n")
        failures = self.check({"llvm-rs/crates/ir/src/function.rs": source})
        self.assertEqual(len(failures), 1)
        self.assertIn("cited by no test", failures[0])

    def test_an_unknown_id_in_an_ir_file_fails(self):
        sources = {
            "llvm-rs/crates/ir/tests/roundtrip.rs": "// divergence D-0001\n",
            "llvm-rs/tests/corpus/fold.ll": "; divergence D-0001\n; divergence D-0002\n",
        }
        failures = self.check(sources)
        self.assertEqual(failures, [
            "divergence D-0002 cited in llvm-rs/tests/corpus/fold.ll has no entry in "
            "docs/rust-native/divergences.md",
        ])

    def test_closed_entries_may_stay_cited_and_need_no_test(self):
        sources = {
            "llvm-rs/crates/ir/tests/roundtrip.rs": "// divergence D-0001\n// divergence D-0009\n",
        }
        self.assertEqual(self.check(sources), [])


class TestModuleSpans(unittest.TestCase):
    def test_braces_in_comments_strings_and_chars_do_not_end_the_module(self):
        source = """fn a() {}

#[cfg(test)]
mod tests {
    // } a brace in a comment
    /* and } in /* a nested */ block comment */
    const S: &str = "} in a string \\" still";
    const R: &str = r#"} in a "raw" string"#;
    const C: char = '}';
    const E: char = '\\'';
    fn f<'a>(x: &'a str) -> &'a str { x }
}

pub fn after() {}
"""
        [(start, end)] = test_module_spans(source)
        self.assertEqual(source[start:].split("\n", 1)[0], "#[cfg(test)]")
        self.assertEqual(source[end:], "\n\npub fn after() {}\n")


class Unclassified(unittest.TestCase):
    PRUNE, ORACLE = ["clang", "utils/bazel"], ["llvm", "utils/docs"]

    def check(self, *upstream: str, tracked: tuple = (), prune: tuple = ()) -> list[str]:
        return unclassified(set(upstream), set(tracked), [*self.PRUNE, *prune], self.ORACLE)

    def test_every_upstream_path_is_pruned_an_oracle_path_or_here(self):
        # That oracle paths are the same as upstream's is rule R1.
        self.assertEqual(self.check("clang/a", "utils/bazel/b", "llvm/c", "README.md", tracked=("README.md",)), [])

    def test_a_path_that_left_the_prune_list_but_did_not_come_back(self):
        self.assertEqual(self.check("mlir/lib/a", "mlir/lib/b", "clang-tools-extra/x"), [
            "upstream path neither here nor in prune-list.txt: clang-tools-extra/x",
            "upstream path neither here nor in prune-list.txt: mlir/lib"])

    def test_a_path_in_both_lists(self):
        self.assertEqual(self.check(prune=("llvm/test", "utils")), [
            "both pruned and an oracle path: llvm/test", "both pruned and an oracle path: utils/docs"])


class ReadSources(unittest.TestCase):
    def test_skips_deleted_files_and_other_formats(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "llvm-rs/tests").mkdir(parents=True)
            (root / "llvm-rs/tests/a.ll").write_text("; divergence D-0001\n")
            (root / "llvm-rs/tests/b.bc").write_bytes(b"BC\xc0\xde")
            sources = read_sources(root, [
                "llvm-rs/tests/a.ll",
                "llvm-rs/tests/b.bc",
                "llvm-rs/tests/deleted.rs",
                "docs/rust-native/divergences.md",
            ])
            self.assertEqual(list(sources), ["llvm-rs/tests/a.ll"])


if __name__ == "__main__":
    unittest.main()
