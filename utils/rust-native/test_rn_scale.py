#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Tests for the scaling probe, rn_scale.py, with the tools' times faked.

Run by `cargo xtask ci`, or directly:
    python3 -m unittest discover -s utils/rust-native -p 'test_*.py'
"""

import contextlib
import io
import math
import re
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import rn_scale


# N, 8N and 64N of the shape that the tests use.
FUNCTIONS_SIZES = [rn_scale.SHAPES["functions"][0] * times for times in (1, 8, 64)]


def source_size(command: list[str]) -> int:
    """Size of the text a tool's input came from, or of a bitcode shape."""
    source = re.sub(r"\.[rc]\.bc$", ".ll", command[-1])
    return Path(source).stat().st_size


def no_valgrind(valgrind, command, reject=False, *, timeout, cpu=0):
    return None, "valgrind not found"


class ScalingProbe(unittest.TestCase):
    def probe(self, best_of, shape="functions", instruction_count=no_valgrind) -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as out:
            argv = ["rn_scale.py", "--rust-bin", out, "--out", out, "--shape", shape, "--check"]
            stdout = io.StringIO()
            with (
                mock.patch.object(rn_scale, "best_of", best_of),
                mock.patch.object(rn_scale, "instruction_count", instruction_count),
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

    def test_bit_count_shapes_grow_exactly_eight_times(self):
        # Fixed-width names keep these at the gate's ideal ratio; growing names
        # made the 8N input 8.15x and failed the shape on a noisy machine.
        for name in ("bit_count_spellings", "bit_count_spellings_with_orders"):
            generate = rn_scale.SHAPES[name][1]
            small, large = generate(2000), generate(16000)
            self.assertEqual(len(large), 8 * len(small), name)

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

        code, output = self.probe(best_of, shape=shape, instruction_count=instruction_count)
        self.assertEqual(code, 0, output)
        self.assertEqual(set(rejects), {True})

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
