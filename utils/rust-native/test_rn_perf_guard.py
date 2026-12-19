# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Tests for rn_perf_guard.py's parsing and its 1% rule."""

import unittest

import rn_perf_guard


class PerfGuardTest(unittest.TestCase):
    def test_reads_the_heap_peak_from_dhat(self):
        report = (
            "==1== Total:     19,227,108 bytes in 59,018 blocks\n"
            "==1== At t-gmax: 4,804,711 bytes in 21,958 blocks\n"
            "==1== At t-end:  0 bytes in 0 blocks\n"
        )
        self.assertEqual(rn_perf_guard.parse_heap_peak(report), 4_804_711)
        self.assertIsNone(rn_perf_guard.parse_heap_peak("==1== Total: 1 bytes\n"))

    def test_fails_only_beyond_the_tolerance(self):
        self.assertFalse(rn_perf_guard.is_regression(1000, 1010, 0.01, True))
        self.assertTrue(rn_perf_guard.is_regression(1000, 1011, 0.01, True))
        self.assertFalse(rn_perf_guard.is_regression(1000, 900, 0.01, True))

    def test_peak_rss_never_fails(self):
        self.assertFalse(rn_perf_guard.is_regression(1000, 1100, 0.01, False))

    def test_default_tolerance_is_one_percent(self):
        import argparse
        import sys
        from unittest import mock

        captured = {}

        def stop(self, args=None, namespace=None):
            captured["tolerance"] = self.get_default("tolerance")
            raise SystemExit(0)

        with mock.patch.object(argparse.ArgumentParser, "parse_args", stop), \
                mock.patch.object(sys, "argv", ["rn_perf_guard.py"]):
            with self.assertRaises(SystemExit):
                rn_perf_guard.main()
        self.assertEqual(captured["tolerance"], 0.01)


if __name__ == "__main__":
    unittest.main()
