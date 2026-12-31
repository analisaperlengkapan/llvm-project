#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""How far the open milestone of docs/rust-native/ROADMAP.md is.

The report has the exit gate of that milestone, condition by condition, with
the evidence for each. The roadmap names what counts: checks by `cargo xtask`
and the generated files in docs/rust-native/status. A condition is

  met           a recorded result shows that it holds
  open          a recorded result shows that it does not
  enforced      no result is recorded, but no pull request is merged unless a
                required check of this condition passes
  not measured  neither

Enforced is less than met. It follows from the rules and not from this tree,
so it cannot turn into open: two pull requests that pass one by one can fail
together, and only the run after the merge shows that.

There is no score. The conditions have no common unit, and weights for them
would be an opinion with a decimal point (rule R4). For the same reason a
directory that exists is not evidence that what belongs into it is done.

The report depends on files of the repository only, and not on the code.

  rn_progress.py [--update | --check]

prints the report, writes it to docs/rust-native/status/progress.md, or fails
if that file is not the report for this tree. `cargo xtask` writes it after
each command that records a status file. Two branches that each record one can
merge without a conflict into counts that are too low. The ruleset therefore
merges only a branch that has the tip of rust-native, and `cargo xtask ci`
fails on an old report: it is one of the branch, and `--update` repairs it. A
tree that no report can be made for fails in the unit tests, too.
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
COMPONENT_STATES = ("planned", "partial", "parity")


class ProgressError(Exception):
    """A file does not have what the report needs."""


def read(root: Path, path: str) -> str:
    try:
        return (root / path).read_text(encoding="utf-8")
    except FileNotFoundError:
        raise ProgressError(f"{path} is missing") from None


def status(root: Path, name: str) -> dict:
    return json.loads(read(root, f"{DOCS}/status/{name}"))


def find(pattern: str, text: str, path: str) -> re.Match:
    match = re.search(pattern, text, re.MULTILINE | re.DOTALL)
    if match is None:
        raise ProgressError(f"{path} has nothing that matches {pattern!r}")
    return match


def share(part: int, whole: int) -> str:
    """A percentage that is 100.0% only for all of them."""
    percent = 100 * part / whole if whole else 0.0
    return f"{percent if part == whole else min(percent, 99.9):.1f}%"


def milestones(roadmap: str) -> tuple[dict[str, str], str]:
    """The name of each milestone, in order, and the one that is open."""
    names = dict(re.findall(r"^\| (M\d+) \| ([^|]+) \|", roadmap, re.MULTILINE))
    current = find(r"^- \*\*Open milestone:\*\* (M\d+)", roadmap, "ROADMAP.md")[1]
    if current not in names:
        raise ProgressError(f"the table of milestones in ROADMAP.md has no {current}")
    return names, current


def exit_gate(roadmap: str, milestone: str) -> list[str]:
    """The conditions, in the words of the roadmap."""
    section = find(rf"^## {milestone}: .*?(?=^## |\Z)", roadmap, "ROADMAP.md")[0]
    gate = find(r"^- \*\*Exit gate:\*\*(.*?)(?=^- \*\*|\Z)", section, "ROADMAP.md")[1]
    # A gate without a list is one condition.
    conditions = re.split(r"^  - ", gate, flags=re.MULTILINE)[1:] or [gate]
    if not all(condition.strip() for condition in conditions):
        raise ProgressError(f"the exit gate of {milestone} in ROADMAP.md has an empty condition")
    return [" ".join(condition.split()).rstrip(";.") for condition in conditions]


def lit_suites(ledger: dict) -> dict[str, Counter]:
    """Tests that run a Rust tool: how many pass, are XFAIL, fail and did not run."""
    suites = {suite: Counter() for suite in ledger["suites"]}
    for name, test in ledger["tests"].items():
        if test["rust"]:
            suite = next((suite for suite in suites if name.startswith(f"{suite}/")), None)
            if suite is None:
                raise ProgressError(f"lit-ledger.json has a test outside its suites: {name}")
            code = test["code"]
            suites[suite][code if code in PASSING else "not run" if code in NOT_RUN else "fail"] += 1
    return suites


