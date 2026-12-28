#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Perf guard: compare llvm-rs tools built from a base and a head revision.

Rule R2 forbids regressions; ADR-0011 defines the guard:

  * gated metrics, all deterministic, on every guard input of
    bench-inputs/manifest.json and both tools (llvm-as-rust, and llvm-dis-rust
    on the bitcode C++ llvm-as writes):
      - instructions executed (cachegrind I refs), median of --runs, +1%;
      - peak heap (DHAT t-gmax), median of --heap-runs, +1%;
      - peak RSS (counted from the page tables of a fresh copy on a tmpfs,
        ASLR off, one CPU), minimum of --rss-runs, +3%, on the inputs the
        manifest marks `rss_gate`: the binary's mapped code is part of it,
        and moving code changes how many fault-around blocks a run needs,
        which is small next to the large rustc input but not next to the
        small ones (ADR-0011 has the numbers);
  * reported, not gated: peak RSS of the other inputs, each tool's .text
    bytes, the spread of the repeated measurements, and whether base and
    head wrote the same output;
  * a gated metric whose repeated measurements spread by more than
    --max-spread is not a valid measurement: the guard fails with exit
    status 2 rather than judge noise.

Base and head run on the same machine, interleaved, in the same job, so no
stored baseline is involved. Wall time against the C++ oracle is measured by
rn_bench.py on a quiet machine. Exit status: 0 pass, 1 regression, 2 the
measurement could not be made as ADR-0011 requires.
"""

from __future__ import annotations

import argparse
import json
import os
import statistics
import sys
from pathlib import Path

import rn_layout
import rn_measure as m

TOOLS = ("llvm-as-rust", "llvm-dis-rust")
RSS = "peak RSS KiB"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--base-bin", type=Path, required=True, help="tools built from the base revision")
    parser.add_argument("--head-bin", type=Path, required=True, help="tools built from the head revision")
    parser.add_argument("--llvm-as", type=Path, required=True,
                        help="C++ llvm-as that writes the bitcode input of the llvm-dis case")
    parser.add_argument("--inputs-dir", type=Path, default=m.REPO_ROOT / "build/bench-corpus")
    parser.add_argument("--input", action="append", dest="inputs",
                        help="an input of the manifest (repeatable); default: every `guard` input")
    parser.add_argument("--valgrind", default=os.environ.get("VALGRIND", "valgrind"))
    parser.add_argument("--runs", type=int, default=3, help="cachegrind runs per side and case")
    parser.add_argument("--rss-runs", type=int, default=3, help="peak RSS runs per side and case")
    parser.add_argument("--heap-runs", type=int, default=2, help="DHAT runs per side and case")
    parser.add_argument("--tolerance", type=float, default=0.01,
                        help="for instructions and peak heap (default 1%%)")
    parser.add_argument("--rss-tolerance", type=float, default=0.03,
                        help="for peak RSS (default 3%%)")
    parser.add_argument("--max-spread", type=float, default=0.005,
                        help="largest relative spread of a gated metric's repeats (default 0.5%%)")
    parser.add_argument("--base-revision", default="", help="the base's commit, for the report")
    parser.add_argument("--json", type=Path, help="write the full report, with every sample, here")
    parser.add_argument("--markdown", type=Path, help="write a summary table here (appended)")
    args = parser.parse_args()
    if min(args.runs, args.rss_runs, args.heap_runs) < 1:
        parser.error("--runs, --heap-runs and --rss-runs must be at least 1")

    try:
        m.aslr_off_prefix()
        names = args.inputs or [entry["name"] for entry in m.load_manifest() if entry.get("guard")]
        inputs = m.materialize(names, args.inputs_dir)
        report = guard(args, inputs)
    except (m.MeasurementError, OSError) as error:
        return m.fail("rn_perf_guard", error)

    # A manifest without its marks must not turn the guard into a no-op.
    for metric in ("instructions", "peak heap bytes", RSS):
        if not args.inputs and not any(c["gated"] and c["metric"] == metric for c in report["cases"]):
            return m.fail("rn_perf_guard", m.MeasurementError(
                f"no input gates {metric}: check `guard` and `rss_gate` in {m.MANIFEST.name}"))
    regressions = [case for case in report["cases"] if case["regression"]]
    invalid = [case for case in report["cases"] if case["invalid"]]
    print_table(report)
    for case in invalid:
        print(f"INVALID {case['input']} {case['tool']} {case['metric']}: repeats spread "
              f"{100 * max(case['base_spread'], case['head_spread']):.2f}% (> {100 * args.max_spread:.2f}%): "
              + "; ".join(f"{side} " + ", ".join(f"{value:,.0f}" for value in case[f"{side}_samples"])
                          for side in ("base", "head")))
    for case in regressions:
        print(f"PERF-REGRESSION {case['input']} {case['tool']}: {case['metric']} "
              f"{case['base']:,.0f} -> {case['head']:,.0f} ({100 * case['change']:+.2f}%)")
    verdict = "INVALID" if invalid else ("FAIL" if regressions else "PASS")
    report["verdict"] = verdict
    gated = sum(1 for case in report["cases"] if case["gated"])
    print(f"rn_perf_guard: {verdict}: {len(regressions)} regressions (beyond "
          f"{100 * args.tolerance:g}% for instructions and heap, {100 * args.rss_tolerance:g}% "
          f"for peak RSS on the rss_gate inputs), {len(invalid)} invalid measurements, "
          f"{gated} gated values")
    if args.json:
        args.json.parent.mkdir(parents=True, exist_ok=True)
        args.json.write_text(json.dumps(report, indent=1, default=str) + "\n")
    if args.markdown:
        args.markdown.parent.mkdir(parents=True, exist_ok=True)
        with open(args.markdown, "a") as out:
            out.write(markdown(report))
    return 2 if invalid else (1 if regressions else 0)


def guard(args, inputs: dict[str, dict]) -> dict:
    report = {
        "schema": 2,
        "generated_by": "utils/rust-native/rn_perf_guard.py",
        "method": "docs/rust-native/adr/0011-performance-evidence.md",
        "revision": {**m.revision(), "base": args.base_revision},
        "environment": m.environment(args.valgrind),
        "settings": {"runs": args.runs, "heap_runs": args.heap_runs, "rss_runs": args.rss_runs,
                     "tolerance": args.tolerance, "rss_tolerance": args.rss_tolerance,
                     "max_spread": args.max_spread, "pin": "taskset -c 0",
                     "aslr": " ".join(m.aslr_off_prefix())},
        "binaries": {},
        "laid_out": {side: rn_layout.is_laid_out(bin_dir, TOOLS)
                     for side, bin_dir in (("base", args.base_bin), ("head", args.head_bin))},
        "inputs": {name: {k: (str(v) if k == "path" else v) for k, v in info.items()}
                   for name, info in inputs.items()},
        "cases": [],
        "outputs": [],
    }
    with m.tool_directory("rn-perf-guard-") as tmp:
        work = Path(tmp)
        sides = {side: m.copy_tools(bin_dir, work / side, TOOLS)
                 for side, bin_dir in (("base", args.base_bin), ("head", args.head_bin))}
        for tool in TOOLS:
            report["binaries"][tool] = {
                side: {"sha256": m.sha256(sides[side][tool]), "text_bytes": m.text_bytes(sides[side][tool])}
                for side in sides
            }
        for name, info in inputs.items():
            source = info["path"]
            bitcode = work / f"{name}.bc"
            m.run_checked([str(args.llvm_as), str(source), "-o", str(bitcode)])
            for tool, input_path in (("llvm-as-rust", source), ("llvm-dis-rust", bitcode)):
                def command(side: str, output: str) -> list[str]:
                    return [str(sides[side][tool]), str(input_path), "-o", output]

                # Same output? Reported: a performance change next to an
                # output change compares different work.
                outputs = {}
                for side in sides:
                    path = work / f"{side}-{name}-{tool}.out"
                    m.run_checked(command(side, str(path)))
                    outputs[side] = path.read_bytes()
                report["outputs"].append({"input": name, "tool": tool,
                                          "same": outputs["base"] == outputs["head"]})
                for metric, measure, runs, summarize, tolerance in (
                    ("instructions", lambda c: m.instructions(args.valgrind, c), args.runs,
                     statistics.median, args.tolerance),
                    ("peak heap bytes", lambda c: m.heap_peak_bytes(args.valgrind, c), args.heap_runs,
                     statistics.median, args.tolerance),
                    (RSS, m.peak_rss_kib, args.rss_runs, min, args.rss_tolerance),
                ):
                    samples = {"base": [], "head": []}
                    for _ in range(runs):
                        # Interleaved: drift over the job affects both alike.
                        for side in ("base", "head"):
                            samples[side].append(measure(command(side, os.devnull)))
                    base, head = summarize(samples["base"]), summarize(samples["head"])
                    change = head / base - 1
                    base_spread, head_spread = m.spread(samples["base"]), m.spread(samples["head"])
                    gated = metric != RSS or bool(inputs[name].get("rss_gate"))
                    report["cases"].append({
                        "input": name, "tool": tool, "metric": metric,
                        "base": base, "head": head, "change": change,
                        "base_samples": samples["base"], "head_samples": samples["head"],
                        "base_spread": base_spread, "head_spread": head_spread,
                        "tolerance": tolerance,
                        "gated": gated,
                        "invalid": gated and max(base_spread, head_spread) > args.max_spread,
                        "regression": gated and change > tolerance,
                    })
    return report


def print_table(report: dict) -> None:
    print(f"{'input':<20}{'tool':<15}{'metric':<16}{'base':>16}{'head':>16}{'change':>9}")
    for tool, sides in report["binaries"].items():
        base, head = sides["base"]["text_bytes"], sides["head"]["text_bytes"]
        print(f"{'(binary)':<20}{tool:<15}{'.text bytes':<16}{base:>16,}{head:>16,}"
              f"{100 * (head / base - 1):>+8.2f}%  (reported, not gated)")
    for case in report["cases"]:
        flag = "  REGRESSION" if case["regression"] else ""
        flag += "  INVALID" if case["invalid"] else ""
        flag += "" if case["gated"] else "  (reported, not gated)"
        print(f"{case['input']:<20}{case['tool']:<15}{case['metric']:<14}{case['base']:>16,.0f}"
              f"{case['head']:>16,.0f}{100 * case['change']:>+8.2f}%{flag}")
    changed = [f"{o['input']}/{o['tool']}" for o in report["outputs"] if not o["same"]]
    if changed:
        print(f"output differs between base and head (reported): {', '.join(changed)}")
    for note in notes(report):
        print(note)


SAME_BINARIES = ("base and head are the same binaries: right for a change outside the tools' code, "
                 "and otherwise a stale build")


def notes(report: dict) -> list[str]:
    """What a reader must know about the two builds."""
    found = []
    if all(sides["base"]["sha256"] == sides["head"]["sha256"] for sides in report["binaries"].values()):
        found.append(SAME_BINARIES)
    laid_out = report["laid_out"]
    if laid_out["base"] != laid_out["head"]:
        side = "base" if laid_out["base"] else "head"
        found.append(f"only the {side} is laid out by rn_layout.py: the change includes the layout")
    return found


def markdown(report: dict) -> str:
    lines = [
        "## Perf guard (ADR-0011)",
        "",
        f"Base `{report['revision']['base'] or '?'}`, head `{report['revision']['head'][:12]}`"
        f"{' (with uncommitted changes)' if report['revision']['dirty'] else ''}, upstream "
        f"`{report['revision']['upstream_base'][:12] or '?'}`.",
        "",
        f"**{report.get('verdict', '?')}**. Instructions (median of {report['settings']['runs']} "
        f"cachegrind runs) and peak heap (median of {report['settings']['heap_runs']} DHAT runs) fail "
        f"above +{100 * report['settings']['tolerance']:g}%; peak RSS (minimum of "
        f"{report['settings']['rss_runs']} runs, fresh copies on a tmpfs, ASLR off) above "
        f"+{100 * report['settings']['rss_tolerance']:g}% on the inputs marked `rss_gate`; on the "
        "others it is reported only. One CPU.",
        "",
        "| input | tool | metric | base | head | change | spread base / head |",
        "| --- | --- | --- | ---: | ---: | ---: | ---: |",
    ]
    for case in report["cases"]:
        mark = " **regression**" if case["regression"] else ""
        mark += " **invalid**" if case["invalid"] else ""
        mark += "" if case["gated"] else " (not gated)"
        lines.append(f"| {case['input']} | {case['tool']} | {case['metric']} | {case['base']:,.0f} | "
                     f"{case['head']:,.0f} | {100 * case['change']:+.2f}%{mark} | "
                     f"{100 * case['base_spread']:.2f}% / {100 * case['head_spread']:.2f}% |")
    lines += ["", "| tool | .text bytes base | head | change (reported) |", "| --- | ---: | ---: | ---: |"]
    for tool, sides in report["binaries"].items():
        base, head = sides["base"]["text_bytes"], sides["head"]["text_bytes"]
        lines.append(f"| {tool} | {base:,} | {head:,} | {100 * (head / base - 1):+.2f}% |")
    lines += ["", "| input | bytes | sha256 | about |", "| --- | ---: | --- | --- |"]
    for name, info in report["inputs"].items():
        lines.append(f"| {name} | {info['bytes']:,} | `{info['sha256'][:16]}` | {info['about']} |")
    for note in notes(report):
        lines += ["", f"Note: {note}."]
    changed = [f"{o['input']}/{o['tool']}" for o in report["outputs"] if not o["same"]]
    lines += ["", f"Output differs between base and head: {', '.join(changed) if changed else 'none'}.", ""]
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    sys.exit(main())
