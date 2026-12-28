#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Unit tests for rn_measure.py and the benchmark manifest (ADR-0011)."""

import argparse
import contextlib
import io
import json
import os
import platform
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import rn_bench
import rn_measure as m
import rn_perf_guard


class Measure(unittest.TestCase):
    def test_spread_is_relative_to_the_minimum(self):
        self.assertEqual(m.spread([100, 100, 100]), 0.0)
        self.assertAlmostEqual(m.spread([100, 101, 100.5]), 0.01)
        with self.assertRaises(m.MeasurementError):
            m.spread([0, 5000])

    def test_a_tool_that_writes_much_to_stderr_does_not_hang(self):
        noisy = [sys.executable, "-I", "-S", "-c", "import sys; sys.stderr.write('x' * 200000)"]
        wall, _ = m.time_sample(noisy)
        self.assertGreater(wall, 0)
        with self.assertRaisesRegex(m.MeasurementError, "bad"):
            m.time_sample(["sh", "-c", "echo bad >&2; exit 1"])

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


def touch(pages: int, unmap: bool = False) -> bytes:
    """A program whose resident set grows by exactly `pages` pages: it maps
    them, writes to each, and unmaps them again if `unmap`.

    An x86-64 ELF file of one segment. An interpreter would do the same, but
    how many pages of its own file and libraries are resident depends on the
    page cache: under load that moved this test's numbers by up to 64 KiB.
    """
    size = struct.pack("<I", pages * 4096)
    code = b"".join([
        b"\xb8\x09\0\0\0\x31\xff\xbe", size,  # mmap(0, size,
        b"\xba\x03\0\0\0\x41\xba\x22\0\0\0",  # READ | WRITE, PRIVATE | ANONYMOUS,
        b"\x49\x83\xc8\xff\x45\x31\xc9\x0f\x05",  # -1, 0)
        b"\x48\x89\xc7\x48\x8d\x90", size,  # rdi = rax, rdx = rax + size
        b"\xc6\x00\x01\x48\x05\0\x10\0\0",  # do *rax = 1, rax += 4096
        b"\x48\x39\xd0\x72\xf2",  # while rax < rdx
        b"\xb8\x0b\0\0\0\xbe" + size + b"\x0f\x05" if unmap else b"",  # munmap(rdi, size)
        b"\xb8\xe7\0\0\0\x31\xff\x0f\x05",  # exit_group(0)
    ])
    base, headers = 0x400000, 64 + 56
    return (
        struct.pack("<16sHHIQQQIHHHHHH", b"\x7fELF\x02\x01\x01", 2, 62, 1, base + headers, 64, 0,
                    0, 64, 56, 1, 0, 0, 0)
        + struct.pack("<IIQQQQQQ", 1, 5, 0, base, base, headers + len(code), headers + len(code), 4096)
        + code
    )


