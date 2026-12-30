#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Tests for the scaling probe, rn_scale.py, with the tools' times faked.

Run by `cargo xtask ci`, or directly:
    python3 -m unittest discover -s utils/rust-native -p 'test_*.py'
"""

import contextlib
import inspect
import io
import math
import os
import re
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import rn_scale
from rn_scale import CpuTime


# N, 8N and 64N of the shape that the tests use.
FUNCTIONS_SIZES = [rn_scale.SHAPES["functions"][0] * times for times in (1, 8, 64)]


def source_size(command: list[str]) -> int:
    """Size of the text a tool's input came from, or of a bitcode shape."""
    source = re.sub(r"\.[rc]\.bc$", ".ll", command[-1])
    return Path(source).stat().st_size


def no_valgrind(valgrind, command, reject=False, *, timeout, cpu=0):
    return None, "valgrind not found"


def linear_time(command, runs, timeout, reject=False):
    size = source_size(command)
    return CpuTime(size * 1e-7, size * 1e-8), ""


def linear_count(valgrind, command, reject=False, *, timeout, cpu=0):
    return source_size(command) * 100 + 1000, ""


def times_over_the_limit(factor):
    """A `best_of` for a tool that takes `factor` times the limit at 8N."""
    small = source_size_at(FUNCTIONS_SIZES[0])

    def best_of(command, count, timeout, reject=False):
        size = source_size(command)
        return size * 1e-7 * (factor if size > small else 1.0), ""

    return best_of


def source_size_at(n: int) -> int:
    return len(rn_scale.SHAPES["functions"][1](n))


