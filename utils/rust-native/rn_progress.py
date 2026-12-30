#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""How far the open milestone of docs/rust-native/ROADMAP.md is.

The report has the exit gate of that milestone, condition by condition, with
what the files in docs/rust-native/status say about each:

  met           the evidence shows that the condition holds
  open          the evidence shows that it does not
  enforced      a required check enforces it, but no result is recorded here
  not measured  no file has evidence that counts

There is no score. The conditions have no common unit, and weights for them
would be an opinion with a decimal point (rule R4). For the same reason a
directory that exists is not evidence that what belongs into it is done.

The report depends on files of the repository only: the status files, the port
map, the roadmap, and the workflow and ruleset that define the required
differential check, not the code.

  rn_progress.py [--update | --check]

prints the report, writes it to docs/rust-native/status/progress.md, or fails
if that file is not the report for this tree. `cargo xtask` writes it after
each command that records a status file. Two branches that each record one can
merge without a conflict into counts that are too low. So `cargo xtask ci`
only warns about an old report, which the next such command repairs: a gate
would stop every pull request for it.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import tomllib
from collections import Counter
from pathlib import Path

from rn_lit import PASSING

REPO_ROOT = Path(__file__).resolve().parents[2]
DOCS = "docs/rust-native"
REPORT = f"{DOCS}/status/progress.md"

# The owner closes a milestone. Then the next one goes here, with a rule in
# EVIDENCE for each condition of its exit gate.
OPEN_MILESTONE = "M1"

MET, OPEN, ENFORCED, NOT_MEASURED = "met", "open", "enforced", "not measured"
NOT_RUN = {"UNSUPPORTED", "SKIPPED", "EXCLUDED"}
# The states of rn_sweep.py, for a reader who does not know them.
SWEEP_STATES = {
    "text": "print another text",
    "message": "fail with another message",
    "accepts": "fail only in C++",
    "rejects": "fail only in llvm-rs",
    "crash": "crash llvm-rs",
}


class ProgressError(Exception):
    """A file does not have what the report needs."""


def read(root: Path, path: str) -> str:
    try:
        return (root / path).read_text(encoding="utf-8")
    except FileNotFoundError:
        raise ProgressError(f"{path} is missing") from None


def find(pattern: str, text: str, path: str) -> re.Match:
    match = re.search(pattern, text, re.MULTILINE | re.DOTALL)
    if match is None:
        raise ProgressError(f"{path} has nothing that matches {pattern!r}")
    return match


def share(part: int, whole: int) -> str:
    """A percentage that is 100.0% only for all of them."""
    if part > whole:
        raise ProgressError(f"count {part} is larger than its total {whole}")
    percent = 100 * part / whole if whole else 0.0
    return f"{percent if part == whole else min(percent, 99.9):.1f}%"


def milestones(roadmap: str) -> dict[str, str]:
    names = dict(re.findall(r"^\| (M\d+) \| ([^|]+) \|", roadmap, re.MULTILINE))
    if OPEN_MILESTONE not in names:
        raise ProgressError(f"the table of milestones in ROADMAP.md has no {OPEN_MILESTONE}")
    return names


def exit_gate(roadmap: str, milestone: str) -> list[str]:
    """The conditions, in the words of the roadmap."""
    section = find(rf"^## {milestone}: .*?(?=^## |\Z)", roadmap, "ROADMAP.md")[0]
    gate = find(r"^- \*\*Exit gate:\*\*(.*?)(?=^- \*\*|\Z)", section, "ROADMAP.md")[1]
    conditions = re.split(r"^  - ", gate, flags=re.MULTILINE)[1:]
    if not conditions:
        raise ProgressError(f"ROADMAP.md has no list of conditions for {milestone}")
    return [" ".join(condition.split()).rstrip(";.") for condition in conditions]


def lit_ledger(root: Path) -> dict:
    return json.loads(read(root, f"{DOCS}/status/lit-ledger.json"))


def lit_suites(ledger: dict) -> dict[str, Counter]:
    """Tests that run a Rust tool: how many pass, fail and did not run.

    The tests are LLVM's, unchanged (rule R1), so that an XFAIL is one that
    LLVM itself expects to fail."""
    suites = {suite: Counter() for suite in ledger["suites"]}
    for name, test in ledger["tests"].items():
        if test["rust"]:
            code = test["code"]
            kind = "pass" if code in PASSING else "not run" if code in NOT_RUN else "fail"
            suite = next((suite for suite in suites if name.startswith(f"{suite}/")), None)
            if suite is None:
                raise ProgressError(f"lit-ledger.json has a test outside its suites: {name}")
            suites[suite][kind] += 1
    return suites


