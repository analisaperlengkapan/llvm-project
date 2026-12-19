#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Perf guard: compare llvm-rs tools built from a base and a head revision.

Rule R2 forbids a regression of more than 1%. Wall time on a shared CI
machine varies by more than that, so the guard uses two metrics that repeat
exactly from run to run (docs/rust-native/BENCHMARKING.md):

  * instructions executed, counted by valgrind's cachegrind (median of
    --runs), the same metric rustc-perf uses for its CI;
  * peak heap bytes, from valgrind's DHAT ("At t-gmax").

Peak RSS from /usr/bin/time (minimum of --rss-runs) is printed beside them
but does not fail the guard: under ASLR it moves by about 3% between runs of
the same binary, more than the whole tolerance.

Both run under `taskset -c 0`, so the tools use one thread (their pools follow
the CPU affinity mask) and the numbers do not depend on the core count. Base
and head run on the same machine in the same job, so no stored baseline is
involved. Wall time against the C++ oracle is measured separately with
rn_bench.py on a quiet machine.
"""

from __future__ import annotations

import argparse
import os
import re
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

TIME = "/usr/bin/time"
I_REFS = re.compile(r"I\s+refs:\s+([\d,]+)")
T_GMAX = re.compile(r"At t-gmax:\s+([\d,]+) bytes")


def instructions(valgrind: str, command: list[str]) -> int:
    # taskset outside valgrind: the guest inherits the affinity mask, while
    # valgrind would not follow an exec from taskset.
    result = subprocess.run(
        ["taskset", "-c", "0", valgrind, "--tool=cachegrind", "--cache-sim=no",
         "--cachegrind-out-file=/dev/null", *command],
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    if result.returncode != 0:
        sys.exit(f"rn_perf_guard: failed under valgrind: {' '.join(command)}\n{result.stderr[-2000:]}")
    counts = I_REFS.findall(result.stderr)
    if not counts:
        sys.exit(f"rn_perf_guard: no instruction count in valgrind output:\n{result.stderr[-2000:]}")
    return int(counts[-1].replace(",", ""))


def parse_heap_peak(report: str) -> int | None:
    """The peak heap size, in bytes, from DHAT's summary."""
    peaks = T_GMAX.findall(report)
    return int(peaks[-1].replace(",", "")) if peaks else None


def heap_peak_bytes(valgrind: str, command: list[str]) -> int:
    result = subprocess.run(
        ["taskset", "-c", "0", valgrind, "--tool=dhat", "--dhat-out-file=/dev/null", *command],
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    if result.returncode != 0:
        sys.exit(f"rn_perf_guard: failed under valgrind: {' '.join(command)}\n{result.stderr[-2000:]}")
    peak = parse_heap_peak(result.stderr)
    if peak is None:
        sys.exit(f"rn_perf_guard: no heap peak in DHAT output:\n{result.stderr[-2000:]}")
    return peak


def is_regression(base: float, head: float, tolerance: float, gating: bool) -> bool:
    return gating and head > base * (1 + tolerance)


def peak_rss_kib(command: list[str]) -> int:
    with tempfile.NamedTemporaryFile("r", suffix=".time") as report:
        result = subprocess.run([TIME, "-f", "%M", "-o", report.name, "taskset", "-c", "0", *command],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if result.returncode != 0:
            sys.exit(f"rn_perf_guard: command failed: {' '.join(command)}")
        return int(report.read().strip().splitlines()[-1])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--base-bin", type=Path, required=True, help="release tools built from the base revision")
    parser.add_argument("--head-bin", type=Path, required=True, help="release tools built from the head revision")
    parser.add_argument("--corpus", type=Path, required=True, help="textual IR input (.ll)")
    parser.add_argument("--llvm-as", type=Path, required=True,
                        help="C++ llvm-as that makes the bitcode input for the disassembler case")
    parser.add_argument("--valgrind", default=os.environ.get("VALGRIND", "valgrind"))
    parser.add_argument("--runs", type=int, default=3, help="cachegrind runs per binary and case")
    parser.add_argument("--rss-runs", type=int, default=11,
                        help="peak RSS runs per binary and case (reported, not gated)")
    parser.add_argument("--tolerance", type=float, default=0.01)
    args = parser.parse_args()

    with tempfile.TemporaryDirectory(prefix="rn-perf-guard-") as tmp:
        work = Path(tmp)
        bitcode = work / "input.bc"
        subprocess.run([args.llvm_as, args.corpus, "-o", bitcode], check=True)

        def cases(bin_dir: Path) -> dict[str, list[str]]:
            return {
                "assemble": [str(bin_dir / "llvm-as-rust"), str(args.corpus), "-o", str(work / "out.bc")],
                "disassemble (C++ bitcode)": [str(bin_dir / "llvm-dis-rust"), str(bitcode), "-o", os.devnull],
            }

        base_cases, head_cases = cases(args.base_bin), cases(args.head_bin)
        regressions = []
        print(f"{'case':<27}{'metric':<14}{'base':>16}{'head':>16}{'change':>9}")
        for name in base_cases:
            # Peak RSS under ASLR is bimodal, with a high mode 3-4% above the
            # low one. On 2026-12-12, 40 runs of llvm-as-rust on the bench
            # corpus gave about 10,368 KiB in 31 and 10,720 in 9 for one
            # build. Even the minimum of 11 runs moved by 2.7% between CI runs
            # of the same base revision on 2026-12-18 (8,880 to 9,120 KiB),
            # so RSS is shown but cannot carry a 1% tolerance. The heap peak
            # that DHAT counts is the program's own allocation and repeats to
            # the byte, as instruction counts repeat to a few hundred in
            # hundreds of millions; one run of each is enough, and the median
            # of --runs guards against a stray cachegrind result.
            for metric, measure, runs, summarize, gating in (
                ("instructions", lambda command: instructions(args.valgrind, command), args.runs,
                 statistics.median, True),
                ("peak heap B", lambda command: heap_peak_bytes(args.valgrind, command), 1,
                 statistics.median, True),
                ("peak RSS KiB", peak_rss_kib, args.rss_runs, min, False),
            ):
                # Interleave base and head so drift affects both alike.
                pairs = [(measure(base_cases[name]), measure(head_cases[name])) for _ in range(runs)]
                base = summarize([b for b, _ in pairs])
                head = summarize([h for _, h in pairs])
                change = head / base - 1
                regression = is_regression(base, head, args.tolerance, gating)
                flag = "  REGRESSION" if regression else ("  (not gated)" if not gating else "")
                print(f"{name:<27}{metric:<14}{base:>16,.0f}{head:>16,.0f}{100 * change:>+8.2f}%{flag}")
                if regression:
                    regressions.append(f"{name}: {metric} {base:,.0f} -> {head:,.0f} (+{100 * change:.2f}%)")

    for line in regressions:
        print(f"PERF-REGRESSION {line}")
    print(f"rn_perf_guard: {len(regressions)} regressions beyond {100 * args.tolerance:g}%")
    return 1 if regressions else 0


if __name__ == "__main__":
    sys.exit(main())
