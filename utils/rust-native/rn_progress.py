#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Deterministic progress report for the rust-native branch.

The report is derived only from files in the repository, never from the
clock, the host, the git state or the order of a set. Two runs on two clones
with the same files therefore produce byte-identical output.

The model lives in utils/rust-native/progress-model.toml. Each milestone has
gate criteria (exit gates from docs/rust-native/ROADMAP.md) and deliverable
criteria (things the milestone says must exist). A criterion has a weight, a
score in [0, 1] and a measured flag.

    lower     = sum(w * s) / sum(w)                  (unmeasured s = 0)
    upper     = sum(w * s | measured) / sum(w | measured)
    coverage  = sum(w | measured) / sum(w)

`lower` is the conservative answer (missing evidence counts as zero). `upper`
is the score over criteria that have evidence; it is not a prediction that
missing evidence would pass. `coverage` says how much of the model is backed
by evidence. A milestone is `done` only when lower == upper == 1 and coverage
== 1. The project index is the effort-weighted mean of the milestone lower
and upper scores; it is a readiness index, not a percentage of code.

Usage:
    rn_progress.py [--check | --update] [--out DIR] [--self-test] [--quiet]

The default prints the Markdown report to stdout. --update writes
docs/rust-native/status/progress.{json,md}; --check fails when either file is
out of date. --self-test validates the model and determinism without reading
or writing the committed report.
"""

from __future__ import annotations

import argparse
import difflib
import fnmatch
import glob
import hashlib
import json
import re
import sys
from pathlib import Path
from typing import Any

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    sys.exit("rn_progress: Python 3.11 or newer is required (tomllib)")

REPO_ROOT = Path(__file__).resolve().parents[2]
STATUS = REPO_ROOT / "docs/rust-native/status"
MODEL_PATH = REPO_ROOT / "utils/rust-native/progress-model.toml"

PASSING = {"PASS", "XFAIL"}
DIMENSIONS = ("gate", "deliverable")
STATUSES = {"done", "in progress", "not started"}

# ADR-0007 tool gates for M1. The model names the criterion; these are the
# four threshold checks that decide its score.
PERF_CHECKS = (
    ("assemble", "speedup_wall", ">=", 2.0, "wall"),
    ("assemble", "rss_ratio_rust_over_cpp", "<=", 0.5, "RSS"),
    ("disassemble (C++ bitcode)", "speedup_wall", ">=", 2.0, "wall"),
    ("disassemble (C++ bitcode)", "rss_ratio_rust_over_cpp", "<=", 0.5, "RSS"),
)


class ProgressError(Exception):
    pass


def load_toml(path: Path) -> dict[str, Any]:
    try:
        with path.open("rb") as handle:
            return tomllib.load(handle)
    except FileNotFoundError as error:
        raise ProgressError(f"missing {path.relative_to(REPO_ROOT)}") from error
    except tomllib.TOMLDecodeError as error:
        raise ProgressError(f"{path.relative_to(REPO_ROOT)}: {error}") from error


def load_json(path: Path) -> dict[str, Any] | None:
    try:
        return json.loads(path.read_text())
    except FileNotFoundError:
        return None
    except json.JSONDecodeError as error:
        raise ProgressError(f"{path.relative_to(REPO_ROOT)}: {error}") from error


def sha256(path: Path) -> str | None:
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    except FileNotFoundError:
        return None


def count_lines(path: Path) -> int:
    try:
        with path.open("rb") as handle:
            return sum(1 for _ in handle)
    except OSError:
        return 0


def display_path(path: Path) -> str:
    try:
        return str(path.relative_to(REPO_ROOT))
    except ValueError:
        return str(path)


def fmt_pct(value: float) -> str:
    return f"{100.0 * value:.1f}%"


def fmt_interval(lower: float, upper: float) -> str:
    return f"{fmt_pct(lower)}-{fmt_pct(upper)}"


def round6(value: float) -> float:
    return round(float(value), 6)


def aggregate(criteria: list[dict[str, Any]]) -> dict[str, Any]:
    total_weight = sum(c["weight"] for c in criteria)
    if total_weight <= 0:
        return {"lower": 0.0, "upper": 0.0, "coverage": 0.0, "passed": 0, "total": 0}
    lower = sum(c["weight"] * c["score"] for c in criteria) / total_weight
    measured = [c for c in criteria if c["measured"]]
    measured_weight = sum(c["weight"] for c in measured)
    upper = (sum(c["weight"] * c["score"] for c in measured) / measured_weight
             if measured_weight else 0.0)
    passed = sum(1 for c in criteria if c["measured"] and c["score"] >= 1.0)
    return {
        "lower": round6(lower),
        "upper": round6(upper),
        "coverage": round6(measured_weight / total_weight),
        "passed": passed,
        "total": len(criteria),
    }


# ---------------------------------------------------------------------------
# Evidence readers


def read_lit() -> dict[str, Any]:
    data = load_json(STATUS / "lit-ledger.json")
    if data is None:
        return {"available": False, "reason": "docs/rust-native/status/lit-ledger.json is missing"}
    tests = data.get("tests", {})

    def summarize(names: list[str]) -> dict[str, Any]:
        counts: dict[str, int] = {}
        for name in names:
            code = tests[name]["code"]
            counts[code] = counts.get(code, 0) + 1
        total = len(names)
        passed = sum(counts.get(code, 0) for code in PASSING)
        return {
            "total": total,
            "pass": counts.get("PASS", 0),
            "xfail": counts.get("XFAIL", 0),
            "fail": counts.get("FAIL", 0),
            "unsupported": counts.get("UNSUPPORTED", 0),
            "pass_xfail": passed,
            "ratio": round6(passed / total) if total else 0.0,
        }

    rust_names = sorted(name for name, entry in tests.items() if entry.get("rust"))
    all_names = sorted(tests)
    suites: dict[str, Any] = {}
    for suite in data.get("suites", []):
        names = [name for name in rust_names if name.split("/", 1)[0] == suite]
        suites[suite] = summarize(names)
    return {
        "available": True,
        "upstream_base": data.get("upstream_base"),
        "generated_by": data.get("generated_by"),
        "suites": suites,
        "all": summarize(all_names),
        "rust": summarize(rust_names),
    }


def read_sweep() -> dict[str, Any]:
    path = STATUS / "ir-sweep.txt"
    try:
        lines = path.read_text().splitlines()
    except FileNotFoundError:
        return {"available": False, "reason": "docs/rust-native/status/ir-sweep.txt is missing"}
    header = "\n".join(lines[:12])
    upstream = re.search(r"^# upstream ([0-9a-f]+)$", header, re.MULTILINE)
    files = re.search(r"^# (\d+) files, and (\d+) on which C\+\+ gives no answer$",
                      header, re.MULTILINE)
    states: dict[str, int] = {}
    for state, count, _percent in re.findall(
            r"^# (same|text|message|accepts|rejects|crash): (\d+) \(([\d.]+)%\)$",
            header, re.MULTILINE):
        states[state] = int(count)
    total = int(files.group(1)) if files else sum(states.values())
    return {
        "available": True,
        "upstream_base": upstream.group(1) if upstream else None,
        "total": total,
        "no_cpp_answer": int(files.group(2)) if files else 0,
        "states": dict(sorted(states.items())),
        "same_ratio": round6(states.get("same", 0) / total) if total else 0.0,
    }


def read_perf() -> dict[str, Any]:
    data = load_json(STATUS / "perf-baseline.json")
    if data is None:
        return {"available": False, "reason": "docs/rust-native/status/perf-baseline.json is missing"}
    results = data.get("results", {})
    checks = []
    for tool, field, operator, threshold, label in PERF_CHECKS:
        row = results.get(tool)
        if row is None or field not in row:
            checks.append({
                "tool": tool, "metric": field, "label": label, "value": None,
                "operator": operator, "threshold": threshold, "pass": False,
                "reason": "missing result",
            })
            continue
        value = float(row[field])
        passed = value >= threshold if operator == ">=" else value <= threshold
        checks.append({
            "tool": tool, "metric": field, "label": label, "value": round6(value),
            "operator": operator, "threshold": threshold, "pass": passed,
        })
    passed = sum(1 for check in checks if check["pass"])
    return {
        "available": True,
        "upstream_base": data.get("upstream_base"),
        "rust_native_head": data.get("rust_native_head"),
        "generated_by": data.get("generated_by"),
        "checks": checks,
        "passed": passed,
        "total": len(checks),
        "score": round6(passed / len(checks)) if checks else 0.0,
        "results": {
            tool: {
                "speedup_wall": row.get("speedup_wall"),
                "rss_ratio_rust_over_cpp": row.get("rss_ratio_rust_over_cpp"),
                "cpp_wall_ms": row.get("cpp", {}).get("wall_ms", {}).get("median"),
                "rust_wall_ms": row.get("rust", {}).get("wall_ms", {}).get("median"),
                "cpp_peak_rss_kib": row.get("cpp", {}).get("peak_rss_kib"),
                "rust_peak_rss_kib": row.get("rust", {}).get("peak_rss_kib"),
            }
            for tool, row in sorted(results.items())
        },
    }


def read_port_map() -> list[dict[str, Any]]:
    data = load_toml(REPO_ROOT / "docs/rust-native/port-map.toml")
    return sorted(data.get("component", []), key=lambda c: c["id"])


def read_upstream_backlog() -> dict[str, Any]:
    path = STATUS / "upstream-backlog.md"
    try:
        text = path.read_text()
    except FileNotFoundError:
        return {"available": False, "reason": "docs/rust-native/status/upstream-backlog.md is missing"}
    by_component = {
        component: int(count)
        for component, count in re.findall(r"^## (\S+) \(M\d+, (\d+) commits?\)$", text, re.MULTILINE)
    }
    upstream = re.search(r"^Generated .* against `main` = `([0-9a-f]+)`", text, re.MULTILINE)
    return {
        "available": True,
        "upstream_base": upstream.group(1) if upstream else None,
        "by_component": dict(sorted(by_component.items())),
        "total": sum(by_component.values()),
    }


# Expected schemas for the two M1 gate inputs that are not produced yet.
# differential.json: {"upstream_base": "<sha>",
#                     "summary": {"total": N, "passed": N, "failed": N}}
#                     (total = passed + failed; oracle skips excluded)
# fuzz.json:         {"summary": {"clean": bool, "targets": N,
#                                 "seconds": N, "findings": N}}
def read_differential() -> dict[str, Any]:
    data = load_json(STATUS / "differential.json")
    if data is None:
        return {"available": False, "reason": "docs/rust-native/status/differential.json is missing"}
    summary = data.get("summary", {})
    total = int(summary.get("total", 0))
    passed = int(summary.get("passed", 0))
    return {
        "available": True,
        "upstream_base": data.get("upstream_base"),
        "total": total,
        "passed": passed,
        "failed": int(summary.get("failed", total - passed)),
        "ratio": round6(passed / total) if total else 0.0,
    }


def read_fuzz() -> dict[str, Any]:
    data = load_json(STATUS / "fuzz.json")
    if data is None:
        return {"available": False, "reason": "docs/rust-native/status/fuzz.json is missing"}
    summary = data.get("summary", {})
    clean = bool(summary.get("clean", False))
    return {
        "available": True,
        "clean": clean,
        "targets": int(summary.get("targets", 0)),
        "seconds": int(summary.get("seconds", 0)),
        "findings": int(summary.get("findings", 0)),
        "score": 1.0 if clean else 0.0,
    }


def read_inventory() -> dict[str, Any]:
    source_by_crate: dict[str, int] = {}
    files = 0
    for crate in sorted((REPO_ROOT / "llvm-rs/crates").iterdir()):
        if not crate.is_dir():
            continue
        source = sorted((crate / "src").rglob("*.rs")) if (crate / "src").is_dir() else []
        source_by_crate[crate.name] = sum(count_lines(path) for path in source)
        files += len(source)
    test_loc = sum(count_lines(path)
                   for path in sorted((REPO_ROOT / "llvm-rs/crates").rglob("tests/**/*.rs")))
    test_functions = 0
    for path in sorted((REPO_ROOT / "llvm-rs").rglob("*.rs")):
        if "target" in path.parts:
            continue
        test_functions += path.read_text(errors="replace").count("#[test]")
    fuzz_targets = len(sorted((REPO_ROOT / "llvm-rs/fuzz/fuzz_targets").glob("*.rs")))
    fuzz_regressions = sum(1 for path in sorted((REPO_ROOT / "llvm-rs/fuzz/regressions").rglob("*"))
                           if path.is_file() and path.name != "README.md")
    corpus = sum(1 for path in sorted((REPO_ROOT / "llvm-rs/tests/corpus").rglob("*"))
                 if path.is_file())
    return {
        "source_loc": sum(source_by_crate.values()),
        "source_loc_by_crate": source_by_crate,
        "source_files": files,
        "test_loc": test_loc,
        "test_functions": test_functions,
        "fuzz_targets": fuzz_targets,
        "fuzz_regressions": fuzz_regressions,
        "corpus_fixtures": corpus,
    }


# ---------------------------------------------------------------------------
# Model evaluation


def validate_model(model: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    if model.get("schema") != 1:
        errors.append("model schema must be 1")
    dimensions = model.get("dimensions", {})
    for name in DIMENSIONS:
        weight = dimensions.get(name)
        if not isinstance(weight, (int, float)) or weight < 0:
            errors.append(f"dimension {name}: weight must be a non-negative number")
    if sum(dimensions.get(name, 0) for name in DIMENSIONS) <= 0:
        errors.append("dimension weights must have a positive sum")

    milestones = model.get("milestone", [])
    if not milestones:
        errors.append("model has no milestones")
    seen_milestones: set[str] = set()
    for milestone in milestones:
        mid = milestone.get("id", "")
        if not mid:
            errors.append("a milestone has no id")
        elif not re.fullmatch(r"M\d+", mid):
            errors.append(f"milestone id {mid!r} is not M<number>")
        if mid in seen_milestones:
            errors.append(f"duplicate milestone {mid}")
        seen_milestones.add(mid)
        effort = milestone.get("effort_months")
        if not isinstance(effort, (int, float)) or effort < 0:
            errors.append(f"{mid}: effort_months must be a non-negative number")
        for dimension in DIMENSIONS:
            criteria = milestone.get(dimension, [])
            if not criteria:
                errors.append(f"{mid}: no {dimension} criteria")
            seen_criteria: set[str] = set()
            for criterion in criteria:
                cid = criterion.get("id", "")
                if not cid:
                    errors.append(f"{mid}: a {dimension} criterion has no id")
                if cid in seen_criteria:
                    errors.append(f"{mid}: duplicate {dimension} criterion {cid}")
                seen_criteria.add(cid)
                weight = criterion.get("weight")
                if not isinstance(weight, (int, float)) or weight <= 0:
                    errors.append(f"{mid}/{cid}: weight must be positive")
                source = criterion.get("source")
                if source not in {"paths", "count", "lit", "perf", "port_map",
                                  "differential", "fuzz", "none"}:
                    errors.append(f"{mid}/{cid}: unknown source {source!r}")
                if source == "paths" and not criterion.get("paths"):
                    errors.append(f"{mid}/{cid}: paths source needs a non-empty paths list")
                if source == "count":
                    if not criterion.get("glob") or not criterion.get("target"):
                        errors.append(f"{mid}/{cid}: count source needs glob and target")
                if source == "port_map" and not criterion.get("milestone"):
                    errors.append(f"{mid}/{cid}: port_map source needs a milestone")
    return errors


def evaluate_criterion(milestone_id: str, dimension: str, criterion: dict[str, Any],
                       evidence: dict[str, Any]) -> dict[str, Any]:
    source = criterion["source"]
    measured = False
    score = 0.0
    details: dict[str, Any] = {}

    if source == "paths":
        expected = list(criterion["paths"])
        present = [path for path in expected if (REPO_ROOT / path).exists()]
        missing = [path for path in expected if path not in present]
        measured = True
        score = 1.0 if not missing else 0.0
        details = {"present": len(present), "total": len(expected), "missing": missing}

    elif source == "count":
        matches = sorted(glob.glob(str(REPO_ROOT / criterion["glob"])))
        excluded = criterion.get("exclude", [])
        matches = [path for path in matches
                   if not any(fnmatch.fnmatch(Path(path).relative_to(REPO_ROOT).as_posix(), pattern)
                              for pattern in excluded)]
        target = int(criterion["target"])
        measured = True
        score = min(len(matches) / target, 1.0) if target else 0.0
        details = {"count": len(matches), "target": target}

    elif source == "lit":
        lit = evidence["lit"]
        measured = bool(lit.get("available"))
        if measured:
            score = lit["rust"]["ratio"]
            details = {
                "passed": lit["rust"]["pass_xfail"],
                "total": lit["rust"]["total"],
                "fail": lit["rust"]["fail"],
                "unsupported": lit["rust"]["unsupported"],
                "ratio": lit["rust"]["ratio"],
            }
        else:
            details = {"reason": lit.get("reason")}

    elif source == "perf":
        perf = evidence["perf"]
        measured = bool(perf.get("available"))
        if measured:
            score = perf["score"]
            details = {
                "passed": perf["passed"],
                "total": perf["total"],
                "checks": perf["checks"],
            }
        else:
            details = {"reason": perf.get("reason")}

    elif source == "port_map":
        wanted = criterion["milestone"]
        components = [c for c in evidence["port_map"] if c["milestone"] == wanted]
        measured = bool(components)
        parity = [c for c in components if c["status"] == "parity"]
        score = len(parity) / len(components) if components else 0.0
        details = {
            "parity": len(parity),
            "total": len(components),
            "statuses": {
                status: sum(1 for c in components if c["status"] == status)
                for status in sorted({c["status"] for c in components})
            },
        }

    elif source == "differential":
        diff = evidence["differential"]
        measured = bool(diff.get("available"))
        if measured:
            score = diff["ratio"]
            details = {"passed": diff["passed"], "total": diff["total"], "failed": diff["failed"]}
        else:
            details = {"reason": diff.get("reason")}

    elif source == "fuzz":
        fuzz = evidence["fuzz"]
        measured = bool(fuzz.get("available"))
        if measured:
            score = fuzz["score"]
            details = {
                "clean": fuzz["clean"],
                "targets": fuzz["targets"],
                "seconds": fuzz["seconds"],
                "findings": fuzz["findings"],
            }
        else:
            details = {"reason": fuzz.get("reason")}

    elif source == "none":
        details = {"reason": criterion.get("note", "no machine-readable evidence yet")}

    else:  # validated earlier
        raise ProgressError(f"{milestone_id}/{criterion['id']}: unknown source {source}")

    return {
        "id": criterion["id"],
        "title": criterion["title"],
        "weight": float(criterion["weight"]),
        "score": round6(score),
        "measured": measured,
        "evidence": details,
    }


def milestone_number(milestone: dict[str, Any]) -> int:
    match = re.fullmatch(r"M(\d+)", milestone["id"])
    return int(match.group(1)) if match else 0


def evaluate_milestone(milestone: dict[str, Any], evidence: dict[str, Any],
                       dimensions: dict[str, float]) -> dict[str, Any]:
    mid = milestone["id"]
    result: dict[str, Any] = {
        "id": mid,
        "title": milestone["title"],
        "effort_months": float(milestone["effort_months"]),
        "effort_approximate": bool(milestone.get("effort_approximate", False)),
    }
    dimension_scores: dict[str, dict[str, Any]] = {}
    for dimension in DIMENSIONS:
        criteria = [evaluate_criterion(mid, dimension, c, evidence)
                    for c in milestone.get(dimension, [])]
        dimension_scores[dimension] = aggregate(criteria)
        result[dimension] = {
            **dimension_scores[dimension],
            "criteria": criteria,
        }

    gate_weight = dimensions["gate"]
    deliverable_weight = dimensions["deliverable"]
    total_weight = gate_weight + deliverable_weight
    lower = ((gate_weight * dimension_scores["gate"]["lower"]
              + deliverable_weight * dimension_scores["deliverable"]["lower"]) / total_weight)
    upper = ((gate_weight * dimension_scores["gate"]["upper"]
              + deliverable_weight * dimension_scores["deliverable"]["upper"]) / total_weight)
    coverage = ((gate_weight * dimension_scores["gate"]["coverage"]
                 + deliverable_weight * dimension_scores["deliverable"]["coverage"]) / total_weight)
    result["score"] = {
        "lower": round6(lower),
        "upper": round6(upper),
        "coverage": round6(coverage),
    }

    if lower >= 1.0 and coverage >= 1.0:
        status = "done"
    elif upper > 0.0 or any(c["measured"] and c["score"] > 0.0
                            for dimension in DIMENSIONS
                            for c in result[dimension]["criteria"]):
        status = "in progress"
    else:
        status = "not started"
    result["status"] = status
    return result


def build_report(model: dict[str, Any]) -> dict[str, Any]:
    evidence = {
        "lit": read_lit(),
        "sweep": read_sweep(),
        "perf": read_perf(),
        "port_map": read_port_map(),
        "upstream": read_upstream_backlog(),
        "differential": read_differential(),
        "fuzz": read_fuzz(),
        "inventory": read_inventory(),
    }
    dimensions = {name: float(model["dimensions"][name]) for name in DIMENSIONS}
    milestones = [evaluate_milestone(m, evidence, dimensions)
                  for m in sorted(model["milestone"], key=milestone_number)]

    total_effort = sum(m["effort_months"] for m in milestones if m["effort_months"] > 0)
    weighted = [m for m in milestones if m["effort_months"] > 0]
    project_lower = (sum(m["effort_months"] * m["score"]["lower"] for m in weighted) / total_effort
                     if total_effort else 0.0)
    project_upper = (sum(m["effort_months"] * m["score"]["upper"] for m in weighted) / total_effort
                     if total_effort else 0.0)
    project_gate_lower = (sum(m["effort_months"] * m["gate"]["lower"] for m in weighted) / total_effort
                          if total_effort else 0.0)
    project_gate_upper = (sum(m["effort_months"] * m["gate"]["upper"] for m in weighted) / total_effort
                          if total_effort else 0.0)
    project_gate_coverage = (sum(m["effort_months"] * m["gate"]["coverage"] for m in weighted)
                             / total_effort if total_effort else 0.0)
    project_model_coverage = (sum(m["effort_months"] * m["score"]["coverage"] for m in weighted)
                              / total_effort if total_effort else 0.0)

    gate_passed = sum(m["gate"]["passed"] for m in milestones)
    gate_total = sum(m["gate"]["total"] for m in milestones)
    gate_measured = sum(1 for m in milestones for c in m["gate"]["criteria"] if c["measured"])
    deliverable_passed = sum(m["deliverable"]["passed"] for m in milestones)
    deliverable_total = sum(m["deliverable"]["total"] for m in milestones)
    deliverable_measured = sum(1 for m in milestones for c in m["deliverable"]["criteria"]
                               if c["measured"])

    inputs = [
        "docs/rust-native/status/lit-ledger.json",
        "docs/rust-native/status/ir-sweep.txt",
        "docs/rust-native/status/perf-baseline.json",
        "docs/rust-native/status/upstream-backlog.md",
        "docs/rust-native/port-map.toml",
        "docs/rust-native/ROADMAP.md",
        "utils/rust-native/progress-model.toml",
        "utils/rust-native/rn_progress.py",
    ]
    input_hashes = {path: sha256(REPO_ROOT / path) for path in inputs}

    warnings = build_warnings(evidence, milestones, project_gate_coverage)
    return {
        "schema": 1,
        "generated_by": "utils/rust-native/rn_progress.py",
        "model": "utils/rust-native/progress-model.toml",
        "model_schema": model.get("schema"),
        "snapshot": {
            "status_bases": {
                "lit-ledger.json": evidence["lit"].get("upstream_base"),
                "ir-sweep.txt": evidence["sweep"].get("upstream_base"),
                "perf-baseline.json": evidence["perf"].get("upstream_base"),
                "upstream-backlog.md": evidence["upstream"].get("upstream_base"),
            },
            "perf_rust_native_head": evidence["perf"].get("rust_native_head"),
            "inputs": input_hashes,
        },
        "project": {
            "milestones": {
                "done": sum(1 for m in milestones if m["status"] == "done"),
                "in_progress": sum(1 for m in milestones if m["status"] == "in progress"),
                "not_started": sum(1 for m in milestones if m["status"] == "not started"),
                "total": len(milestones),
            },
            "gate_criteria": {"passed": gate_passed, "measured": gate_measured, "total": gate_total},
            "deliverable_criteria": {
                "passed": deliverable_passed,
                "measured": deliverable_measured,
                "total": deliverable_total,
            },
            "readiness": {
                "lower": round6(project_lower),
                "upper": round6(project_upper),
                "gate_lower": round6(project_gate_lower),
                "gate_upper": round6(project_gate_upper),
                "gate_coverage": round6(project_gate_coverage),
                "model_coverage": round6(project_model_coverage),
                "effort_months": round6(total_effort),
            },
        },
        "milestones": milestones,
        "details": evidence,
        "warnings": warnings,
    }


def build_warnings(evidence: dict[str, Any], milestones: list[dict[str, Any]],
                   project_coverage: float) -> list[dict[str, str]]:
    warnings: list[dict[str, str]] = []

    def add(level: str, code: str, message: str) -> None:
        warnings.append({"level": level, "code": code, "message": message})

    lit = evidence["lit"]
    sweep = evidence["sweep"]
    perf = evidence["perf"]
    if not lit.get("available"):
        add("error", "lit-missing", lit.get("reason", "lit ledger missing"))
    if not sweep.get("available"):
        add("error", "sweep-missing", sweep.get("reason", "IR sweep missing"))
    if lit.get("upstream_base") and sweep.get("upstream_base") \
            and lit["upstream_base"][:12] != sweep["upstream_base"][:12]:
        add("warning", "status-base-mismatch",
            f"lit ledger is for upstream {lit['upstream_base'][:12]}, "
            f"IR sweep for {sweep['upstream_base'][:12]}")
    if perf.get("available") and lit.get("upstream_base") \
            and perf.get("upstream_base") != lit["upstream_base"]:
        add("warning", "perf-baseline-older",
            f"perf baseline is for upstream {perf.get('upstream_base', '?')[:12]}, "
            f"lit ledger for {lit['upstream_base'][:12]}; the M1 perf score is not current")
    if perf.get("available") and not (STATUS / "perf-baseline.md").exists():
        add("warning", "perf-markdown-missing",
            "docs/rust-native/status/perf-baseline.md is missing (ADR-0011 expects it with the first update)")
    if not evidence["differential"].get("available"):
        add("warning", "differential-missing",
            "no generated differential status; the M1 differential criterion is unmeasured")
    if not evidence["fuzz"].get("available"):
        add("warning", "fuzz-missing",
            "no generated fuzz campaign status; the M1 fuzz criterion is unmeasured")
    if lit.get("available") and lit["rust"]["fail"]:
        add("warning", "lit-failures",
            f"M1 lit gate: {lit['rust']['fail']} of {lit['rust']['total']} tests still fail")
    if perf.get("available") and perf["passed"] < perf["total"]:
        add("warning", "perf-gate",
            f"M1 perf gate: {perf['passed']} of {perf['total']} threshold checks pass")
    m1 = next((m for m in milestones if m["id"] == "M1"), None)
    if m1:
        split = next((c for c in m1["deliverable"]["criteria"] if c["id"] == "crate-split"), None)
        if split and not split["measured"]:
            add("warning", "crate-split-unmeasured", "M1 crate split has no measurement")
        elif split and split["score"] < 1.0:
            add("warning", "crate-split-missing",
                "M1 crate split is incomplete: " + ", ".join(split["evidence"].get("missing", [])))
        parity = next((c for c in m1["deliverable"]["criteria"] if c["id"] == "component-parity"), None)
        if parity and parity["evidence"].get("parity") == 0:
            add("warning", "m1-parity",
                f"M1 component parity: 0 of {parity['evidence'].get('total', 0)} components at parity")
    upstream = evidence["upstream"]
    if upstream.get("available") and upstream["total"]:
        add("info", "upstream-backlog",
            f"{upstream['total']} upstream commits touch ported components after their synced commit")
    if sweep.get("available") and sweep["states"].get("crash", 0):
        add("error", "sweep-crash",
            f"IR sweep found {sweep['states']['crash']} crash(es)")
    if project_coverage < 0.5:
        add("warning", "low-coverage",
            f"only {fmt_pct(project_coverage)} of effort-weighted milestones have measured gate data")
    add("info", "m0-proxy",
        "M0 is inferred from its artifacts and recorded baselines; the audit and "
        "rustc-wrapper check are not rerun by this report")
    return warnings


# ---------------------------------------------------------------------------
# Markdown


def evidence_summary(criterion: dict[str, Any]) -> str:
    evidence = criterion["evidence"]
    source = criterion["id"]
    if not criterion["measured"]:
        return "unmeasured: " + str(evidence.get("reason", "no data"))
    if "present" in evidence:
        return f"{evidence['present']}/{evidence['total']} paths"
    if "count" in evidence:
        return f"{evidence['count']}/{evidence['target']} present"
    if "passed" in evidence and "total" in evidence and "checks" in evidence:
        return f"{evidence['passed']}/{evidence['total']} threshold checks"
    if "passed" in evidence and "total" in evidence:
        return f"{evidence['passed']}/{evidence['total']} pass"
    if "parity" in evidence:
        return f"{evidence['parity']}/{evidence['total']} at parity"
    if "clean" in evidence:
        return f"clean={str(evidence['clean']).lower()}, {evidence['targets']} targets, {evidence['seconds']} s"
    return source


def markdown_report(report: dict[str, Any]) -> str:
    project = report["project"]
    snapshot = report["snapshot"]
    details = report["details"]
    milestones = report["milestones"]
    out: list[str] = [
        "# rust-native progress report",
        "",
        "Generated by `utils/rust-native/rn_progress.py` from "
        "`utils/rust-native/progress-model.toml`. Do not edit by hand: run "
        "`python3 utils/rust-native/rn_progress.py --update`.",
        "",
        "This report is deterministic: it is derived only from repository files, "
        "with no clock, host or git state. The JSON next to this file carries every "
        "criterion and every input hash.",
        "",
        "## Snapshot",
        "",
        "| Field | Value |",
        "| --- | --- |",
    ]
    for name, base in snapshot["status_bases"].items():
        out.append(f"| `{name}` upstream base | `{(base or '?')[:12]}` |")
    out += [
        f"| Perf baseline Rust head | `{(snapshot['perf_rust_native_head'] or '?')[:12]}` |",
        f"| Inputs hashed | {len(snapshot['inputs'])} files |",
        "",
        "## Formula",
        "",
        "Each criterion has a weight `w`, a score `s` in [0, 1] and a measured flag `q`. "
        "Unmeasured criteria contribute zero to the conservative score and are removed "
        "from the measured-only score:",
        "",
        "```",
        "lower        = sum(w * s) / sum(w)                    (unmeasured s = 0)",
        "upper        = sum(w * s | q) / sum(w | q)            (measured criteria only)",
        "coverage     = sum(w | q) / sum(w)",
        "overall      = 0.7 * gate + 0.3 * deliverable",
        "project      = effort-weighted mean of milestone overall lower/upper",
        "project_gate = effort-weighted mean of milestone gate lower/upper",
        "```",
        "",
        "A milestone is `done` only when `lower == upper == 1` and `coverage == 1`. "
        "The project index is a readiness index, not a percentage of code. "
        "`upper` is not a prediction: it is the score among criteria that have evidence.",
        "",
        "Reading the numbers:",
        "",
        "- `lower` treats every missing measurement as a failure. It is the safe floor.",
        "- `upper` averages only the criteria that have evidence. A wide `lower`-`upper` "
        "gap means the missing evidence could change the answer.",
        "- `coverage` is the share of the model's weight that has evidence, not the "
        "share of work that is complete.",
        "- `project gate readiness` uses gate scores only; `project readiness index` "
        "also includes the 30% deliverable weight.",
        "",
        "## Executive summary",
        "",
        "| Metric | Value |",
        "| --- | ---: |",
        f"| Milestones done | {project['milestones']['done']} / {project['milestones']['total']} |",
        f"| Milestones in progress | {project['milestones']['in_progress']} / {project['milestones']['total']} |",
        f"| Milestones not started | {project['milestones']['not_started']} / {project['milestones']['total']} |",
        f"| Gate criteria passed | {project['gate_criteria']['passed']} / {project['gate_criteria']['total']} |",
        f"| Gate criteria measured | {project['gate_criteria']['measured']} / {project['gate_criteria']['total']} |",
        f"| Deliverable criteria passed | {project['deliverable_criteria']['passed']} / {project['deliverable_criteria']['total']} |",
        f"| Deliverable criteria measured | {project['deliverable_criteria']['measured']} / {project['deliverable_criteria']['total']} |",
        f"| Project gate readiness | {fmt_interval(project['readiness']['gate_lower'], project['readiness']['gate_upper'])} |",
        f"| Project readiness index | {fmt_interval(project['readiness']['lower'], project['readiness']['upper'])} |",
        f"| Gate evidence coverage | {fmt_pct(project['readiness']['gate_coverage'])} |",
        f"| Model evidence coverage | {fmt_pct(project['readiness']['model_coverage'])} |",
        f"| Effort covered by the index | {project['readiness']['effort_months']:.2f} developer-months |",
    ]
    m1 = next((m for m in milestones if m["id"] == "M1"), None)
    if m1:
        lit_criterion = next((c for c in m1["gate"]["criteria"] if c["id"] == "lit"), None)
        if lit_criterion and lit_criterion["measured"]:
            out.append(f"| M1 lit correctness | {fmt_pct(lit_criterion['score'])} |")
        out += [
            f"| M1 gate readiness | {fmt_interval(m1['gate']['lower'], m1['gate']['upper'])} |",
            f"| M1 deliverable readiness | {fmt_interval(m1['deliverable']['lower'], m1['deliverable']['upper'])} |",
        ]
    out += [
        "",
        "## Milestones",
        "",
        "| M | Milestone | Status | Overall | Gate | Deliverable | Gate cov. | Model cov. | Effort (mo) |",
        "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for milestone in milestones:
        effort = f"{milestone['effort_months']:.2f}"
        if milestone["effort_approximate"]:
            effort += " approx"
        out.append(
            f"| {milestone['id']} | {milestone['title']} | {milestone['status']} | "
            f"{fmt_interval(milestone['score']['lower'], milestone['score']['upper'])} | "
            f"{fmt_interval(milestone['gate']['lower'], milestone['gate']['upper'])} | "
            f"{fmt_interval(milestone['deliverable']['lower'], milestone['deliverable']['upper'])} | "
            f"{fmt_pct(milestone['gate']['coverage'])} | "
            f"{fmt_pct(milestone['score']['coverage'])} | {effort} |"
        )

    out += [
        "",
        "## Criteria",
        "",
        "| M | Dimension | Criterion | Weight | Score | Measured | Evidence |",
        "| --- | --- | --- | ---: | ---: | --- | --- |",
    ]
    for milestone in milestones:
        for dimension in DIMENSIONS:
            for criterion in milestone[dimension]["criteria"]:
                out.append(
                    f"| {milestone['id']} | {dimension} | {criterion['title']} | "
                    f"{criterion['weight']:.1f} | {fmt_pct(criterion['score'])} | "
                    f"{'yes' if criterion['measured'] else 'no'} | {evidence_summary(criterion)} |"
                )

    lit = details["lit"]
    if lit.get("available"):
        out += [
            "",
            "## M1 detail: lit",
            "",
            "| Suite | Tests using Rust tools | Pass + XFAIL | FAIL | UNSUPPORTED | Rate |",
            "| --- | ---: | ---: | ---: | ---: | ---: |",
        ]
        for suite, row in lit["suites"].items():
            out.append(
                f"| {suite} | {row['total']} | {row['pass_xfail']} | {row['fail']} | "
                f"{row['unsupported']} | {fmt_pct(row['ratio'])} |"
            )
        rust = lit["rust"]
        out.append(
            f"| **Total** | **{rust['total']}** | **{rust['pass_xfail']}** | **{rust['fail']}** | "
            f"**{rust['unsupported']}** | **{fmt_pct(rust['ratio'])}** |"
        )
        out += [
            "",
            f"All {lit['all']['total']} tests in the ledger: {lit['all']['pass_xfail']} pass or "
            f"XFAIL ({fmt_pct(lit['all']['ratio'])}). The M1 gate is the Rust-tool column.",
        ]

    sweep = details["sweep"]
    if sweep.get("available"):
        out += [
            "",
            "## IR sweep (all llvm/test)",
            "",
            "| State | Files |",
            "| --- | ---: |",
        ]
        for state, count in sweep["states"].items():
            out.append(f"| {state} | {count:,} |")
        out.append(f"| **total** | **{sweep['total']:,}** |")
        out += [
            "",
            f"Same as C++: {fmt_pct(sweep['same_ratio'])}. C++ gives no answer for "
            f"{sweep['no_cpp_answer']:,} files.",
        ]

    perf = details["perf"]
    if perf.get("available"):
        out += [
            "",
            "## M1 detail: performance",
            "",
            "| Tool | C++ ms | Rust ms | Speedup | Gate wall | RSS C++ KiB | RSS Rust KiB | Ratio | Gate RSS |",
            "| --- | ---: | ---: | ---: | --- | ---: | ---: | ---: | --- |",
        ]
        for check_tool in ("assemble", "disassemble (C++ bitcode)"):
            row = perf["results"].get(check_tool, {})
            wall_check = next((c for c in perf["checks"]
                               if c["tool"] == check_tool and c["label"] == "wall"), {})
            rss_check = next((c for c in perf["checks"]
                              if c["tool"] == check_tool and c["label"] == "RSS"), {})
            out.append(
                f"| {check_tool} | {row.get('cpp_wall_ms', 0):.1f} | "
                f"{row.get('rust_wall_ms', 0):.1f} | {row.get('speedup_wall', 0):.2f}x | "
                f"{'PASS' if wall_check.get('pass') else 'FAIL'} | "
                f"{row.get('cpp_peak_rss_kib', 0):,} | {row.get('rust_peak_rss_kib', 0):,} | "
                f"{row.get('rss_ratio_rust_over_cpp', 0):.2f}x | "
                f"{'PASS' if rss_check.get('pass') else 'FAIL'} |"
            )
        out += [
            "",
            f"Threshold checks passed: {perf['passed']} / {perf['total']}. "
            "The baseline is for the upstream/Rust revisions in the snapshot above; "
            "check the warnings before quoting it as current.",
        ]

    port_map = details["port_map"]
    out += [
        "",
        "## Port map and upstream backlog",
        "",
        "| Milestone | Components | Parity | Partial | Planned |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for milestone in milestones:
        components = [c for c in port_map if c["milestone"] == milestone["id"]]
        if not components:
            continue
        out.append(
            f"| {milestone['id']} | {len(components)} | "
            f"{sum(1 for c in components if c['status'] == 'parity')} | "
            f"{sum(1 for c in components if c['status'] == 'partial')} | "
            f"{sum(1 for c in components if c['status'] == 'planned')} |"
        )
    upstream = details["upstream"]
    if upstream.get("available"):
        out += [
            "",
            f"Upstream commits touching ported components after their `synced_upstream`: "
            f"**{upstream['total']}** across {len(upstream['by_component'])} components.",
        ]

    inventory = details["inventory"]
    out += [
        "",
        "## Code inventory",
        "",
        "| Item | Value |",
        "| --- | ---: |",
        f"| Source LOC | {inventory['source_loc']:,} |",
        f"| Source files | {inventory['source_files']:,} |",
        f"| Test LOC | {inventory['test_loc']:,} |",
        f"| `#[test]` functions | {inventory['test_functions']:,} |",
        f"| Fuzz targets | {inventory['fuzz_targets']:,} |",
        f"| Fuzz regression inputs | {inventory['fuzz_regressions']:,} |",
        f"| Differential fixtures | {inventory['corpus_fixtures']:,} |",
        "",
        "| Crate | Source LOC |",
        "| --- | ---: |",
    ]
    for crate, loc in inventory["source_loc_by_crate"].items():
        out.append(f"| {crate} | {loc:,} |")

    out += ["", "## Warnings", ""]
    if report["warnings"]:
        out += ["| Level | Code | Message |", "| --- | --- | --- |"]
        for warning in report["warnings"]:
            out.append(f"| {warning['level']} | `{warning['code']}` | {warning['message']} |")
    else:
        out.append("None.")

    out += [
        "",
        "## Inputs",
        "",
        "| Input | SHA-256 (first 16) |",
        "| --- | --- |",
    ]
    for path, digest in snapshot["inputs"].items():
        out.append(f"| `{path}` | `{(digest or 'missing')[:16]}` |")
    out.append("")
    return "\n".join(out)


# ---------------------------------------------------------------------------
# CLI


def canonical_json(report: dict[str, Any]) -> str:
    return json.dumps(report, indent=2, sort_keys=True, ensure_ascii=True) + "\n"


def write_outputs(directory: Path, json_text: str, md_text: str) -> None:
    directory.mkdir(parents=True, exist_ok=True)
    for name, text in (("progress.json", json_text), ("progress.md", md_text)):
        path = directory / name
        temporary = path.with_suffix(path.suffix + ".tmp")
        temporary.write_text(text)
        temporary.replace(path)


def check_outputs(directory: Path, json_text: str, md_text: str) -> int:
    failed = False
    for name, text in (("progress.json", json_text), ("progress.md", md_text)):
        path = directory / name
        try:
            current = path.read_text()
        except FileNotFoundError:
            print(f"rn_progress: {display_path(path)} is missing; run --update")
            failed = True
            continue
        if current == text:
            continue
        failed = True
        print(f"rn_progress: {display_path(path)} is out of date")
        diff = list(difflib.unified_diff(current.splitlines(), text.splitlines(),
                                         fromfile=str(path), tofile="generated", lineterm=""))
        for line in diff[:60]:
            print(line)
        if len(diff) > 60:
            print(f"... {len(diff) - 60} more diff lines")
    if failed:
        print("rn_progress: run `python3 utils/rust-native/rn_progress.py --update`")
        return 1
    return 0


def self_test() -> int:
    errors = validate_model(load_toml(MODEL_PATH))
    if errors:
        for error in errors:
            print(f"rn_progress: model: {error}")
        return 1
    first = build_report(load_toml(MODEL_PATH))
    second = build_report(load_toml(MODEL_PATH))
    first_json = canonical_json(first)
    second_json = canonical_json(second)
    if first_json != second_json:
        print("rn_progress: self-test failed: two runs differ")
        return 1
    if markdown_report(first) != markdown_report(second):
        print("rn_progress: self-test failed: Markdown differs between runs")
        return 1
    for milestone in first["milestones"]:
        score = milestone["score"]
        if not 0.0 <= score["lower"] <= score["upper"] <= 1.0:
            print(f"rn_progress: self-test failed: {milestone['id']} score out of order: {score}")
            return 1
        if not 0.0 <= score["coverage"] <= 1.0:
            print(f"rn_progress: self-test failed: {milestone['id']} coverage out of range")
            return 1
        if milestone["status"] not in STATUSES:
            print(f"rn_progress: self-test failed: {milestone['id']} status {milestone['status']!r}")
            return 1
    markdown = markdown_report(first)
    for heading in ("# rust-native progress report", "## Formula", "## Milestones",
                    "## Criteria", "## Warnings", "## Inputs"):
        if heading not in markdown:
            print(f"rn_progress: self-test failed: Markdown misses {heading!r}")
            return 1
    print(f"rn_progress: self-test ok ({len(first['milestones'])} milestones, "
          f"{first['project']['gate_criteria']['total']} gate criteria, "
          f"{first['project']['deliverable_criteria']['total']} deliverable criteria)")
    return 0


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true",
                      help="fail when the committed report is out of date")
    mode.add_argument("--update", action="store_true",
                      help="write docs/rust-native/status/progress.{json,md}")
    mode.add_argument("--self-test", action="store_true",
                      help="validate the model and determinism without touching the report")
    parser.add_argument("--out", type=Path,
                        help="write or check in this directory instead of docs/rust-native/status")
    parser.add_argument("--quiet", action="store_true", help="suppress the success summary")
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    if args.self_test:
        return self_test()
    model = load_toml(MODEL_PATH)
    errors = validate_model(model)
    if errors:
        for error in errors:
            print(f"rn_progress: model: {error}")
        return 1
    report = build_report(model)
    json_text = canonical_json(report)
    md_text = markdown_report(report)
    directory = args.out or STATUS
    if args.update:
        write_outputs(directory, json_text, md_text)
        if not args.quiet:
            print(f"rn_progress: wrote {display_path(directory / 'progress.json')} and "
                  f"{display_path(directory / 'progress.md')}")
        return 0
    if args.check:
        return check_outputs(directory, json_text, md_text)
    sys.stdout.write(md_text)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ProgressError as error:
        print(f"rn_progress: {error}", file=sys.stderr)
        sys.exit(1)