class PeakRss(unittest.TestCase):
    def peak(self, program: bytes) -> int:
        with m.tool_directory("rn-test-") as directory:
            path = Path(directory) / "touch"
            path.write_bytes(program)
            path.chmod(0o755)
            return m.peak_rss_kib([str(path)])

    @unittest.skipUnless(platform.machine() == "x86_64", "runs x86-64 code")
    def test_a_few_pages_more_are_seen(self):
        # `ru_maxrss` moves in steps of 128 KiB or more; 12 pages are 48 KiB.
        peaks = [self.peak(touch(pages)) for pages in (2000, 2012, 2024, 2036)]
        self.assertEqual([peak - peaks[0] for peak in peaks], [0, 48, 96, 144], msg=str(peaks))

    @unittest.skipUnless(platform.machine() == "x86_64", "runs x86-64 code")
    def test_memory_freed_before_the_exit_is_counted(self):
        self.assertEqual(self.peak(touch(4000)), self.peak(touch(4000, unmap=True)))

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
        entries, training = m.load_manifest(), m.load_manifest("layout_training")
        names = [entry["name"] for entry in entries + training]
        self.assertEqual(len(names), len(set(names)))
        for entry in entries + training:
            for key in ("name", "about", "generate"):
                self.assertIn(key, entry, entry.get("name"))
            self.assertIn("{out}", entry["generate"], entry["name"])
        marked = lambda mark: [entry["name"] for entry in entries if entry.get(mark)]
        self.assertEqual(marked("adr_0007_gate"), ["mixed-1000"])
        # Dropping a mark drops a gate: it needs an ADR, and this test.
        self.assertEqual(marked("guard"), ["mixed-1000", "rustc-debug", "metadata-4000"])
        self.assertEqual(marked("rss_gate"), ["rustc-debug"])

    def test_the_rustc_inputs_name_no_machine_path(self):
        entries = [e for e in m.load_manifest() + m.load_manifest("layout_training") if e.get("requires_rustc")]
        self.assertEqual(len(entries), 3)
        for entry in entries:
            command = " ".join(entry["generate"])
            self.assertIn("{src}=/bench-inputs", command)
            self.assertIn("{scratch}=/bench-scratch", command)
            self.assertIn("{rust_src}=/rustc/{rustc_commit}", command)
            self.assertRegex(entry["sha256"], "^[0-9a-f]{64}$")

    def test_no_layout_is_trained_on_a_measured_program(self):
        # Functions ordered by an input that is then measured would flatter
        # the measurement (ADR-0011).
        sources = lambda kind: {e["generate"][-1] for e in m.load_manifest(kind) if e.get("requires_rustc")}
        self.assertTrue(sources("layout_training"))
        self.assertFalse(sources("layout_training") & sources("inputs"))

    def test_another_input_than_the_manifest_records_is_an_error(self):
        entry = {"name": "x", "about": "x", "sha256": "0" * 64,
                 "generate": ["python3", "-c", "open(r'{out}', 'w').write('; x')"]}
        with tempfile.TemporaryDirectory() as out, mock.patch.object(m, "load_manifest", return_value=[entry]):
            with self.assertRaisesRegex(m.MeasurementError, "has SHA-256"):
                m.materialize(["x"], Path(out))


class Guard(unittest.TestCase):
    """Exit status: 0 pass, 1 regression, 2 not a measurement."""

    INPUTS = {"a": {"rss_gate": True}, "b": {"rss_gate": False}}

    def run_guard(self, head: float = 1.0, noise: float = 0.0, inputs=None, extra=()) -> tuple[int, str]:
        """The guard on fake measurements: head costs `head` times base, and
        every second value is `noise` larger."""
        calls = []

        def measure(command) -> float:
            calls.append(command)
            value = 1_000_000 * (head if "/head/" in command[0] else 1.0)
            return value * (1 + noise) if len(calls) % 4 < 2 else value

        inputs = {name: {"path": Path(f"{name}.ll"), "bytes": 1, "sha256": "0" * 64, "about": name, **info}
                  for name, info in (self.INPUTS if inputs is None else inputs).items()}
        with (
            tempfile.TemporaryDirectory() as work,
            mock.patch.object(m, "aslr_off_prefix", return_value=("true",)),
            mock.patch.object(m, "materialize", return_value=inputs),
            mock.patch.object(m, "tool_directory", return_value=tempfile.TemporaryDirectory(dir=work)),
            mock.patch.object(m, "copy_tools", side_effect=lambda _, out, names: {n: out / n for n in names}),
            mock.patch.object(m, "sha256", return_value="0" * 64),
            mock.patch.object(m, "text_bytes", return_value=1),
            mock.patch.object(m, "run_checked", side_effect=lambda c: Path(c[-1]).write_text("same")),
            mock.patch.object(m, "instructions", side_effect=lambda _, command: measure(command)),
            mock.patch.object(m, "heap_peak_bytes", side_effect=lambda _, command: measure(command)),
            mock.patch.object(m, "peak_rss_kib", side_effect=measure),
            mock.patch.object(sys, "argv", ["rn_perf_guard.py", "--base-bin", "b", "--head-bin", "h",
                                            "--llvm-as", "x", *extra]),
            contextlib.redirect_stdout(io.StringIO()) as out,
            contextlib.redirect_stderr(out),
        ):
            return rn_perf_guard.main(), out.getvalue()

    def test_equal_tools_pass(self):
        code, output = self.run_guard()
        self.assertEqual(code, 0, output)
        self.assertIn("PASS: 0 regressions", output)
        # The fake tools have one hash, as a stale build would.
        self.assertIn("base and head are the same binaries", output)

    def test_two_percent_more_fails_instructions_and_heap_but_not_rss(self):
        code, output = self.run_guard(head=1.02)
        self.assertEqual(code, 1, output)
        self.assertIn("PERF-REGRESSION b llvm-dis-rust: instructions", output)
        self.assertIn("PERF-REGRESSION b llvm-dis-rust: peak heap bytes", output)
        self.assertNotIn("PERF-REGRESSION a llvm-as-rust: peak RSS", output)

    def test_four_percent_more_rss_fails_only_where_it_is_gated(self):
        code, output = self.run_guard(head=1.04)
        self.assertEqual(code, 1, output)
        self.assertIn("PERF-REGRESSION a llvm-as-rust: peak RSS", output)
        self.assertNotIn("PERF-REGRESSION b llvm-as-rust: peak RSS", output)

    def test_values_that_do_not_repeat_are_invalid(self):
        code, output = self.run_guard(noise=0.01)
        self.assertEqual(code, 2, output)
        # With every value: two that alternate have another cause than drift.
        self.assertRegex(output, r"INVALID a llvm-as-rust peak RSS KiB: repeats spread 1\.00% \(> 0\.50%\): "
                                 r"base 1,0[01]0,000, .*; head 1,0[01]0,000, ")

    def test_a_guard_with_nothing_to_gate_is_an_error(self):
        code, output = self.run_guard(inputs={})
        self.assertEqual(code, 2, output)
        code, output = self.run_guard(inputs={"b": {"rss_gate": False}})
        self.assertEqual(code, 2, output)
        self.assertIn("no input gates peak RSS KiB", output)


