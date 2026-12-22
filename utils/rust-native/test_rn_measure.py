#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Unit tests for rn_measure.py and the benchmark manifest (ADR-0011)."""

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import rn_measure as m


class Measure(unittest.TestCase):
    def test_spread_is_relative_to_the_minimum(self):
        self.assertEqual(m.spread([100, 100, 100]), 0.0)
        self.assertAlmostEqual(m.spread([100, 101, 100.5]), 0.01)

    def test_the_bootstrap_interval_is_reproducible_and_contains_the_ratio(self):
        cpp = [100.0 + (k % 7) for k in range(31)]
        rust = [50.0 + (k % 5) for k in range(31)]
        first = m.median_ratio_ci(cpp, rust, seed=1)
        self.assertEqual(first, m.median_ratio_ci(cpp, rust, seed=1))
        point, low, high = first
        self.assertLessEqual(low, point)
        self.assertLessEqual(point, high)

    def test_only_the_module_id_line_is_dropped(self):
        a = "; ModuleID = 'a.bc'\nsource_filename = \"x\"\n"
        b = "; ModuleID = 'b.bc'\nsource_filename = \"x\"\n"
        self.assertEqual(m.normalized_ir(a), m.normalized_ir(b))
        self.assertNotEqual(m.normalized_ir(a), m.normalized_ir(a.replace("x", "y")))

    def test_text_bytes_rejects_a_non_elf_file(self):
        with tempfile.NamedTemporaryFile() as file:
            file.write(b"not an ELF file at all")
            file.flush()
            with self.assertRaises(m.MeasurementError):
                m.text_bytes(Path(file.name))

    def test_an_unknown_input_is_an_error(self):
        with tempfile.TemporaryDirectory() as out:
            with self.assertRaises(m.MeasurementError):
                m.materialize(["no-such-input"], Path(out))


def touch(pages: int, then: str = "") -> list[str]:
    """A program whose resident set grows by exactly `pages` pages."""
    return [sys.executable, "-I", "-S", "-c",
            f"import mmap\nm = mmap.mmap(-1, {pages} * 4096)\n"
            f"for i in range({pages}): m[i * 4096] = 1\n{then}"]


class PeakRss(unittest.TestCase):
    def test_a_few_pages_more_are_seen(self):
        # `ru_maxrss` moves in steps of 128 KiB or more; 12 pages are 48 KiB.
        # The interpreter's own pages may differ by a few between two runs.
        peaks = [m.peak_rss_kib(touch(pages)) for pages in (2000, 2012, 2024, 2036)]
        for before, after in zip(peaks, peaks[1:]):
            self.assertAlmostEqual(after - before, 48, delta=32, msg=str(peaks))
        self.assertAlmostEqual(peaks[-1] - peaks[0], 144, delta=32, msg=str(peaks))

    def test_memory_freed_before_the_exit_is_counted(self):
        kept, freed = m.peak_rss_kib(touch(4000)), m.peak_rss_kib(touch(4000, "m.close()"))
        self.assertAlmostEqual(kept, freed, delta=64)

    def test_the_programs_that_start_the_tool_are_not_counted(self):
        # taskset and setarch run first, in the same process; the interpreter
        # that forks it holds far more than /bin/true ever does.
        self.assertLess(m.peak_rss_kib(["true"]), 4096)

    def test_a_failing_tool_is_an_error_with_its_message(self):
        with self.assertRaisesRegex(m.MeasurementError, "exit 3.*\n.*bad"):
            m.peak_rss_kib(["sh", "-c", "echo bad >&2; exit 3"])
        with self.assertRaisesRegex(m.MeasurementError, "exit -11"):
            m.peak_rss_kib(["sh", "-c", "kill -SEGV $$"])

    def test_the_tracer_keeps_its_own_cpus(self):
        before = os.sched_getaffinity(0)
        m.peak_rss_kib(["true"])
        self.assertEqual(os.sched_getaffinity(0), before)


class Tmpfs(unittest.TestCase):
    """Peak RSS needs the tools' copies on a tmpfs; anything else is an error."""

    MOUNTS = [(Path("/"), "ext4"), (Path("/dev/shm"), "tmpfs"), (Path("/data"), "xfs"),
              (Path("/data/ram"), "tmpfs")]

    def root(self, directory: str | None) -> Path:
        environment = {} if directory is None else {"RN_MEASURE_TMPFS": directory}
        with (
            mock.patch.object(m, "mount_table", return_value=self.MOUNTS),
            mock.patch.dict(os.environ, environment, clear=False),
            mock.patch.object(os, "access", return_value=True),
        ):
            if directory is None:
                os.environ.pop("RN_MEASURE_TMPFS", None)
            return m.tmpfs_root()

    def test_dev_shm_is_the_default(self):
        self.assertEqual(self.root(None), Path("/dev/shm"))

    def test_a_directory_inside_a_tmpfs_is_accepted(self):
        self.assertEqual(self.root("/data/ram/work"), Path("/data/ram/work"))

    def test_a_disk_directory_is_an_error_not_a_fallback(self):
        for directory in ["/tmp", "/data", "/data/ramdisk"]:
            with self.assertRaises(m.MeasurementError, msg=directory):
                self.root(directory)


class Manifest(unittest.TestCase):
    def test_entries_are_complete_and_unique(self):
        entries = json.loads(m.MANIFEST.read_text())["inputs"]
        names = [entry["name"] for entry in entries]
        self.assertEqual(len(names), len(set(names)))
        for entry in entries:
            for key in ("name", "about", "generate"):
                self.assertIn(key, entry, entry.get("name"))
            self.assertIn("{out}", entry["generate"], entry["name"])
        self.assertEqual([entry["name"] for entry in entries if entry.get("adr_0007_gate")], ["mixed-1000"])
        self.assertTrue(any(entry.get("guard") for entry in entries))

    def test_the_rustc_input_names_no_machine_path(self):
        entry = next(e for e in json.loads(m.MANIFEST.read_text())["inputs"] if e.get("requires_rustc"))
        command = " ".join(entry["generate"])
        self.assertIn("{src}=/bench-inputs", command)
        self.assertIn("{scratch}=/bench-scratch", command)


if __name__ == "__main__":
    unittest.main()
