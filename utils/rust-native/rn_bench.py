#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Full benchmark: llvm-rs tools against the same-revision C++ oracle.

ADR-0011 defines the method; in short, for every input of
bench-inputs/manifest.json (or --input), both tools (llvm-as, and llvm-dis
on the bitcode C++ llvm-as writes), C++ and every --rust build:

 1. validity: the Rust output must equal C++'s (llvm-as: both bitcode files
    printed by C++ llvm-dis; llvm-dis: the text), or the row is INVALID and
    no number of it counts;
 2. wall and CPU time: --warmup, then --rounds rounds that run every side
    once in a seeded random order, pinned to CPU 0; median, min, max; the
    speedup is C++'s median over Rust's, with a 95% bootstrap interval;
 3. peak RSS: fresh copies, ASLR off, counted from the page tables, minimum
    of --rss-runs (deterministic);
 4. instructions (cachegrind) and peak heap (DHAT t-gmax), deterministic.

The ADR-0007 gate (mixed-1000: at least 2.0x faster, at most 0.5x the RSS)
is judged on the conservative end of the interval: PASS when its lower
bound reaches 2.0, FAIL when its upper bound is below, INCONCLUSIVE between.
A run on a machine that other programs loaded, or with more than 10% of
samples that waited (wall above 1.5x CPU), gives no wall-time verdict. A
build that fails on an input is INVALID there; the rest is still measured.

