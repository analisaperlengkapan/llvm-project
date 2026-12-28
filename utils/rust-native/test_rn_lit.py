#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Unit tests for the ratchet of rn_lit.py, without lit or the oracle."""

import contextlib
import io
import unittest

import rn_lit


class RatchetTest(unittest.TestCase):
    def check(self, listed: dict, now: dict, synced: bool = False) -> tuple[int, str]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            status = rn_lit.compare(listed, now, synced)
        return status, output.getvalue()

    def test_the_same_results_pass(self):
        results = {"a": "PASS", "b": "FAIL", "c": "UNSUPPORTED", "d": "XFAIL"}
        self.assertEqual(self.check(results, results)[0], 0)

    def test_a_regression_fails_after_a_sync_too(self):
        for code in ("FAIL", "UNSUPPORTED", "UNRESOLVED", "TIMEOUT"):
            for synced in (False, True):
                status, output = self.check({"a": "PASS"}, {"a": code}, synced)
                self.assertEqual(status, 1, (code, synced))
                self.assertIn(f"REGRESSION a: PASS -> {code}", output)

    def test_a_passing_test_that_is_not_recorded_fails(self):
        status, output = self.check({"a": "FAIL"}, {"a": "PASS"})
        self.assertEqual(status, 1)
        self.assertIn("NEWLY-PASSING a: FAIL -> PASS", output)
        self.assertIn("--update", output)

    def test_after_a_sync_new_removed_and_fixed_tests_are_to_be_recorded(self):
        old = {"a": "FAIL", "gone": "PASS", "b": "PASS"}
        now = {"a": "PASS", "b": "PASS", "new": "FAIL"}
        self.assertEqual(self.check(old, now, True)[0], 0)
        self.assertEqual(self.check(old, now)[0], 1)
        for listed, results in [({"a": "PASS"}, {"a": "PASS", "new": "FAIL"}),
                                ({"a": "PASS", "gone": "FAIL"}, {"a": "PASS"})]:
            self.assertEqual(self.check(listed, results)[0], 1)

    def test_tests_that_vanish_in_numbers_are_a_broken_run(self):
        old = {f"t{n}": "PASS" for n in range(100)}
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaises(SystemExit) as caught:
                rn_lit.compare(old, {"t0": "PASS"}, True)
        self.assertIn("discovery is broken", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
