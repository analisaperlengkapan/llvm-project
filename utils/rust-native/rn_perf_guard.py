#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Perf guard: compare llvm-rs tools built from a base and a head revision.

Rule R2 forbids a regression of more than 3%. Wall time on a shared CI
machine varies by more than that, so the guard uses two metrics that do not
depend on the machine's load (docs/rust-native/BENCHMARKING.md):

  * instructions executed, counted by valgrind's cachegrind (median of
    --runs), the same metric rustc-perf uses for its CI;
  * peak RSS from /usr/bin/time (minimum of --rss-runs), with ASLR off.

It also prints each tool's `.text` size, which is exact and does not vary
between runs. That line is reported, not gated: it shows when a peak RSS change
comes from mapped code rather than from the heap.

Both measure copies of the tools that the guard writes the same way, so the
page cache holds both binaries alike. Both run under `taskset -c 0`, so the
tools use one thread (their pools follow the CPU affinity mask) and the
numbers do not depend on the core count. Base and head run on the same machine
in the same job, so no stored baseline is involved. Wall time against the C++
oracle is measured separately with rn_bench.py on a quiet machine.
"""

from __future__ import annotations

import argparse
import functools
import os
import platform
import re
import statistics
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

TIME = "/usr/bin/time"
I_REFS = re.compile(r"I\s+refs:\s+([\d,]+)")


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


def text_bytes(binary: Path) -> int:
    """Size of the `.text` section of a 64-bit little-endian ELF file."""
    data = binary.read_bytes()
    if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        sys.exit(f"rn_perf_guard: not a 64-bit little-endian ELF file: {binary}")
    shoff, = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x3A)

    def section(index: int) -> tuple[int, int, int]:
        name, = struct.unpack_from("<I", data, shoff + index * shentsize)
        offset, size = struct.unpack_from("<QQ", data, shoff + index * shentsize + 0x18)
        return name, offset, size

    _, names, _ = section(shstrndx)
    for index in range(shnum):
        name, _, size = section(index)
        if data[names + name:data.index(b"\0", names + name)] == b".text":
            return size
    sys.exit(f"rn_perf_guard: no .text section in {binary}")


def fresh_copy(binary: Path, directory: Path) -> Path:
    """Write `binary` into `directory` in one write, the same way for both sides.

    Peak RSS counts the tool's own file pages, and how many of them a page fault
    maps depends on how the page cache holds the file, which follows how the
    file was written. The linker writes base and head differently, so on
    2026-12-16 two builds of llvm-dis-rust whose code differed by 720 bytes of
    `.text` measured 7,992 and 7,704 KiB (ASLR off, the same each run), and
    7,808 and 7,808 once both were copied by this function.
    """
    directory.mkdir(parents=True, exist_ok=True)
    copy = directory / binary.name
    copy.write_bytes(binary.read_bytes())
    copy.chmod(0o755)
    return copy


@functools.cache
def aslr_off_prefix() -> tuple[str, ...]:
    """`setarch <arch> -R`, or nothing where the sandbox forbids it.

    Turning ASLR off needs the personality syscall, which some container
    seccomp profiles deny. There the guard warns and measures both sides
    with ASLR on, the minimum of --rss-runs, which holds the noise to the
    low mode in most runs.
    """
    prefix = ("setarch", platform.machine(), "-R")
    probe = subprocess.run([*prefix, "true"], stdout=subprocess.DEVNULL,
                           stderr=subprocess.PIPE, text=True)
    if probe.returncode == 0:
        return prefix
    reason = probe.stderr.strip().splitlines()[-1] if probe.stderr.strip() else f"exit {probe.returncode}"
    print(f"rn_perf_guard: warning: cannot turn ASLR off ({reason}); "
          "measuring peak RSS with ASLR on for both revisions", file=sys.stderr)
    return ()


def peak_rss_kib(command: list[str]) -> int:
    with tempfile.NamedTemporaryFile("r", suffix=".time") as report:
        result = subprocess.run([TIME, "-f", "%M", "-o", report.name, "taskset", "-c", "0",
                                 *aslr_off_prefix(), *command],
                                stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        if result.returncode != 0:
            detail = result.stderr.strip()[-2000:]
            sys.exit(f"rn_perf_guard: command failed: {' '.join(command)}\n{detail}")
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
    parser.add_argument("--rss-runs", type=int, default=11, help="peak RSS runs per binary and case")
    parser.add_argument("--tolerance", type=float, default=0.03)
    args = parser.parse_args()

    with tempfile.TemporaryDirectory(prefix="rn-perf-guard-") as tmp:
        work = Path(tmp)
        bitcode = work / "input.bc"
        subprocess.run([args.llvm_as, args.corpus, "-o", bitcode], check=True)

        def cases(bin_dir: Path, side: str) -> dict[str, list[str]]:
            assembler = fresh_copy(bin_dir / "llvm-as-rust", work / side)
            disassembler = fresh_copy(bin_dir / "llvm-dis-rust", work / side)
            return {
                "assemble": [str(assembler), str(args.corpus), "-o", str(work / "out.bc")],
                "disassemble (C++ bitcode)": [str(disassembler), str(bitcode), "-o", os.devnull],
            }

        base_cases, head_cases = cases(args.base_bin, "base"), cases(args.head_bin, "head")
        regressions = []
        print(f"{'case':<27}{'metric':<14}{'base':>16}{'head':>16}{'change':>9}")
        for tool in ("llvm-as-rust", "llvm-dis-rust"):
            base = text_bytes(args.base_bin / tool)
            head = text_bytes(args.head_bin / tool)
            print(f"{tool:<27}{'.text bytes':<14}{base:>16,}{head:>16,}"
                  f"{100 * (head / base - 1):>+8.2f}%  (reported, not gated)")
        for name in base_cases:
            # Peak RSS under ASLR is bimodal, with a high mode 3-4% above the
            # low one: the guard's whole tolerance. On 2026-12-12, 40 runs of
            # llvm-as-rust on the bench corpus gave about 10,368 KiB in 31 and
            # 10,720 in 9 for one build, and 38 to 2 for another, and a median
            # of 3 failed the guard at random. With ASLR off each binary as
            # the linker wrote it stayed in one mode, but which mode followed
            # the file's page-cache state, not its code (see fresh_copy). With
            # both copied the same way and ASLR off, a binary gives the same
            # peak RSS on every run: on 2026-12-16 two separate copies of each
            # of nine builds repeated to the KiB. The minimum of a few runs
            # still guards against a stray high one; instruction counts keep
            # the median of a few slow runs.
            for metric, measure, runs, summarize in (
                ("instructions", lambda command: instructions(args.valgrind, command), args.runs,
                 statistics.median),
                ("peak RSS KiB", peak_rss_kib, args.rss_runs, min),
            ):
                # Interleave base and head so drift affects both alike.
                pairs = [(measure(base_cases[name]), measure(head_cases[name])) for _ in range(runs)]
                base = summarize([b for b, _ in pairs])
                head = summarize([h for _, h in pairs])
                change = head / base - 1
                flag = "  REGRESSION" if change > args.tolerance else ""
                print(f"{name:<27}{metric:<14}{base:>16,.0f}{head:>16,.0f}{100 * change:>+8.2f}%{flag}")
                if flag:
                    regressions.append(f"{name}: {metric} {base:,.0f} -> {head:,.0f} (+{100 * change:.2f}%)")

    for line in regressions:
        print(f"PERF-REGRESSION {line}")
    print(f"rn_perf_guard: {len(regressions)} regressions beyond {100 * args.tolerance:.0f}%")
    return 1 if regressions else 0


if __name__ == "__main__":
    sys.exit(main())