def lit(root: Path, condition: str) -> tuple[str, str]:
    suites = lit_suites(lit_ledger(root))
    missing = [suite for suite in re.findall(r"`([\w/]+)/`", condition) if not suites.get(suite)]
    total = sum(suites.values(), Counter())
    evidence = (f"{total['pass']:,} of {total.total():,} pass or are XFAIL, {total['fail']:,} fail, "
                f"{total['not run']:,} did not run (`lit-ledger.json`)")
    if missing:
        evidence += f"; no test of {', '.join(missing)}"
    if total["fail"] or total["not run"]:
        return OPEN, evidence
    if missing or not total["pass"]:
        return NOT_MEASURED, evidence
    return MET, evidence


def workflow_jobs(workflow: str) -> dict[str, str]:
    """The body of each job in a workflow, by job name."""
    return dict(re.findall(r"^  ([\w-]+):\n(.*?)(?=^  [\w-]+:|\Z)", workflow, re.MULTILINE | re.DOTALL))


def differential(root: Path, _condition: str) -> tuple[str, str]:
    workflow = read(root, ".github/workflows/rn-oracle-gates.yml")
    ruleset = json.loads(read(root, "utils/rust-native/rulesets/rust-native.json"))
    required = {check["context"] for rule in ruleset["rules"]
                if rule["type"] == "required_status_checks"
                for check in rule["parameters"]["required_status_checks"]}
    jobs = workflow_jobs(workflow)
    diff_jobs = {name for name, body in jobs.items()
                 if re.search(r"^ +run: cargo xtask diff$", body, re.MULTILINE)}
    gate = jobs.get("oracle-gates", "")
    needs = re.search(r"^    needs: (?:\[(.*?)\]|(\S+))\s*$", gate, re.MULTILINE)
    dependencies = set()
    if needs:
        names = needs.group(1).split(",") if needs.group(1) else [needs.group(2)]
        dependencies = {name.strip() for name in names}
    if "oracle-gates" in required and ("oracle-gates" in diff_jobs or dependencies & diff_jobs):
        return ENFORCED, ("the required check `oracle-gates` depends on a job that runs "
                          "`cargo xtask diff`; no file records the result for this tree")
    return NOT_MEASURED, "no required check depends on a job that runs `cargo xtask diff`"


def fuzzing(_root: Path, _condition: str) -> tuple[str, str]:
    return NOT_MEASURED, "no file records how long the targets ran without a finding"


def performance(root: Path, _condition: str) -> tuple[str, str]:
    path = f"{DOCS}/status/perf-baseline.json"
    baseline = json.loads(read(root, path))
    if baseline["schema"] == 1:
        return NOT_MEASURED, (f"`perf-baseline.json` is of Rust `{baseline['rust_native_head'][:12]}` and older "
                              "than the protocol of ADR-0011; `cargo xtask bench --update` replaces it")
    verdicts = [(f"{row['input']} {row['task']} {what}", row[key])
                for row in baseline["adr_0007"]["verdicts"]
                for what, key in (("speed", "speed_verdict"), ("RSS", "rss_verdict"))]
    passed = sum(verdict == "PASS" for _, verdict in verdicts)
    evidence = (f"{passed} of {len(verdicts)} verdicts pass at Rust `{baseline['revision']['head'][:12]}` "
                "(`perf-baseline.md`)")
    if passed < len(verdicts):
        evidence += ": " + ", ".join(f"{name} {verdict}" for name, verdict in verdicts if verdict != "PASS")
    if any(verdict == "FAIL" for _, verdict in verdicts):
        return OPEN, evidence
    return (MET if verdicts and passed == len(verdicts) else NOT_MEASURED), evidence