def lit(root: Path, condition: str) -> tuple[str, str]:
    suites = lit_suites(status(root, "lit-ledger.json"))
    missing = [suite for suite in re.findall(r"`([\w/]+)/`", condition) if not suites.get(suite)]
    total = sum(suites.values(), Counter())
    # The tests are LLVM's, unchanged (rule R1): an XFAIL and its reason are, too.
    evidence = (f"of {total.total():,} tests, {total['PASS']:,} pass, {total['XFAIL']:,} XFAIL in LLVM itself, "
                f"{total['fail']:,} fail and {total['not run']:,} did not run (`lit-ledger.json`)")
    if missing:
        evidence += f"; no test of {', '.join(missing)}"
    if total["fail"] or total["not run"]:
        return OPEN, evidence
    return (NOT_MEASURED if missing else MET), evidence


def differential(root: Path, _condition: str) -> tuple[str, str]:
    # That the check cannot pass without this step is tested in
    # test_required_checks.py, and that the step cannot pass without the whole
    # corpus in test_differential.py.
    workflow = read(root, ".github/workflows/rn-oracle-gates.yml")
    ruleset = json.loads(read(root, "utils/rust-native/rulesets/rust-native.json"))
    required = {check["context"] for rule in ruleset["rules"]
                if rule["type"] == "required_status_checks"
                for check in rule["parameters"]["required_status_checks"]}
    if "oracle-gates" in required and re.search(r"^ +run: cargo xtask diff$", workflow, re.MULTILINE):
        return ENFORCED, ("each pull request has to pass `cargo xtask diff` on the whole corpus "
                          "(required check `oracle-gates`)")
    return NOT_MEASURED, "no required check runs `cargo xtask diff`"


def fuzzing(_root: Path, _condition: str) -> tuple[str, str]:
    return NOT_MEASURED, "no file records how long each target ran without a finding"


def performance(root: Path, _condition: str) -> tuple[str, str]:
    baseline = status(root, "perf-baseline.json")
    if baseline["schema"] == 1:
        return NOT_MEASURED, ("`perf-baseline.json` is older than the protocol of ADR-0011; "
                              "`cargo xtask bench --update` replaces it")
    verdicts = [row[key] for row in baseline["adr_0007"]["verdicts"] for key in ("speed_verdict", "rss_verdict")]
    passed = verdicts.count("PASS")
    evidence = f"{passed} of {len(verdicts)} verdicts pass (`perf-baseline.md`)"
    if "FAIL" in verdicts:
        return OPEN, evidence
    return (MET if verdicts and passed == len(verdicts) else NOT_MEASURED), evidence


# What each condition starts with, and the evidence for it.
EVIDENCE = {
    "M1": {
        "lit `Assembler/`": lit,
        "differential corpus": differential,
        "24 h of fuzzing": fuzzing,
        "ADR-0007 tool gates": performance,
    },
}


def judge(root: Path, roadmap: str, milestone: str) -> list[tuple[str, str, str]]:
    """Each condition with its state and the evidence."""
    rules = dict(EVIDENCE.get(milestone, {}))
    judged = []
    for condition in exit_gate(roadmap, milestone):
        start = next((start for start in rules if condition.startswith(start)), None)
        if start is None:
            raise ProgressError(f"rn_progress.py has no rule for this condition of {milestone}: {condition}")
        judged.append((condition, *rules.pop(start)(root, condition)))
    if rules:
        raise ProgressError(f"the exit gate of {milestone} has no condition for: {', '.join(rules)}")
    return judged


def table(columns: str, rows: list[tuple]) -> list[str]:
    """A table with the columns of a header such as `Name | Count:`, where a
    colon aligns to the right."""
    names = columns.split(" | ")
    return [
        "| " + " | ".join(name.rstrip(":") for name in names) + " |",
        "| " + " | ".join("---:" if name.endswith(":") else "---" for name in names) + " |",
        *("| " + " | ".join(f"{cell:,}" if isinstance(cell, int) else cell for cell in row) + " |" for row in rows),
    ]


def milestone_table(root: Path, names: dict[str, str], current: str) -> list[str]:
    components = Counter((component["milestone"], component["status"])
                         for component in tomllib.loads(read(root, f"{DOCS}/port-map.toml"))["component"])
    unknown = sorted(key for key in components if key[0] not in names or key[1] not in COMPONENT_STATES)
    if unknown:
        raise ProgressError(f"port-map.toml has a milestone or status that is unknown: {unknown}")
    order = list(names)
    rows = []
    for name in order:
        place = order.index(name) - order.index(current)
        state = "closed" if place < 0 else "later" if place > 0 else "**open**"
        rows.append((f"{name} {names[name]}", state, *(components[name, status] for status in COMPONENT_STATES)))
    return table("Milestone | State | Planned: | Partial: | Parity:", rows)


