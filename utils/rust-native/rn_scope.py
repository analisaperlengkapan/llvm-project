#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Keep changes inside the milestone that is open.

Every changed Rust source should belong to a component in port-map.toml. A
change to a component whose status is `planned` and whose milestone is later
than the open milestone is refused; a partial component can be used by an
earlier milestone (M1 uses the partial M2 intrinsics). A commit whose subject
has the R8-compliant form `rust-native: spike ...` (or
`llvm-rs(<crate>): spike ...`), or RN_SPIKE=1, may cross the line.

  RN_BASE=<base-commit> rn_scope.py --check [--strict]

Without RN_BASE the check is skipped, so a local `cargo xtask ci` without a
base does not need a branch to compare against.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
PORT_MAP = REPO_ROOT / "docs/rust-native/port-map.toml"
ROADMAP = REPO_ROOT / "docs/rust-native/ROADMAP.md"
INFRA = ("llvm-rs/tests/", "llvm-rs/xtask/", "llvm-rs/fuzz/", "llvm-rs/Cargo.toml",
         "llvm-rs/rust-toolchain.toml", ".github/", "docs/", "utils/")


class ScopeError(Exception):
    pass


def milestone_rank(name: str) -> int:
    match = re.fullmatch(r"M(\d+)", name)
    return int(match[1]) if match else 99


def is_spike(subject: str) -> bool:
    return bool(re.match(r"^(?:llvm-rs\([^)]+\)|rust-native):\s*spike\b", subject))


def open_milestone() -> str:
    match = re.search(r"^- \*\*Open milestone:\*\* (M\d+)", ROADMAP.read_text(), re.MULTILINE)
    if not match:
        raise ScopeError("ROADMAP.md has no '## Open milestone' line")
    return match[1]


def components() -> list[dict]:
    with PORT_MAP.open("rb") as handle:
        return tomllib.load(handle).get("component", [])


def component_for(path: str, entries: list[dict]) -> dict | None:
    matches = [entry for entry in entries
               if any(path == root or path.startswith(root.rstrip("/") + "/")
                      for root in entry.get("rust", []))]
    # A file can be named by a file path and by its directory; prefer the
    # longest matching path, which is the specific component.
    return max(matches, key=lambda entry: max(len(root) for root in entry["rust"]), default=None)


def later_planned(path: str, entries: list[dict], current: str) -> dict | None:
    entry = component_for(path, entries)
    if entry and entry.get("status") == "planned" and milestone_rank(entry.get("milestone", "M99")) > milestone_rank(current):
        return entry
    return None


def commit_shas(base: str) -> list[str]:
    command = ["git", "-C", str(REPO_ROOT), "rev-list", "--reverse", f"{base}..HEAD"]
    if subprocess.run(["git", "-C", str(REPO_ROOT), "rev-parse", "--verify", "--quiet", "main"],
                      stdout=subprocess.DEVNULL).returncode == 0:
        command += ["--not", "main"]
    try:
        return subprocess.run(command, check=True, stdout=subprocess.PIPE,
                              text=True).stdout.splitlines()
    except subprocess.CalledProcessError as error:
        raise ScopeError(f"cannot list commits against RN_BASE={base}: {error}") from None


def commit_subject(sha: str) -> str:
    return subprocess.run(["git", "-C", str(REPO_ROOT), "show", "-s", "--format=%s", sha],
                          check=True, stdout=subprocess.PIPE, text=True).stdout.strip()


def commit_paths(sha: str) -> set[str]:
    parents = subprocess.run(["git", "-C", str(REPO_ROOT), "show", "-s", "--format=%P", sha],
                             check=True, stdout=subprocess.PIPE, text=True).stdout.split()
    # A merge carries its parents' changes unchanged. Combined diff (-c)
    # reports only paths changed from every parent, i.e. actual merge
    # resolution; plain -m would also attribute inherited spike paths to the
    # generated test merge.
    combined = ["-c"] if len(parents) > 1 else []
    output = subprocess.run(
        ["git", "-C", str(REPO_ROOT), "diff-tree", "-r", *combined, "--no-commit-id",
         "--name-only", sha], check=True, stdout=subprocess.PIPE, text=True).stdout
    return {line for line in output.splitlines() if line}


def check_changes(changes: list[tuple[str, str]], entries: list[dict], current: str,
                  spike_all: bool = False, strict: bool = False) -> tuple[list[str], list[str]]:
    failures: list[str] = []
    warnings: set[str] = set()
    for path, subject in changes:
        if not path.startswith("llvm-rs/") or not path.endswith(".rs"):
            continue
        if any(path.startswith(prefix) for prefix in INFRA):
            continue
        entry = component_for(path, entries)
        if entry is None:
            if strict:
                failures.append(f"{path}: no port-map component names this Rust file")
            else:
                warnings.add(f"{path}: no port-map component names this Rust file")
            continue
        later = later_planned(path, entries, current)
        if later and not spike_all and not is_spike(subject):
            failures.append(f"{path}: belongs to {later['id']} ({later.get('milestone')}, "
                            f"{later.get('status')}), later than open {current}, in commit {subject!r}; "
                            f"use a `rust-native: spike ...` commit or finish {current} first")
    return failures, sorted(warnings)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--strict", action="store_true", help="also fail on a Rust file no component maps")
    args = parser.parse_args(argv)
    base = os.environ.get("RN_BASE") or os.environ.get("GITHUB_BASE_SHA")
    if not base:
        print("rn_scope: RN_BASE is not set; scope check skipped")
        return 0
    try:
        current = open_milestone()
        entries = components()
        changes: list[tuple[str, str]] = []
        changed: set[str] = set()
        for sha in commit_shas(base):
            subject = commit_subject(sha)
            for path in commit_paths(sha):
                changes.append((path, subject))
                changed.add(path)
        failures, warnings = check_changes(changes, entries, current,
                                           spike_all=os.environ.get("RN_SPIKE") == "1",
                                           strict=args.strict)
    except (ScopeError, OSError, tomllib.TOMLDecodeError, subprocess.CalledProcessError) as error:
        print(f"rn_scope: {error}", file=sys.stderr)
        return 2
    for warning in warnings:
        print(f"rn_scope: warning: {warning}", file=sys.stderr)
    if failures:
        print("rn_scope: FAILED:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print(f"rn_scope: {len(changed)} changed paths are within {current}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
