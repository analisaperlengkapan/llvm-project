#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Benchmark llvm-rs tools against the same-revision C++ oracle.

Protocol (docs/rust-native/BENCHMARKING.md):
  * C++ side: build/oracle-perf (Release, no assertions, static, same commit).
  * pinned to one CPU with taskset, warmups, then N measured runs;
    report median, min and max.
  * Peak RSS comes from /usr/bin/time, not from the Python parent:
    ru_maxrss survives exec, so a child forked from Python never reports
    less than the Python interpreter's own RSS (about 14.6 MiB here). This
    floor hid part of the difference in the earlier tests/bench.py numbers.
  * A run whose wall time exceeds 1.5x its CPU time is flagged: the process
    waited (noisy machine), so the sample is not a valid throughput number.

Writes docs/rust-native/status/perf-baseline.json with --update.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
TIME = "/usr/bin/time"


def sample(command: list[str]) -> dict[str, float]:
    with tempfile.NamedTemporaryFile("r", suffix=".time") as report:
        start = time.perf_counter()
        process = subprocess.Popen([TIME, "-f", "%M", "-o", report.name, "taskset", "-c", "0", *command],
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        _, status, usage = os.wait4(process.pid, 0)
        wall = time.perf_counter() - start
        if status != 0:
            sys.exit(f"rn_bench: command failed: {' '.join(command)}")
        rss_kib = int(report.read().strip().splitlines()[-1])
    return {"wall_ms": wall * 1e3, "cpu_ms": (usage.ru_utime + usage.ru_stime) * 1e3, "rss_kib": rss_kib}


def measure(command: list[str], runs: int, warmup: int) -> dict:
    for _ in range(warmup):
        sample(command)
    samples = [sample(command) for _ in range(runs)]
    walls = [s["wall_ms"] for s in samples]
    cpus = [s["cpu_ms"] for s in samples]
    noisy = sum(1 for s in samples if s["wall_ms"] > 1.5 * max(s["cpu_ms"], 1.0))
    return {
        "wall_ms": {"median": round(statistics.median(walls), 2), "min": round(min(walls), 2), "max": round(max(walls), 2)},
        "cpu_ms_median": round(statistics.median(cpus), 2),
        "peak_rss_kib": max(s["rss_kib"] for s in samples),
        "noisy_samples": noisy,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--oracle-bin", type=Path, default=REPO_ROOT / "build/oracle-perf/bin")
    parser.add_argument("--rust-bin", type=Path, default=REPO_ROOT / "build/llvm-rs-target/release")
    parser.add_argument("--corpus", type=Path, required=True, help="textual IR input (.ll)")
    parser.add_argument("--runs", type=int, default=11)
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument("--output", type=Path, default=REPO_ROOT / "docs/rust-native/status/perf-baseline.json")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--update", action="store_true", help="write the result to --output")
    mode.add_argument("--check", action="store_true",
                      help="fail if Rust wall median or peak RSS regressed more than --tolerance vs --output")
    parser.add_argument("--tolerance", type=float, default=0.03)
    args = parser.parse_args()

    work = Path(tempfile.mkdtemp(prefix="rn-bench-"))
    cpp_bc = work / "cpp.bc"
    subprocess.run([args.oracle_bin / "llvm-as", args.corpus, "-o", cpp_bc], check=True)
    cases = {
        "assemble": (
            [str(args.oracle_bin / "llvm-as"), str(args.corpus), "-o", str(work / "c.bc")],
            [str(args.rust_bin / "llvm-as-rust"), str(args.corpus), "-o", str(work / "r.bc")],
        ),
        "disassemble (C++ bitcode)": (
            [str(args.oracle_bin / "llvm-dis"), str(cpp_bc), "-o", os.devnull],
            [str(args.rust_bin / "llvm-dis-rust"), str(cpp_bc), "-o", os.devnull],
        ),
    }
    results = {}
    for name, (cpp, rust) in cases.items():
        c, r = measure(cpp, args.runs, args.warmup), measure(rust, args.runs, args.warmup)
        speedup = c["wall_ms"]["median"] / r["wall_ms"]["median"]
        rss_ratio = r["peak_rss_kib"] / c["peak_rss_kib"]
        results[name] = {"cpp": c, "rust": r, "speedup_wall": round(speedup, 2), "rss_ratio_rust_over_cpp": round(rss_ratio, 2)}
        flag = "  (NOISY: rerun on a quiet machine)" if c["noisy_samples"] or r["noisy_samples"] else ""
        print(f"{name:28s} C++ {c['wall_ms']['median']:8.1f} ms {c['peak_rss_kib'] / 1024:6.1f} MiB | "
              f"Rust {r['wall_ms']['median']:8.1f} ms {r['peak_rss_kib'] / 1024:6.1f} MiB | "
              f"speedup {speedup:4.2f}x  RSS {rss_ratio:4.2f}x{flag}")

    upstream = subprocess.run(["git", "-C", str(REPO_ROOT), "merge-base", "HEAD", "main"],
                              stdout=subprocess.PIPE, text=True).stdout.strip()
    head = subprocess.run(["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"],
                          stdout=subprocess.PIPE, text=True).stdout.strip()
    report = {
        "schema": 1,
        "generated_by": "utils/rust-native/rn_bench.py",
        "upstream_base": upstream,
        "rust_native_head": head,
        "machine": {"cpu": platform.processor() or platform.machine(), "nproc": os.cpu_count(),
                    "loadavg_at_start": os.getloadavg()[0]},
        "protocol": {"runs": args.runs, "warmup": args.warmup, "pin": "taskset -c 0",
                     "cpp_build": "oracle-perf: Release, no assertions, static, same upstream commit",
                     "rust_build": "cargo --release (thin LTO, codegen-units 16), no PGO"},
        "corpus": {
            "path": os.path.relpath(args.corpus.resolve(), REPO_ROOT),
            "bytes": args.corpus.stat().st_size,
            "generator": "python3 llvm-rs/tests/bench.py --emit <path> --emit-only (mixed, 1000 functions)",
        },
        "results": results,
    }
    if args.check:
        # Perf guard (rule R2). Only meaningful on the machine that recorded
        # the baseline; CI runs it on the self-hosted oracle runner.
        baseline = json.loads(args.output.read_text())["results"]
        regressions = []
        for name, result in results.items():
            if name not in baseline:
                continue
            if result["rust"]["noisy_samples"]:
                sys.exit(f"rn_bench: {name}: noisy samples, rerun on a quiet machine")
            old, new = baseline[name]["rust"], result["rust"]
            for label, before, after in (
                ("wall median", old["wall_ms"]["median"], new["wall_ms"]["median"]),
                ("peak RSS", old["peak_rss_kib"], new["peak_rss_kib"]),
            ):
                if after > before * (1 + args.tolerance):
                    regressions.append(f"{name}: {label} {before} -> {after} (+{100 * (after / before - 1):.1f}%)")
        for line in regressions:
            print(f"PERF-REGRESSION {line}")
        print(f"rn_bench: {len(regressions)} regressions beyond {100 * args.tolerance:.0f}%")
        return 1 if regressions else 0

    if args.update:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=1) + "\n")
        print(f"rn_bench: wrote {args.output.relative_to(REPO_ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
