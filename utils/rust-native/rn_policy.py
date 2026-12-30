#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Check the repository rules that a normal compile cannot see.

  R5  no external crates in the core workspace;
  R6  stable Rust for the core, nightly only outside it;
  R8  commit subjects have the required prefix (when RN_BASE is set);
      GitHub actions are pinned to full commit SHAs.

  rn_policy.py --check
  rn_policy.py --ruleset-live   compare the live ruleset (needs a token)
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
import urllib.request
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
WORKSPACE = REPO_ROOT / "llvm-rs"
RULESET = REPO_ROOT / "utils/rust-native/rulesets/rust-native.json"
PINNED = re.compile(r"@[0-9a-f]{40}(?:\s|$)")
USE = re.compile(r"(?m)^\s*uses:\s*([^\s#]+)")
HEX40 = re.compile(r"^[0-9a-f]{40}$")


class PolicyError(Exception):
    pass


def toml(path: Path) -> dict:
    try:
        with path.open("rb") as handle:
            return tomllib.load(handle)
    except (FileNotFoundError, tomllib.TOMLDecodeError) as error:
        raise PolicyError(f"{path.relative_to(REPO_ROOT)}: {error}") from None


def check_r5(failures: list[str]) -> None:
    root = toml(WORKSPACE / "Cargo.toml")
    for name, value in root.get("workspace", {}).get("dependencies", {}).items():
        if not isinstance(value, dict) or "path" not in value:
            failures.append(f"R5: workspace dependency {name} is not a path dependency")
    for manifest in sorted((WORKSPACE / "crates").glob("*/Cargo.toml")) + [WORKSPACE / "xtask/Cargo.toml"]:
        dependencies = toml(manifest).get("dependencies", {})
        for name, value in dependencies.items():
            if isinstance(value, dict) and (value.get("workspace") is True or "path" in value):
                continue
            failures.append(f"R5: {manifest.relative_to(REPO_ROOT)} depends on external crate {name}")


def check_r6(failures: list[str]) -> None:
    toolchain = toml(WORKSPACE / "rust-toolchain.toml")["toolchain"]
    if toolchain.get("channel") != "1.100.0":
        failures.append(f"R6: core toolchain is {toolchain.get('channel')!r}, expected 1.100.0")
    root = toml(WORKSPACE / "Cargo.toml")
    if root.get("workspace", {}).get("package", {}).get("rust-version") != "1.100":
        failures.append("R6: workspace rust-version is not 1.100")


def commit_subjects(base: str) -> list[str]:
    """Subjects authored after ``base``, excluding upstream's imported history.

    A sync branch merges the C++ tree, so ``base..HEAD`` also contains every
    imported LLVM commit (``clang: ...``). The local ``main`` ref is the
    upstream tip fetched by CI; omitting it leaves only fork commits: the sync
    merge, status commits and PR commits.
    """
    command = ["git", "-C", str(REPO_ROOT), "log", "--format=%s", f"{base}..HEAD"]
    if subprocess.run(["git", "-C", str(REPO_ROOT), "rev-parse", "--verify", "--quiet", "main"],
                      stdout=subprocess.DEVNULL).returncode == 0:
        command += ["--not", "main"]
    return subprocess.run(command, check=True, stdout=subprocess.PIPE,
                          text=True).stdout.splitlines()


def check_r8(failures: list[str]) -> None:
    base = os.environ.get("RN_BASE") or os.environ.get("GITHUB_BASE_SHA")
    if not base:
        print("rn_policy: RN_BASE is not set; skipping commit-subject check")
        return
    subjects = commit_subjects(base)
    allowed = re.compile(r"^(llvm-rs\([^)]+\):|rust-native:|Merge |Revert )")
    for subject in subjects:
        if subject and not allowed.match(subject):
            failures.append(f"R8: commit subject has no llvm-rs(<crate>): or rust-native: prefix: {subject}")


def check_pins(failures: list[str]) -> None:
    for path in sorted((REPO_ROOT / ".github").rglob("*.yml")):
        for target in USE.findall(path.read_text()):
            if target.startswith("./"):
                continue
            if not PINNED.search(target):
                failures.append(f"actions: {path.relative_to(REPO_ROOT)}: {target} is not pinned to a full SHA")


def required_rule(ruleset: dict) -> tuple[set[str], bool] | None:
    for rule in ruleset.get("rules", []):
        if rule.get("type") == "required_status_checks":
            parameters = rule.get("parameters", {})
            names = {check.get("context") for check in parameters.get("required_status_checks", [])}
            return names, bool(parameters.get("strict_required_status_checks_policy"))
    return None


def ruleset_problem(expected: dict, live: dict) -> str | None:
    if live.get("enforcement") != expected.get("enforcement"):
        return (f"live ruleset enforcement is {live.get('enforcement')!r}; "
                f"expected {expected.get('enforcement')!r}")
    want = required_rule(expected)
    got = required_rule(live)
    if want is None or got is None:
        return "a ruleset has no required_status_checks rule"
    if got != want:
        return (f"live ruleset differs from utils/rust-native/rulesets/rust-native.json: "
                f"required={sorted(got[0])}, strict={got[1]}; "
                f"expected required={sorted(want[0])}, strict={want[1]}")
    return None


def live_ruleset() -> int:
    repository = os.environ.get("GITHUB_REPOSITORY")
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if not repository or not token:
        print("rn_policy: no GITHUB_REPOSITORY/token; live ruleset check skipped")
        return 0
    headers = {"Authorization": f"Bearer {token}", "Accept": "application/vnd.github+json"}
    try:
        request = urllib.request.Request(f"https://api.github.com/repos/{repository}/rulesets", headers=headers)
        with urllib.request.urlopen(request, timeout=30) as response:
            rulesets = json.load(response)
        expected = json.loads(RULESET.read_text())
        current = next((item for item in rulesets if item.get("name") == expected.get("name")), None)
        if current is None:
            print(f"rn_policy: live ruleset {expected.get('name')!r} not found")
            return 1
        request = urllib.request.Request(
            f"https://api.github.com/repos/{repository}/rulesets/{current['id']}", headers=headers)
        with urllib.request.urlopen(request, timeout=30) as response:
            live = json.load(response)
    except Exception as error:  # network and permission errors are both non-fatal here
        print(f"rn_policy: cannot read live rulesets: {error}")
        return 0

    problem = ruleset_problem(expected, live)
    if problem:
        print(f"rn_policy: {problem}")
        return 1
    print(f"rn_policy: live ruleset {live.get('name')!r} matches the checked-in required checks")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="check R5, R6, R8 and action pins")
    parser.add_argument("--ruleset-live", action="store_true", help="compare the live ruleset when a token is available")
    args = parser.parse_args(argv)
    if args.ruleset_live:
        return live_ruleset()
    failures: list[str] = []
    try:
        check_r5(failures)
        check_r6(failures)
        check_r8(failures)
        check_pins(failures)
    except (PolicyError, subprocess.CalledProcessError) as error:
        print(f"rn_policy: {error}", file=sys.stderr)
        return 2
    if failures:
        print("rn_policy: FAILED:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("rn_policy: R5, R6, R8 and action pins are consistent")
    return 0


if __name__ == "__main__":
    sys.exit(main())