class Bench(unittest.TestCase):
    def report(self, **side) -> dict:
        samples = {"wall_ms_samples": [1.0] * 10, "waited_samples": 0}
        rust = {"valid": True, "speedup": {"median": 2.5, "ci95": [2.4, 2.6]}, "rss_ratio": 0.4,
                **samples, **side}
        return {"revision": {"dirty": False}, "environment": {"foreign_load_max": 0.1},
                "builds": {"C++": {"laid_out": True}, "head": {"laid_out": True}}, "inputs": {"a": {"adr_0007_gate": True}},
                "rows": [{"input": "a", "task": "assemble", "sides": {"C++": dict(samples), "head": rust}}]}

    def refusal(self, report: dict, **settings) -> list[str]:
        defaults = argparse.Namespace(inputs=None, rounds=31, warmup=3, rss_runs=5, seed=1,
                                      no_valgrind=False, max_load=0.5)
        args = argparse.Namespace(**{**vars(defaults), **settings})
        rn_bench.judge(report, "head", args.max_load)
        return rn_bench.not_quotable(args, defaults, report)

    def test_a_clean_full_run_may_be_quoted(self):
        report = self.report()
        self.assertEqual(self.refusal(report), [])
        self.assertEqual(report["adr_0007"]["verdicts"][0]["speed_verdict"], "PASS")

    def test_a_run_that_may_not_be_quoted_says_why(self):
        self.assertIn("--rounds is not the default", self.refusal(self.report(), rounds=5))
        self.assertIn("--input: not every input was measured", self.refusal(self.report(), inputs=["a"]))
        dirty = self.report()
        dirty["revision"]["dirty"] = True
        self.assertIn("the tree has uncommitted changes", self.refusal(dirty))
        loaded = self.report()
        loaded["environment"]["foreign_load_max"] = 0.7
        self.assertIn("NO VERDICT", " ".join(self.refusal(loaded)))
        self.assertIn("a assemble is INVALID for head", self.refusal(self.report(valid=False)))
        for label in ("C++", "head"):
            scattered = self.report()
            scattered["builds"][label]["laid_out"] = False
            self.assertIn(f"the {label} tools are not laid out", " ".join(self.refusal(scattered)))

    def test_a_build_that_fails_on_an_input_is_invalid_there(self):
        report = self.report()
        report["rows"][0]["sides"]["head"] = {"valid": False, "error": "exit 1"}
        self.assertIn("a assemble is INVALID for head", self.refusal(report))
        self.assertIn("INVALID", report["adr_0007"]["verdicts"][0]["speed_verdict"])


if __name__ == "__main__":
    unittest.main()