--json writes every sample; --markdown a report for review; --update writes
both to docs/rust-native/status/perf-baseline.{json,md}, and refuses a run
that must not be quoted: changed files, settings or inputs, an INVALID row, or
no wall-time verdict. Exit status: 0 measured (whatever the verdict), 2 not
measurable as ADR-0011 requires, or --update refused.
"""

from __future__ import annotations

import argparse
import json
import os
import random
import statistics
import sys
from datetime import datetime, timezone
from pathlib import Path

import rn_layout
import rn_measure as m

TOOLS = {"assemble": ("llvm-as", "llvm-as-rust"), "disassemble": ("llvm-dis", "llvm-dis-rust")}
STATUS = m.REPO_ROOT / "docs/rust-native/status"
GATE_SPEEDUP, GATE_RSS = 2.0, 0.5


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--oracle-bin", type=Path, default=m.REPO_ROOT / "build/oracle-perf-layout",
                        help="llvm-as and llvm-dis of build/oracle-perf, laid out by rn_layout.py")
    parser.add_argument("--oracle-build", type=Path, default=m.REPO_ROOT / "build/oracle-perf",
                        help="the oracle's build directory, for its CMake settings")
    parser.add_argument("--rust", action="append", metavar="LABEL=DIR", required=True,
                        help="an llvm-rs build to measure (repeatable); the last one is judged")
    parser.add_argument("--rust-profile", default="dist")
    parser.add_argument("--inputs-dir", type=Path, default=m.REPO_ROOT / "build/bench-corpus")
    parser.add_argument("--input", action="append", dest="inputs", help="default: every input")
    parser.add_argument("--rounds", type=int, default=31)
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument("--rss-runs", type=int, default=5)
    parser.add_argument("--seed", type=int, default=20261216)
    parser.add_argument("--valgrind", default=os.environ.get("VALGRIND", "valgrind"))
    parser.add_argument("--no-valgrind", action="store_true", help="skip instructions and heap")
    parser.add_argument("--max-load", type=float, default=0.5,
                        help="largest 1-minute load average from other programs for a wall-time "
                             "verdict; the benchmark itself adds 1")
    parser.add_argument("--json", type=Path)
    parser.add_argument("--markdown", type=Path)
    parser.add_argument("--update", action="store_true",
                        help="write docs/rust-native/status/perf-baseline.{json,md}")
    defaults = parser.parse_args(["--rust", "head=."])
    args = parser.parse_args()
    if args.rounds < 5 or args.rss_runs < 1:
        parser.error("--rounds must be at least 5 and --rss-runs at least 1")
    builds = []
    for spec in args.rust:
        label, _, directory = spec.partition("=")
        if not directory:
            parser.error(f"--rust {spec}: expected LABEL=DIR")
        builds.append((label, Path(directory)))

    try:
        m.aslr_off_prefix()
        inputs = m.materialize(args.inputs, args.inputs_dir)
        report = bench(args, builds, inputs)
    except (m.MeasurementError, OSError) as error:
        return m.fail("rn_bench", error)

    text = markdown(report)
    print(text)
    outputs = []
    refused = not_quotable(args, defaults, report) if args.update else []
    if args.update and not refused:
        outputs += [(STATUS / "perf-baseline.json", None), (STATUS / "perf-baseline.md", text)]
    if args.json:
        outputs.append((args.json, None))
    if args.markdown:
        outputs.append((args.markdown, text))
    for path, content in outputs:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content if content is not None else json.dumps(report, indent=1, default=str) + "\n")
        print(f"rn_bench: wrote {path}")
    if refused:
        print("rn_bench: --update refused, status/ is unchanged:", file=sys.stderr)
        for reason in refused:
            print(f"  {reason}", file=sys.stderr)
        return 2
    return 0


def not_quotable(args, defaults, report: dict) -> list[str]:
    """Why this run may not become status/perf-baseline.*, the one source
    documents quote (rule R4)."""
    reasons = []
    if report["revision"]["dirty"]:
        reasons.append("the tree has uncommitted changes")
    if args.inputs:
        reasons.append("--input: not every input was measured")
    for name in ("rounds", "warmup", "rss_runs", "seed", "no_valgrind", "max_load"):
        if getattr(args, name) != getattr(defaults, name):
            reasons.append(f"--{name.replace('_', '-')} is not the default")
    for label, build in report["builds"].items():
        if not build["laid_out"]:
            reasons.append(f"the {label} tools are not laid out as they ship (rn_layout.py)")
    judged = [label for label in report["builds"] if label != "C++"][-1]
    for row in report["rows"]:
        if not row["sides"][judged]["valid"]:
            reasons.append(f"{row['input']} {row['task']} is INVALID for {judged}")
    if not report["adr_0007"]["verdicts"]:
        reasons.append("no input was judged against ADR-0007")
    for verdict in report["adr_0007"]["verdicts"]:
        if verdict["speed_verdict"].startswith("NO VERDICT"):
            reasons.append(f"{verdict['input']} {verdict['task']}: {verdict['speed_verdict']}")
    return reasons


def oracle_settings(build: Path) -> dict:
    wanted = ("CMAKE_BUILD_TYPE", "CMAKE_CXX_COMPILER", "CMAKE_CXX_FLAGS", "LLVM_ENABLE_ASSERTIONS",
              "LLVM_ENABLE_LTO", "BUILD_SHARED_LIBS", "LLVM_LINK_LLVM_DYLIB")
    settings = {}
    try:
        for line in (build / "CMakeCache.txt").read_text().splitlines():
            key = line.split(":", 1)[0]
            if key in wanted and "=" in line:
                settings[key] = line.split("=", 1)[1]
    except OSError:
        settings["error"] = f"no CMakeCache.txt in {build}"
    if "CMAKE_CXX_COMPILER" in settings:
        settings["cxx_version"] = m.tool_version([settings["CMAKE_CXX_COMPILER"], "--version"])
    return settings


def bench(args, builds: list[tuple[str, Path]], inputs: dict[str, dict]) -> dict:
    rng = random.Random(args.seed)
    # Before the first run the benchmark adds nothing; later it keeps one
    # CPU busy, which is a load of 1 by itself.
    foreign_load = os.getloadavg()[0]
    report = {
        "schema": 2,
        "generated_by": "utils/rust-native/rn_bench.py",
        "method": "docs/rust-native/adr/0011-performance-evidence.md",
        "date_utc": datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M"),
        "revision": m.revision(),
        "environment": m.environment(None if args.no_valgrind else args.valgrind),
        "settings": {"rounds": args.rounds, "warmup": args.warmup, "rss_runs": args.rss_runs,
                     "seed": args.seed, "pin": "taskset -c 0", "aslr": " ".join(m.aslr_off_prefix()),
                     "interval": "95% percentile bootstrap, 4000 resamples, of median(C++)/median(Rust)"},
        "builds": {"C++": {"dir": str(args.oracle_bin), "cmake": oracle_settings(args.oracle_build),
                           "laid_out": rn_layout.is_laid_out(args.oracle_bin, rn_layout.CXX_TOOLS)}},
        "inputs": {name: {k: (str(v) if k == "path" else v) for k, v in info.items()}
                   for name, info in inputs.items()},
        "rows": [],
    }
    report["environment"]["rustc"] = m.tool_version(["rustc", "--version"])
    with m.tool_directory("rn-bench-") as tmp:
        work = Path(tmp)
        sides = {"C++": m.copy_tools(args.oracle_bin, work / "cpp", ("llvm-as", "llvm-dis"))}
        for label, directory in builds:
            sides[label] = m.copy_tools(directory, work / f"rust-{label}", ("llvm-as-rust", "llvm-dis-rust"))
            report["builds"][label] = {"dir": str(directory), "profile": args.rust_profile,
                                       "laid_out": rn_layout.is_laid_out(directory, rn_layout.RUST_TOOLS)}
        for label, tools in sides.items():
            report["builds"][label]["binaries"] = {
                tool: {"sha256": m.sha256(path), "text_bytes": m.text_bytes(path)} for tool, path in tools.items()}

        for name, info in inputs.items():
            source = info["path"]
            bitcode = work / f"{name}.bc"
            m.run_checked([str(sides["C++"]["llvm-as"]), str(source), "-o", str(bitcode)])
            reference = {"assemble": work / f"{name}.cpp.ll", "disassemble": work / f"{name}.cpp.dis.ll"}
            m.run_checked([str(args.oracle_bin / "llvm-dis"), str(bitcode), "-o", str(reference["assemble"])])
            m.run_checked([str(sides["C++"]["llvm-dis"]), str(bitcode), "-o", str(reference["disassemble"])])
            for task, (cpp_tool, rust_tool) in TOOLS.items():
                input_path = source if task == "assemble" else bitcode
                commands = {}
                for label, tools in sides.items():
                    tool = tools[cpp_tool if label == "C++" else rust_tool]
                    commands[label] = [str(tool), str(input_path), "-o"]
                row = {"input": name, "task": task, "sides": {}}
                for label in sides:
                    side = row["sides"][label] = {"valid": True}
                    if label == "C++":
                        continue
                    try:
                        side["valid"] = valid(task, commands[label], reference[task], args.oracle_bin, work)
                    except m.MeasurementError as error:
                        # An older revision may not read every input: its
                        # row is INVALID, the others are still measured.
                        side.update(valid=False, error=str(error))
                        del commands[label]
                measure_row(args, rng, commands, row)
                report["rows"].append(row)
                foreign_load = max(foreign_load, os.getloadavg()[0] - 1.0)
                print(f"rn_bench: {name} {task} done", file=sys.stderr)
    report["environment"]["foreign_load_max"] = round(foreign_load, 2)
    judge(report, builds[-1][0], args.max_load)
    return report


def valid(task: str, command: list[str], reference: Path, oracle_bin: Path, work: Path) -> bool:
    """The Rust output equals C++'s, as ADR-0011 compares them."""
    out = work / "check.out"
    m.run_checked([*command, str(out)])
    if task == "assemble":
        text = work / "check.ll"
        m.run_checked([str(oracle_bin / "llvm-dis"), str(out), "-o", str(text)])
        out = text
    return m.normalized_ir(out.read_text()) == m.normalized_ir(reference.read_text())