def stale_performance(root: Path) -> list[str]:
    """The last schema-1 benchmark, for context only: it is not gate evidence."""
    baseline = json.loads(read(root, f"{DOCS}/status/perf-baseline.json"))
    if baseline["schema"] != 1:
        return []
    rows = [
        f"| {task} | {result['speedup_wall']:.2f}x | "
        f"{'pass' if result['speedup_wall'] >= 2.0 else 'fail'} | "
        f"{result['rss_ratio_rust_over_cpp']:.2f}x | "
        f"{'pass' if result['rss_ratio_rust_over_cpp'] <= 0.5 else 'fail'} |"
        for task, result in baseline["results"].items()
    ]
    return [
        "## Last recorded performance (stale)",
        "",
        f"`perf-baseline.json` is schema 1, from Rust `{baseline['rust_native_head'][:12]}` and upstream "
        f"`{baseline['upstream_base'][:12]}`.",
        "It is not current evidence for the gate; the numbers are shown for context.",
        "",
        "| Tool | Speedup | Wall gate (≥2.0x) | RSS ratio | RSS gate (≤0.5x) |",
        "| --- | ---: | --- | ---: | --- |",
        *rows,
        "",
    ]


# What each condition starts with, and the evidence for it.
EVIDENCE = {
    "M1": {
        "lit `Assembler/`": lit,
        "differential corpus": differential,
        "24 h of fuzzing": fuzzing,
        "ADR-0007 tool gates": performance,
    },
}


def judge(root: Path, roadmap: str) -> list[tuple[str, str, str]]:
    """Each condition with its state and the evidence."""
    rules = dict(EVIDENCE[OPEN_MILESTONE])
    judged = []
    for condition in exit_gate(roadmap, OPEN_MILESTONE):
        start = next((start for start in rules if condition.startswith(start)), None)
        if start is None:
            raise ProgressError(f"rn_progress.py has no rule for this condition of {OPEN_MILESTONE}: {condition}")
        judged.append((condition, *rules.pop(start)(root, condition)))
    if rules:
        raise ProgressError(f"the exit gate of {OPEN_MILESTONE} has no condition for: {', '.join(rules)}")
    return judged


def ir_sweep(root: Path) -> tuple[str, int, int, dict[str, int]]:
    """The upstream commit, the number of files compared and of those that C++
    has no answer for, and the number in each state."""
    path = f"{DOCS}/status/ir-sweep.txt"
    text = read(root, path)
    states = {state: int(count) for state, count in re.findall(r"^# (\w+): (\d+) \(", text, re.MULTILINE)}
    if states.keys() != {"same", *SWEEP_STATES}:
        raise ProgressError(f"{path} has other states than rn_progress.py knows: {', '.join(states)}")
    files = find(r"^# (\d+) files, and (\d+) on which C\+\+ gives no answer$", text, path)
    return find(r"^# upstream (\w+)$", text, path)[1], int(files[1]), int(files[2]), states


def upstream_backlog(root: Path) -> list[str]:
    path = f"{DOCS}/status/upstream-backlog.md"
    text = read(root, path)
    # One commit can concern several components.
    commits = set(re.findall(r"^\| `([0-9a-f]+)` \|", text, re.MULTILINE))
    upstream = find(r"^Generated by .* = `([0-9a-f]+)`\.$", text, path)[1]
    lines = [f"{len(commits):,} commits up to `{upstream[:12]}` touch a ported component after its",
             "`synced_upstream` (`upstream-backlog.md`)."]
    unknown = re.findall(r"^- `([\w-]+)`: `[0-9a-f]+`$", text, re.MULTILINE)
    if unknown:
        lines += ["", f"**Not counted**, since the history was missing: {', '.join(unknown)}."]
    return lines


