#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Tests for rn_typed_bitcode.py: it still writes the committed fixtures.

Run by `cargo xtask ci`, or directly:
    python3 -m unittest discover -s utils/rust-native -p 'test_*.py'
"""

import unittest
from pathlib import Path

import rn_typed_bitcode

FIXTURES = Path(__file__).resolve().parents[2] / "llvm-rs/crates/bitcode/tests/fixtures"


class TypedBitcode(unittest.TestCase):
    def test_writes_the_committed_fixtures(self):
        for variant, build in rn_typed_bitcode.FIXTURES.items():
            with self.subTest(variant=variant):
                expected = (FIXTURES / f"typed_pointer_{variant}.bc").read_bytes()
                self.assertEqual(build(), expected)


if __name__ == "__main__":
    unittest.main()