def measure_row(args, rng: random.Random, commands: dict[str, list[str]], row: dict) -> None:
    labels = list(commands)
    for _ in range(args.warmup):
        for label in labels:
            m.time_sample([*commands[label], os.devnull])
    wall = {label: [] for label in labels}
    cpu = {label: [] for label in labels}
    order_log = []
    for _ in range(args.rounds):
        order = labels[:]
        rng.shuffle(order)
        order_log.append(order)
        for label in order:
            w, c = m.time_sample([*commands[label], os.devnull])
            wall[label].append(w)
            cpu[label].append(c)
    for label in labels:
        side = row["sides"][label]
        side["wall_ms_samples"] = [round(v, 3) for v in wall[label]]
        side["cpu_ms_samples"] = [round(v, 3) for v in cpu[label]]
        side["wall_ms"] = summary(wall[label])
        side["cpu_ms"] = summary(cpu[label])
        side["waited_samples"] = sum(1 for w, c in zip(wall[label], cpu[label]) if w > 1.5 * max(c, 1.0))
        rss = [m.peak_rss_kib([*commands[label], os.devnull]) for _ in range(args.rss_runs)]
        side["peak_rss_kib"] = min(rss)
        side["peak_rss_spread"] = m.spread(rss)
        if not args.no_valgrind:
            side["instructions"] = m.instructions(args.valgrind, [*commands[label], os.devnull])
            side["heap_peak_bytes"] = m.heap_peak_bytes(args.valgrind, [*commands[label], os.devnull])
    row["round_orders"] = order_log
    cpp = row["sides"]["C++"]
    for label in labels[1:]:
        side = row["sides"][label]
        point, low, high = m.median_ratio_ci(wall["C++"], wall[label], seed=args.seed)
        side["speedup"] = {"median": point, "ci95": [low, high]}
        side["rss_ratio"] = side["peak_rss_kib"] / cpp["peak_rss_kib"]
        if not args.no_valgrind:
            side["instructions_ratio"] = side["instructions"] / cpp["instructions"]
            side["heap_ratio"] = side["heap_peak_bytes"] / cpp["heap_peak_bytes"]