def report(root: Path) -> str:
    roadmap = read(root, f"{DOCS}/ROADMAP.md")
    names = milestones(roadmap)
    judged = judge(root, roadmap)
    states = Counter(state for _, state, _ in judged)
    components = Counter((component["milestone"], component["status"])
                         for component in tomllib.loads(read(root, f"{DOCS}/port-map.toml"))["component"])
    started = {milestone for (milestone, status) in components if status in ("partial", "parity")}
    ledger = lit_ledger(root)
    suites = lit_suites(ledger)
    sweep_upstream, files, unanswered, sweep = ir_sweep(root)
    out = [
        "# Progress",
        "",
        "Generated by `cargo xtask progress --update` (utils/rust-native/rn_progress.py)",
        "from the status files in this directory, the port map, the roadmap and the",
        "required-check configuration.",
        "",
        f"Open milestone: **{OPEN_MILESTONE}, {names[OPEN_MILESTONE]}**. Of the {len(judged)} conditions of its",
        f"exit gate, {states[MET]} met, {states[OPEN]} open, {states[ENFORCED]} enforced, "
        f"{states[NOT_MEASURED]} not measured.",
        "",
        f"Upstream commit of the lit ledger: `{ledger['upstream_base'][:12]}`, of the IR sweep: `{sweep_upstream}`.",
        "",
        "States:",
        "",
        "- **met**: the evidence shows the condition holds;",
        "- **open**: the evidence shows that it does not;",
        "- **enforced**: a required check enforces it, but no result is recorded here;",
        "- **not measured**: no file has evidence.",
        "",
        "## Milestones",
        "",
        "Statuses follow the roadmap's sequential rule; there is no score.",
        "",
        "| M | Milestone | Status | Basis |",
        "| --- | --- | --- | --- |",
    ]
    open_index = list(names).index(OPEN_MILESTONE)
    for index, (milestone, name) in enumerate(names.items()):
        if index < open_index:
            status = "done (recorded)"
            basis = "before the open milestone; not re-audited here"
        elif index == open_index:
            status = "open"
            basis = (f"{len(judged)} exit-gate conditions: {states[MET]} met, "
                     f"{states[OPEN]} open, {states[ENFORCED]} enforced, "
                     f"{states[NOT_MEASURED]} not measured")
        elif milestone in started:
            status = "started (not gated)"
            basis = f"after {OPEN_MILESTONE}; port-map has partial or parity components; gate not evaluated here"
        else:
            status = "not started"
            basis = f"after {OPEN_MILESTONE}; do not start before the previous exit gate passes"
        out.append(f"| {milestone} | {name} | {status} | {basis} |")
    out += [
        "",
        "The sequential rule is the roadmap default; a later milestone with partial components is marked",
        "started, but its gate is not evaluated until it becomes the open milestone.",
        "",
        "## Open milestone exit gate",
        "",
        "| Condition ([ROADMAP.md](../ROADMAP.md)) | State | Evidence |",
        "| --- | --- | --- |",
        *(f"| {condition} | **{state}** | {evidence} |" for condition, state, evidence in judged),
        "",
        "## lit tests that run a Rust tool",
        "",
        "| Suite | Pass or XFAIL | Fail | Did not run | Pass or XFAIL, of all |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for name, count in [*suites.items(), ("**All**", sum(suites.values(), Counter()))]:
        out.append(f"| {name} | {count['pass']:,} | {count['fail']:,} | {count['not run']:,} | "
                   f"{share(count['pass'], count.total())} |")

    out += [
        "",
        "## Every IR file in llvm/test",
        "",
        f"{sweep['same']:,} of {files:,} files ({share(sweep['same'], files)}) give what C++ LLVM gives. C++ has",
        f"no answer for {unanswered:,} more. The files that differ are in `ir-sweep.txt`:",
        "",
        "| State | Files | They |",
        "| --- | ---: | --- |",
        *(f"| {state} | {sweep[state]:,} | {meaning} |" for state, meaning in SWEEP_STATES.items()),
        "",
        *stale_performance(root),
        "## Components",
        "",
        "Their number by milestone and status, from [port-map.toml](../port-map.toml).",
        "",
        "| Milestone | Planned | Partial | Parity |",
        "| --- | ---: | ---: | ---: |",
    ]
    for milestone, name in names.items():
        counts = [components.pop((milestone, status), 0) for status in ("planned", "partial", "parity")]
        if any(counts):
            out.append(f"| {milestone} {name} | " + " | ".join(map(str, counts)) + " |")
    if components:
        raise ProgressError(f"port-map.toml has a milestone or status that is unknown: {sorted(components)}")

    out += ["", "## Upstream", "", *upstream_backlog(root)]
    return "\n".join(out) + "\n"


def main(root: Path = REPO_ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--update", action="store_true", help=f"write {REPORT}")
    mode.add_argument("--check", action="store_true", help=f"fail if {REPORT} is out of date")
    args = parser.parse_args()
    try:
        text = report(root)
        if args.check and read(root, REPORT) != text:
            raise ProgressError(f"{REPORT} is out of date; run `cargo xtask progress --update`")
    except ProgressError as error:
        print(f"rn_progress: {error}", file=sys.stderr)
        return 1
    if args.update:
        (root / REPORT).write_text(text, encoding="utf-8")
        print(f"rn_progress: wrote {REPORT}")
    elif not args.check:
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