def lit_table(ledger: dict) -> list[str]:
    suites = lit_suites(ledger)
    suites["**All**"] = sum(suites.values(), Counter())
    return table("Suite | Pass: | XFAIL: | Fail: | Did not run: | Pass or XFAIL, of all:",
                 [(suite, *(count[kind] for kind in ("PASS", "XFAIL", "fail", "not run")),
                   share(count["PASS"] + count["XFAIL"], count.total())) for suite, count in suites.items()])


def sweep_section(root: Path) -> list[str]:
    path = f"{DOCS}/status/ir-sweep.txt"
    text = read(root, path)
    upstream = find(r"^# upstream (\w+)$", text, path)[1]
    counts = find(r"^# (\d+) files, and (\d+) on which C\+\+ gives no answer$", text, path)
    files, unanswered = int(counts[1]), int(counts[2])
    states = {state: int(count) for state, count in re.findall(r"^# (\w+): (\d+) \(", text, re.MULTILINE)}
    if states.keys() != {"same", *SWEEP_STATES} or sum(states.values()) != files:
        raise ProgressError(f"{path} has states that are not known or do not add up: {states}")
    same = states["same"]
    return [
        f"At upstream `{upstream}`, {same:,} of {files:,} files ({share(same, files)}) give what C++ LLVM",
        f"gives. C++ has no answer for {unanswered:,} more. The files that differ are in `ir-sweep.txt`:",
        "",
        *table("State | Files: | They", [(state, states[state], meaning) for state, meaning in SWEEP_STATES.items()]),
    ]


def upstream_section(root: Path) -> list[str]:
    path = f"{DOCS}/status/upstream-backlog.md"
    text = read(root, path)
    # One commit can concern several components.
    commits = set(re.findall(r"^\| `([0-9a-f]+)` \|", text, re.MULTILINE))
    upstream = find(r"^Generated by .* = `([0-9a-f]+)`\.$", text, path)[1]
    lines = [f"{len(commits):,} commits up to `{upstream[:12]}` touch a ported component after the commit that its",
             "port is synced to (`upstream-backlog.md`)."]
    unknown = re.findall(r"^- `([\w-]+)`: `[0-9a-f]+`$", text, re.MULTILINE)
    if unknown:
        lines += ["", f"**Not counted**, since the history was missing: {', '.join(unknown)}."]
    return lines


def report(root: Path) -> str:
    roadmap = read(root, f"{DOCS}/ROADMAP.md")
    names, current = milestones(roadmap)
    judged = judge(root, roadmap, current)
    states = Counter(state for _, state, _ in judged)
    ledger = status(root, "lit-ledger.json")
    return "\n".join([
        "# Progress",
        "",
        "Generated by `cargo xtask progress --update` (utils/rust-native/rn_progress.py).",
        "",
        f"## {current} {names[current]}: {states[MET]} of {len(judged)} exit conditions met, "
        f"{states[ENFORCED]} enforced",
        "",
        "*Met* and *open*: a recorded result shows that the condition holds, or that it does not.",
        "*Enforced*: no result is recorded, but no pull request is merged unless a required check",
        "of the condition passes. The run of that check has the result for a commit. *Not measured*:",
        "neither. The conditions are those of [ROADMAP.md](../ROADMAP.md); rules R1 to R8",
        "(`AGENTS.md`) come on top.",
        "",
        *table("Condition | State | Evidence",
               [(condition, f"**{state}**", evidence) for condition, state, evidence in judged]),
        "",
        "## Milestones",
        "",
        "With the number of components in [port-map.toml](../port-map.toml) by status. *Closed*",
        "and *later* only say that a milestone comes before or after the open one.",
        "",
        *milestone_table(root, names, current),
        "",
        "## lit tests that run a Rust tool",
        "",
        f"From `lit-ledger.json`, at upstream `{ledger['upstream_base'][:12]}`.",
        "",
        *lit_table(ledger),
        "",
        "## Every IR file in llvm/test",
        "",
        *sweep_section(root),
        "",
        "## Upstream commits to port",
        "",
        *upstream_section(root),
    ]) + "\n"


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