def summary(values: list[float]) -> dict:
    median = statistics.median(values)
    mad = statistics.median(abs(v - median) for v in values)
    return {"median": round(median, 3), "min": round(min(values), 3), "max": round(max(values), 3),
            "mad": round(mad, 3)}


def judge(report: dict, label: str, max_load: float) -> None:
    """The ADR-0007 gate, judged as ADR-0011 says, for the judged build."""
    gates = [name for name, info in report["inputs"].items() if info.get("adr_0007_gate")]
    loaded = report["environment"]["foreign_load_max"] > max_load
    verdicts = []
    for row in report["rows"]:
        if row["input"] not in gates:
            continue
        side, cpp = row["sides"][label], row["sides"]["C++"]
        if "error" in side:
            verdicts.append({"input": row["input"], "task": row["task"], "build": label,
                             "speed_verdict": "INVALID (the tool failed)", "rss_verdict": "INVALID"})
            continue
        waited = (side["waited_samples"] + cpp["waited_samples"]) / (2 * len(side["wall_ms_samples"]))
        low, high = side["speedup"]["ci95"]
        if not side["valid"]:
            speed = rss = "INVALID (output differs from C++)"
        else:
            reasons = []
            if loaded:
                reasons.append(f"other programs' load average {report['environment']['foreign_load_max']}"
                               f" > {max_load}")
            if waited > 0.10:
                reasons.append(f"{100 * waited:.0f}% of samples waited on something other than the CPU")
            if reasons:
                speed = f"NO VERDICT ({'; '.join(reasons)})"
            elif low >= GATE_SPEEDUP:
                speed = "PASS"
            elif high < GATE_SPEEDUP:
                speed = "FAIL"
            else:
                speed = "INCONCLUSIVE"
            rss = "PASS" if side["rss_ratio"] <= GATE_RSS else "FAIL"
        verdicts.append({"input": row["input"], "task": row["task"], "build": label,
                         "speedup": side["speedup"], "speed_verdict": speed,
                         "rss_ratio": side["rss_ratio"], "rss_verdict": rss})
    report["adr_0007"] = {"thresholds": {"speedup_at_least": GATE_SPEEDUP, "rss_ratio_at_most": GATE_RSS},
                          "verdicts": verdicts}


