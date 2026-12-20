#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Unit tests for rn_measure.py and the benchmark manifest (ADR-0011)."""

import json
import os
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