class ScalingProbe(unittest.TestCase):
    def probe(
        self,
        best_of,
        shape="functions",
        instruction_count=no_valgrind,
        cpu_time=linear_time,
    ) -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as out:
            argv = ["rn_scale.py", "--rust-bin", out, "--out", out, "--shape", shape, "--check"]
            stdout = io.StringIO()
            with (
                mock.patch.object(rn_scale, "best_of", best_of),
                mock.patch.object(rn_scale, "instruction_count", instruction_count),
                mock.patch.object(rn_scale, "cpu_time", cpu_time),
                mock.patch.object(sys, "argv", argv),
                contextlib.redirect_stdout(stdout),
            ):
                code = rn_scale.main()
        return code, stdout.getvalue()

    def test_every_shape_writes_more_for_a_larger_size(self):
        for name, (_, generate, _, _) in rn_scale.SHAPES.items():
            small, large = generate(2), generate(16)
            if isinstance(small, bytes):
                self.assertTrue(small.startswith(b"BC\xc0\xde"), name)
            else:
                self.assertTrue(small.endswith("\n"), name)
            self.assertGreater(len(large), len(small), name)

    def test_fixed_ids_do_not_meet_at_64n(self):
        # Ids that start at a fixed number for each kind of node are defined
        # twice when one kind has more nodes than fit before the next.
        fixed_start = re.compile(r"(?<![\w#])[1-9][\d_]{3,}(?=\s*(\+|#|\n))")
        checked = []
        for name, (base, generate, _, _) in rn_scale.SHAPES.items():
            if not fixed_start.search(inspect.getsource(generate)):
                continue
            source = generate(base * 64)
            if isinstance(source, bytes):
                continue
            ids = re.findall(r"^!\d+(?= =)", source, re.MULTILINE)
            self.assertEqual(len(set(ids)), len(ids), name)
            checked.append(name)
        self.assertIn("debug_merge_chain", checked)

    def test_bit_count_shapes_grow_exactly_eight_times(self):
        # Fixed-width names keep these at the gate's ideal ratio; growing names
        # made the 8N input 8.15x and failed the shape on a noisy machine.
        for name in ("bit_count_spellings", "bit_count_spellings_with_orders"):
            generate = rn_scale.SHAPES[name][1]
            small, large = generate(2000), generate(16000)
            self.assertEqual(len(large), 8 * len(small), name)

    def test_the_shards_have_every_shape_once(self):
        def listed(*options: str) -> list[str]:
            stdout = io.StringIO()
            argv = ["rn_scale.py", "--rust-bin", "bin", "--list", *options]
            with mock.patch.object(sys, "argv", argv), contextlib.redirect_stdout(stdout):
                self.assertEqual(rn_scale.main(), 0)
            return [line.split()[0] for line in stdout.getvalue().splitlines()]

        self.assertEqual(listed(), list(rn_scale.SHAPES))
        shards = [listed("--shard", f"{k}/3") for k in (1, 2, 3)]
        self.assertCountEqual(sum(shards, []), rn_scale.SHAPES)
        self.assertLessEqual(len(shards[0]) - len(shards[2]), 1)

    def test_a_shard_without_shapes_does_not_pass(self):
        for options in (["--shard", "0/3"], ["--shard", "4/3"], ["--shard", "1"],
                        ["--shard", "2/2", "--shape", "functions"]):
            argv = ["rn_scale.py", "--rust-bin", "bin", "--list", *options]
            with (
                mock.patch.object(sys, "argv", argv),
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as stop,
            ):
                rn_scale.main()
            self.assertEqual(stop.exception.code, 2, options)

    def test_linear_tools_pass_without_a_second_measurement(self):
        runs = []

        def best_of(command, count, timeout, reject=False):
            runs.append(count)
            size = source_size(command)
            return size * 1e-7 * (0.9 if size > 500_000 else 1.0), ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 0, output)
        self.assertEqual(set(runs), {3})

    def test_a_linear_tool_passes_when_the_input_grows_past_eight_times(self):
        # Numbered names make the larger module 8.2x bigger for `functions`;
        # a linear tool must not be judged on the N ratio alone.
        def best_of(command, count, timeout, reject=False):
            return source_size(command) * 1e-7, ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 0, output)

    def test_a_tool_that_grows_faster_than_its_bytes_fails(self):
        def best_of(command, count, timeout, reject=False):
            size = source_size(command)
            seconds = size * 1e-7 * (1.2 if size > 500_000 else 1.0)
            return seconds, ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as grows", output)

    def test_an_exact_eight_times_shape_rejects_eight_point_one_times(self):
        # struct_return_calls now grows exactly 8x; a raw 8.1x time is over.
        def best_of(command, count, timeout, reject=False):
            size = source_size(command)
            return size * 1e-7 * (1.01 if size > 1_000_000 else 1.0), ""

        code, output = self.probe(best_of, shape="struct_return_calls")
        self.assertEqual(code, 1, output)
        self.assertIn("struct_return_calls: rust as grows", output)

    def test_a_tenth_of_a_percent_per_byte_growth_fails(self):
        # `functions` input grows 8.208x; 1.001x per byte is still over.
        def best_of(command, count, timeout, reject=False):
            size = source_size(command)
            return size * 1e-7 * (1.001 if size > 500_000 else 1.0), ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as grows", output)

    def test_the_default_limit_accepts_growth_under_eight_times(self):
        def best_of(command, count, timeout, reject=False):
            seconds = source_size(command) * 1e-6
            return (seconds * 0.9 if source_size(command) > 500_000 else seconds), ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 0, output)

    def test_the_default_limit_rejects_twenty_times_growth(self):
        def best_of(command, count, timeout, reject=False):
            seconds = source_size(command) * 1e-6
            return (seconds * 2.5 if source_size(command) > 500_000 else seconds), ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as grows", output)

    def test_a_quadratic_tool_fails_after_a_second_measurement(self):
        runs = []

        def best_of(command, count, timeout, reject=False):
            runs.append(count)
            return source_size(command) ** 2 * 1e-10, ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as grows", output)
        self.assertIn(9, runs)

    def test_one_noisy_measurement_does_not_fail(self):
        def best_of(command, count, timeout, reject=False):
            size = source_size(command)
            seconds = size * 1e-7 * (0.9 if size > 500_000 else 1.0)
            # The first measurement of the larger module is four times slow.
            if count == 3 and size > 500_000:
                seconds *= 4
            return seconds, ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 0, output)

    def test_a_linear_tool_does_not_fail_on_rounds_mixed_together(self):
        # Round one: 10 ms and 500 ms (50x); round two: 20 ms and 150 ms
        # (7.5x). The best of each size across rounds, 10 ms and 150 ms, is 15x.
        def best_of(command, count, timeout, reject=False):
            large = source_size(command) > 500_000
            if count == 3:
                return (0.500 if large else 0.010), ""
            return (0.150 if large else 0.020), ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 0, output)
        self.assertIn("20.0->150.0 ms", output)

    def test_instructions_clear_a_tool_that_is_slow_but_linear(self):
        # Time grows 8.4x for an 8x input, as cache misses can make it; the
        # instructions grow with the bytes, so the tool is linear.
        counted = []

        def best_of(command, count, timeout, reject=False):
            size = source_size(command)
            return size * 1e-7 * (1.05 if size > 500_000 else 1.0), ""

        def instruction_count(valgrind, command, reject=False, *, timeout, cpu=0):
            counted.append(Path(command[0]).name)
            return int(source_size(command) * 100 * 0.99), ""

        code, output = self.probe(best_of, instruction_count=instruction_count)
        self.assertEqual(code, 0, output)
        self.assertIn("rust as", output)
        self.assertRegex(output, r"instructions [\d.]+M->[\d.]+M \(8\.\d\dx\)")
        # Only the tools over the time limit are counted, at both sizes.
        self.assertTrue(counted)
        self.assertEqual(len(counted) % 2, 0)

    def test_instructions_that_grow_faster_than_the_bytes_fail(self):
        def best_of(command, count, timeout, reject=False):
            size = source_size(command)
            return size * 1e-7 * (1.05 if size > 500_000 else 1.0), ""

        def instruction_count(valgrind, command, reject=False, *, timeout, cpu=0):
            size = source_size(command)
            return int(size * 100 * (1.01 if size > 500_000 else 1.0)), ""

        code, output = self.probe(best_of, instruction_count=instruction_count)
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as executes", output)

    def test_time_far_over_the_limit_fails_whatever_the_instructions(self):
        # Work the kernel does for the tool, such as zeroing fresh pages, is
        # not in the instruction count.
        def best_of(command, count, timeout, reject=False):
            return source_size(command) ** 1.3 * 1e-7, ""

        def instruction_count(valgrind, command, reject=False, *, timeout, cpu=0):
            self.fail(f"counted a tool over the time ceiling: {command}")

        code, output = self.probe(best_of, instruction_count=instruction_count)
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as grows", output)

    def test_the_time_ceiling_is_one_and_a_half_times_the_limit(self):
        code, output = self.probe(times_over_the_limit(1.45), instruction_count=linear_count)
        self.assertEqual(code, 0, output)
        self.assertRegex(output, r"at 64N \d+ ms \([\d.]+x for [\d.]+x input\), kernel [\d.]+->")
        code, output = self.probe(times_over_the_limit(1.55), instruction_count=linear_count)
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as grows", output)

    def test_a_slow_tool_with_linear_instructions_must_be_linear_at_64n(self):
        # A walk over a list at each line: few instructions, but a cache miss
        # for each. A quarter of the time at 8N is 2.75 times the limit at 64N.
        large = source_size_at(FUNCTIONS_SIZES[1])
        for part, expected in [(0.20, 0), (0.25, 1)]:

            def quadratic(command, runs, timeout, reject=False):
                size = source_size(command)
                walk = part * size / large
                return CpuTime(size * 1e-7 * (1 - part + walk), size * 1e-8), ""

            code, output = self.probe(
                times_over_the_limit(1.2), instruction_count=linear_count, cpu_time=quadratic
            )
            self.assertEqual(code, expected, output)
        self.assertRegex(output, r"functions: rust as grows \d+x from 8N to 64N for [\d.]+x input")

    def test_a_kernel_that_works_more_for_each_byte_fails_the_tool(self):
        large = source_size_at(FUNCTIONS_SIZES[1])
        # The part of the time at 8N that is quadratic work of the kernel.
        for part, expected in [(0.01, 0), (0.02, 1)]:

            def quadratic(command, runs, timeout, reject=False):
                size = source_size(command)
                kernel = size * 1e-8 + size * 1e-7 * part * size / large
                return CpuTime(size * 1e-7, kernel), ""

            code, output = self.probe(
                times_over_the_limit(1.05), instruction_count=linear_count, cpu_time=quadratic
            )
            self.assertEqual(code, expected, output)
        self.assertRegex(output, r"functions: rust as takes \d+x the time in the kernel")

    def test_the_kernel_may_grow_by_a_tenth_of_the_time_beyond_the_input(self):
        def grows(small, large, growth=8.0):
            return rn_scale.kernel_grows((CpuTime(*small), CpuTime(*large)), growth)

        # 800 ms for a linear tool at 64N, 160 ms of it in the kernel.
        self.assertFalse(grows((0.1, 0.02), (0.8, 0.16)))
        self.assertFalse(grows((0.1, 0.02), (0.8, 0.23)))
        self.assertTrue(grows((0.1, 0.02), (0.8, 0.25)))
        # The same for a larger input.
        self.assertFalse(grows((0.1, 0.02), (0.8, 0.26), 9.0))
        # A kernel that did nothing at 8N.
        self.assertFalse(grows((0.1, 0.0), (0.8, 0.07)))

    def test_the_tool_is_timed_at_8n_and_at_64n(self):
        timed = []

        def cpu_time(command, runs, timeout, reject=False):
            timed.append((source_size(command), runs, reject))
            return linear_time(command, runs, timeout, reject)

        code, output = self.probe(
            times_over_the_limit(1.05), instruction_count=linear_count, cpu_time=cpu_time
        )
        self.assertEqual(code, 0, output)
        sizes = [source_size_at(n) for n in FUNCTIONS_SIZES[1:]]
        self.assertEqual(timed, [(sizes[0], 9, False), (sizes[1], 3, False)] * 4)

    def test_a_tool_that_cannot_be_timed_at_64n_fails(self):
        larger = source_size_at(FUNCTIONS_SIZES[2])

        def best_of(command, count, timeout, reject=False):
            if source_size(command) >= larger:
                return None, "exit 1: error: no"
            return times_over_the_limit(1.05)(command, count, timeout, reject)

        def cpu_time(command, runs, timeout, reject=False):
            return None, "timed out after 120 s"

        code, output = self.probe(best_of, instruction_count=linear_count)
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as not confirmed at 64N (exit 1: error: no)", output)
        code, output = self.probe(
            times_over_the_limit(1.05), instruction_count=linear_count, cpu_time=cpu_time
        )
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as not confirmed at 64N (timed out after 120 s)", output)

    def test_a_failure_of_cxx_at_64n_is_not_one_of_the_tool_that_reads_its_output(self):
        run = rn_scale.ToolRun("functions", "rust dis (C++)", (([], False), ([], False)), (1, 8))
        measured = ({}, {"C++ as": "timed out after 120 s"}, {}, {})
        problem, described = rn_scale.time_at_64n(None, run, measured)
        self.assertIsNone(problem)
        self.assertEqual(described, "not run at 64N (C++ as: timed out after 120 s)")
        problem, _ = rn_scale.time_at_64n(None, run, ({}, {}, {}, {}))
        self.assertEqual(problem, "not confirmed at 64N (its input was not written)")

    def test_the_time_of_several_runs(self):
        samples = [(0.2, 0.004), (0.19, 0.0), (0.2, 0.002)]
        for judge, expected in [
            (rn_scale.cpu_time, CpuTime(0.19, 0.002)),
            (rn_scale.best_of, 0.19),
        ]:
            seconds = iter(samples)
            with mock.patch.object(rn_scale, "cpu_seconds", lambda *_: (next(seconds), "")):
                result, error = judge(["tool"], 3, 1.0)
            self.assertEqual(error, "")
            for value, wanted in zip(*(x if isinstance(x, tuple) else (x,) for x in (result, expected))):
                self.assertAlmostEqual(value, wanted)
        # The time in the kernel is part of a run's time.
        with mock.patch.object(rn_scale, "cpu_seconds", lambda *_: ((0.1, 0.3), "")):
            self.assertAlmostEqual(rn_scale.best_of(["tool"], 1, 1.0)[0], 0.4)
            self.assertAlmostEqual(rn_scale.cpu_time(["tool"], 1, 1.0)[0].total, 0.4)

    def test_one_run_is_limited_and_its_time_split(self):
        python = [sys.executable, "-c"]
        check = f"import resource; assert resource.getrlimit(resource.RLIMIT_AS)[0] == {rn_scale.MEMORY_LIMIT}"
        self.assertEqual(rn_scale.cpu_seconds([*python, check], 60.0)[1], "")
        wait4 = os.wait4

        def fixed_usage(pid, options):
            pid, status, _ = wait4(pid, options)
            return pid, status, SimpleNamespace(ru_utime=2.0, ru_stime=1.0)

        with mock.patch.object(rn_scale.os, "wait4", fixed_usage):
            self.assertEqual(rn_scale.cpu_seconds([*python, ""], 60.0), ((2.0, 1.0), ""))

    def test_a_failed_run_gives_the_line_with_the_error(self):
        script = "import sys; sys.exit('tool: x.ll:1:1: error: no such thing\\n!0 = !{}\\n^')"
        seconds, error = rn_scale.cpu_seconds([sys.executable, "-c", script], 60.0)
        self.assertIsNone(seconds)
        self.assertEqual(error, "exit 1: tool: x.ll:1:1: error: no such thing")

    def count_in_parts(
        self, cost, cpus=(3, 5), shape="metadata_nodes", in_one=lambda size: 10**8 + 300 * size
    ) -> tuple[int, str, list]:
        """Probes a shape that ends with metadata; `cost` gives the count of a
        source in parts from its size without what `IN_PARTS` puts before it,
        and `in_one` that of the same source on one CPU."""
        calls = []

        def instruction_count(valgrind, command, reject=False, *, timeout, cpu=0, second_cpu=None):
            if not command[-1].endswith(".parts.ll"):
                return 1000 + 10 * source_size(command), ""
            source = Path(command[-1]).read_text()
            self.assertTrue(source.startswith(rn_scale.IN_PARTS))
            size = len(source) - len(rn_scale.IN_PARTS)
            calls.append((Path(command[-1]).name, {cpu, second_cpu} - {None}, reject))
            return cost(size) if second_cpu is not None else (in_one(size), "")

        def best_of(command, count, timeout, reject=False):
            return 0.001, ""

        with mock.patch.object(rn_scale.os, "sched_getaffinity", lambda _: set(cpus)):
            code, output = self.probe(best_of, shape, instruction_count)
        return code, output, calls

    def test_metadata_is_also_read_in_parts(self):
        code, output, calls = self.count_in_parts(lambda size: (10**8 + 300 * size, ""))
        self.assertEqual(code, 0, output)
        self.assertIn("1 shapes parsed in parts, 0 problem(s)", output)
        expected = [
            (f"metadata_nodes-{n}.parts.ll", cpus, False)
            for n, cpus in [(500, {3, 5}), (4000, {3, 5}), (4000, {3}), (32000, {3, 5})]
        ]
        self.assertEqual(calls, expected)

    def test_parts_must_be_merged_unless_the_shape_is_listed(self):
        merged = lambda size: (int(0.9 * (10**8 + 300 * size)), "")
        dropped = lambda size: (int(1.6 * (10**8 + 300 * size)), "")
        listed = "metadata_nested_constant"
        self.assertIn(listed, rn_scale.NOT_MERGED)
        for shape, cost, code, message in [
            ("metadata_nodes", merged, 0, "0 problem(s)"),
            ("metadata_nodes", dropped, 1, "executes 1.60 times"),
            ("metadata_nodes", dropped, 1, "the parts were dropped"),
            (listed, dropped, 0, "0 problem(s)"),
            (listed, merged, 1, "the parts were merged"),
        ]:
            with self.subTest(shape=shape, message=message):
                result, output, _ = self.count_in_parts(cost, shape=shape)
                self.assertEqual(result, code, output)
                self.assertIn(message, output)

    def test_a_quadratic_merge_of_the_parts_fails(self):
        # 2% of the instructions at 8N, which has about 450 KB of metadata.
        large = len(rn_scale.SHAPES["metadata_nodes"][1](32000))
        code, output, _ = self.count_in_parts(
            lambda size: (int(10**8 + 300 * size + 6 * size * size / large), "")
        )
        self.assertEqual(code, 1, output)
        self.assertRegex(
            output,
            r"metadata_nodes: rust as in parts executes 30\d instructions for each byte"
            r" from N/8 to N, and 30\d from N to 8N",
        )

    def test_parts_that_cannot_be_counted_fail(self):
        code, output, _ = self.count_in_parts(lambda size: (None, "exit 1 under valgrind: no"))
        self.assertEqual(code, 1, output)
        self.assertIn("rust as in parts was not counted (exit 1 under valgrind: no)", output)

    def test_one_cpu_has_no_parts(self):
        code, output, calls = self.count_in_parts(lambda size: (None, "not called"), cpus=(0,))
        self.assertEqual((code, calls), (0, []), output)
        self.assertIn("one CPU, so no shape was parsed in parts", output)

    def test_which_shapes_end_with_metadata(self):
        for source, expected in [
            ("define void @f() {\n}\n!0 = !{}\n\n", True),
            ("!0 = !{}", True),
            ("!0 = !{}\n!1 = !{}\ndeclare void @f()\n", False),
            (b"BC", False),
        ]:
            self.assertEqual(rn_scale.ends_with_metadata(source), expected, source)

    def test_an_instruction_count_runs_on_one_cpu_or_two(self):
        pinned = []

        def run(command, *, preexec_fn, **_):
            preexec_fn()
            return SimpleNamespace(returncode=0, stderr=b"I refs: 1,234")

        with (
            mock.patch.object(rn_scale.os, "sched_setaffinity", lambda _, cpus: pinned.append(cpus)),
            mock.patch.object(rn_scale.subprocess, "run", run),
        ):
            for cpus in ({"cpu": 2}, {"cpu": 2, "second_cpu": 3}):
                count = rn_scale.instruction_count("valgrind", ["tool"], timeout=1.0, **cpus)
                self.assertEqual(count, (1234, ""))
        self.assertEqual(pinned, [{2}, {2, 3}])

    def test_without_valgrind_the_time_verdict_stands(self):
        def best_of(command, count, timeout, reject=False):
            size = source_size(command)
            return size * 1e-7 * (1.05 if size > 500_000 else 1.0), ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 1, output)
        self.assertIn("functions: rust as grows", output)
        self.assertIn("instructions not counted (valgrind not found): the time verdict stands", output)

    def test_a_linear_tool_is_not_counted(self):
        def best_of(command, count, timeout, reject=False):
            return source_size(command) * 1e-7, ""

        def instruction_count(valgrind, command, reject=False, *, timeout, cpu=0):
            self.fail(f"counted a tool under the time limit: {command}")

        code, output = self.probe(best_of, instruction_count=instruction_count)
        self.assertEqual(code, 0, output)

    def test_a_tool_too_fast_to_time_is_judged_by_its_instructions(self):
        # 1.4 ms and 12 ms at N and 8N: start-up hides any growth from a timer.
        def best_of(command, count, timeout, reject=False):
            return source_size(command) * 1e-8, ""

        def linear(valgrind, command, reject=False, *, timeout, cpu=0):
            return 1_000_000 + source_size(command) * 100, ""

        def quadratic(valgrind, command, reject=False, *, timeout, cpu=0):
            size = source_size(command)
            return 1_000_000 + size * 100 + size * size // 1000, ""

        code, output = self.probe(best_of, instruction_count=linear)
        self.assertEqual(code, 0, output)
        self.assertIn("4 runs under 25 ms judged by their instructions, 0 problem(s)", output)
        code, output = self.probe(best_of, instruction_count=quadratic)
        self.assertEqual(code, 1, output)
        self.assertRegex(output, r"functions: rust dis executes [\d.]+x the instructions")

    def test_a_fast_tool_that_could_not_be_counted_fails(self):
        def best_of(command, count, timeout, reject=False):
            return source_size(command) * 1e-8, ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 1, output)
        self.assertIn("rust as is too fast to time, and was not counted (valgrind not found)", output)

    def test_a_few_instructions_more_are_noise(self):
        def best_of(command, count, timeout, reject=False):
            return source_size(command) * 1e-8, ""

        # The cost per byte grows by this factor each time the input is 8x.
        for factor, expected in [(1.004, 0), (1.006, 1)]:

            def instruction_count(valgrind, command, reject=False, *, timeout, cpu=0):
                size = source_size(command)
                return int(size * 100 * factor ** math.log(size, 8)), ""

            code, output = self.probe(best_of, instruction_count=instruction_count)
            self.assertEqual(code, expected, output)

    def test_a_fast_tool_over_the_limit_is_counted_again_at_a_larger_size(self):
        def best_of(command, count, timeout, reject=False):
            return source_size(command) * 1e-8, ""

        sizes = [len(rn_scale.SHAPES["functions"][1](n)) for n in FUNCTIONS_SIZES]

        def cheap_start(valgrind, command, reject=False, *, timeout, cpu=0):
            # Linear: 100 per byte, but for the first bytes, which are free.
            # So many that 64N is over 8 times the cost of 8N, too.
            return (source_size(command) - sizes[0] // 3) * 100, ""

        def slowly_quadratic(valgrind, command, reject=False, *, timeout, cpu=0):
            # 1% over linear from N to 8N, as above, and 8% from 8N to 64N.
            size = source_size(command)
            return size * 100 + size * size * 100 // (sizes[0] * 700), ""

        code, output = self.probe(best_of, instruction_count=cheap_start)
        self.assertIn("counting again at 64N", output)
        self.assertEqual(code, 0, output)
        code, output = self.probe(best_of, instruction_count=slowly_quadratic)
        self.assertIn("counting again at 64N", output)
        self.assertEqual(code, 1, output)
        self.assertRegex(output, r"functions: rust dis executes .*; [\d.]+x from 8N to 64N")

    def test_added_bytes_are_compared_without_what_every_size_has(self):
        def grows(cost, size=lambda n: 600 + 5 * n):
            ns = (1000, 8000, 64000)
            return rn_scale.added_bytes_cost_more(
                tuple(int(cost(n)) for n in ns), tuple(size(n) for n in ns), 8.0
            )

        self.assertFalse(grows(lambda n: 8500 * n))
        self.assertFalse(grows(lambda n: 1_000_000 + 8500 * n))
        self.assertTrue(grows(lambda n: 1_000_000 + 8500 * n + n * n / 100))
        self.assertTrue(grows(lambda n: 1_000_000 + 8500 * n + 100 * n * math.log(n)))
        # An input that is the same at every size.
        self.assertFalse(grows(lambda n: 1_000_000, lambda n: 600))
        self.assertTrue(grows(lambda n: 1_000_000 + n, lambda n: 600))

    def test_a_fast_tool_that_fails_at_the_larger_size_fails(self):
        larger = len(rn_scale.SHAPES["functions"][1](FUNCTIONS_SIZES[2]))

        def best_of(command, count, timeout, reject=False):
            if source_size(command) >= larger:
                return None, "exit 1"
            return source_size(command) * 1e-8, ""

        def quadratic(valgrind, command, reject=False, *, timeout, cpu=0):
            return source_size(command) ** 2, ""

        code, output = self.probe(best_of, instruction_count=quadratic)
        self.assertEqual(code, 1, output)
        self.assertIn("not confirmed at 64N (exit 1)", output)

    def test_a_rejected_shape_is_counted_as_a_rejection(self):
        rejects = []

        shape = sorted(rn_scale.REJECTED)[0]
        large = f"-{rn_scale.SHAPES[shape][0] * 8}."

        def best_of(command, count, timeout, reject=False):
            self.assertTrue(reject, command)
            return source_size(command) * 1e-7 * (1.05 if large in command[-1] else 1.0), ""

        def instruction_count(valgrind, command, reject=False, *, timeout, cpu=0):
            rejects.append(reject)
            return source_size(command) * 100, ""

        def cpu_time(command, runs, timeout, reject=False):
            rejects.append(reject)
            return linear_time(command, runs, timeout, reject)

        code, output = self.probe(
            best_of, shape=shape, instruction_count=instruction_count, cpu_time=cpu_time
        )
        self.assertEqual(code, 0, output)
        self.assertEqual(rejects, [True] * 4)

    def test_runs_must_be_at_least_one(self):
        for runs in ["0", "-1"]:
            with (
                tempfile.TemporaryDirectory() as out,
                mock.patch.object(sys, "argv", ["rn_scale.py", "--rust-bin", out, "--runs", runs, "--check"]),
                contextlib.redirect_stderr(io.StringIO()) as stderr,
                self.assertRaises(SystemExit) as exit,
            ):
                rn_scale.main()
            self.assertEqual(exit.exception.code, 2)
            self.assertIn("must be at least 1", stderr.getvalue())

    def test_a_failing_tool_fails(self):
        def best_of(command, count, timeout, reject=False):
            if Path(command[0]).name == "llvm-dis-rust":
                return None, "exit 101: panicked"
            return source_size(command) * 1e-7, ""

        code, output = self.probe(best_of)
        self.assertEqual(code, 1, output)
        self.assertIn("rust dis failed: exit 101: panicked", output)

    def test_a_bitcode_shape_runs_only_the_disassembler(self):
        tools = set()

        def best_of(command, count, timeout, reject=False):
            tools.add(Path(command[0]).name)
            self.assertTrue(command[-1].endswith(".bc"), command)
            return source_size(command) * 1e-5, ""

        code, output = self.probe(best_of, shape="shared_vector_index")
        self.assertEqual(code, 0, output)
        self.assertEqual(tools, {"llvm-dis-rust"})
        self.assertIn("rust dis -d", output)

    def test_a_quadratic_bitcode_shape_fails(self):
        def best_of(command, count, timeout, reject=False):
            size = source_size(command)
            return size * size * 1e-12, ""

        code, output = self.probe(best_of, shape="shared_vector_index")
        self.assertEqual(code, 1, output)
        self.assertIn("rust dis grows", output)


if __name__ == "__main__":
    unittest.main()