def markdown(report: dict) -> str:
    labels = [label for label in report["builds"] if label != "C++"]
    env, rev = report["environment"], report["revision"]
    out = [
        "# llvm-rs vs C++ LLVM: full benchmark",
        "",
        f"Generated by `{report['generated_by']}` on {report['date_utc']} UTC from revision "
        f"`{rev['head'][:12]}`{' (with uncommitted changes)' if rev['dirty'] else ''}, upstream "
        f"`{rev['upstream_base'][:12]}`. Method: `{report['method']}`. Every sample is in the JSON "
        "next to this file.",
        "",
        "## ADR-0007 gate",
        "",
        f"Judged build: `{labels[-1]}`. Speed passes when the lower end of the 95% interval of "
        f"the speedup is at least {GATE_SPEEDUP}x; peak RSS when Rust/C++ is at most {GATE_RSS}.",
        "",
        "| input | task | speedup (95% interval) | speed | RSS Rust/C++ | RSS |",
        "| --- | --- | ---: | --- | ---: | --- |",
    ]
    for v in report["adr_0007"]["verdicts"]:
        if "speedup" not in v:
            out.append(f"| {v['input']} | {v['task']} | - | **{v['speed_verdict']}** | - | "
                       f"**{v['rss_verdict']}** |")
            continue
        low, high = v["speedup"]["ci95"]
        out.append(f"| {v['input']} | {v['task']} | {v['speedup']['median']:.2f}x ({low:.2f}-{high:.2f}) | "
                   f"**{v['speed_verdict']}** | {v['rss_ratio']:.2f} | **{v['rss_verdict']}** |")
    out += ["", "## Results", "",
            "Wall time: median of the rounds, milliseconds. Speedup: C++ median / Rust median, with "
            "its 95% interval. RSS, instructions, heap: Rust / C++ (below 1 is better for Rust).", ""]
    header = "| input | task | C++ wall ms |"
    rule = "| --- | --- | ---: |"
    for label in labels:
        header += f" {label} wall ms | speedup | RSS | instr. | heap | valid |"
        rule += " ---: | ---: | ---: | ---: | ---: | --- |"
    out += [header, rule]
    for row in report["rows"]:
        cpp = row["sides"]["C++"]
        line = f"| {row['input']} | {row['task']} | {cpp['wall_ms']['median']:.1f} |"
        for label in labels:
            side = row["sides"][label]
            if "error" in side:
                line += " - | - | - | - | - | **NO** (the tool failed) |"
                continue
            low, high = side["speedup"]["ci95"]
            instr = f"{side['instructions_ratio']:.2f}" if "instructions_ratio" in side else "-"
            heap = f"{side['heap_ratio']:.2f}" if "heap_ratio" in side else "-"
            line += (f" {side['wall_ms']['median']:.1f} | {side['speedup']['median']:.2f}x "
                     f"({low:.2f}-{high:.2f}) | {side['rss_ratio']:.2f} | {instr} | {heap} | "
                     f"{'yes' if side['valid'] else '**NO**'} |")
        out.append(line)
    out += ["", "## Absolute values", "",
            "| input | task | build | wall ms median (min-max) | CPU ms | peak RSS KiB | instructions | "
            "peak heap bytes |", "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |"]
    for row in report["rows"]:
        for label, side in row["sides"].items():
            if "error" in side:
                continue
            w = side["wall_ms"]
            out.append(f"| {row['input']} | {row['task']} | {label} | {w['median']:.1f} "
                       f"({w['min']:.1f}-{w['max']:.1f}) | {side['cpu_ms']['median']:.1f} | "
                       f"{side['peak_rss_kib']:,} | {side.get('instructions', 0):,} | "
                       f"{side.get('heap_peak_bytes', 0):,} |")
    out += ["", "## Inputs", "", "| input | bytes | sha256 | generator | about |", "| --- | ---: | --- | --- | --- |"]
    for name, info in report["inputs"].items():
        out.append(f"| {name} | {info['bytes']:,} | `{info['sha256'][:16]}` | `{info['generator']}` | "
                   f"{info['about']} |")
    out += ["", "## Builds", "", "| build | tool | sha256 | .text bytes |", "| --- | --- | --- | ---: |"]
    for label, build in report["builds"].items():
        for tool, binary in build["binaries"].items():
            out.append(f"| {label} | {tool} | `{binary['sha256'][:16]}` | {binary['text_bytes']:,} |")
    cmake = report["builds"]["C++"].get("cmake", {})
    out += ["", f"C++: {', '.join(f'{k}={v}' for k, v in sorted(cmake.items()))}.",
            f"Rust profile: `{report['builds'][labels[-1]].get('profile', '?')}`.",
            "Laid out by `rn_layout.py`: " + ", ".join(
                f"{label} {'yes' if build['laid_out'] else '**no**'}"
                for label, build in report["builds"].items()) + ".", "",
            "## Environment", ""]
    for key, value in env.items():
        out.append(f"- {key}: {value}")
    s = report["settings"]
    out += ["", f"Settings: {s['warmup']} warmups and {s['rounds']} rounds per side, random order per "
            f"round (seed {s['seed']}); peak RSS minimum of {s['rss_runs']} runs; `{s['pin']}`; "
            f"`{s['aslr']}`.", ""]
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    sys.exit(main())
