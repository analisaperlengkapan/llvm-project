#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Report the monorepo branch budget and the ADR-0009 trigger.

`rust-native` is deliberately a monorepo while it stays within the budget in
rustc-needs.toml. Beyond that budget, pruning inside llvm/test or llvm/docs
would destroy the oracle; the branch must move to the ADR-0009 layout.

  rn_branch.py --update   write docs/rust-native/status/scope.md
  rn_branch.py --check    fail if it is stale, or if a budget is exceeded
"""

from __future__ import annotations

import argparse
import subprocess
import sys
import tomllib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
UTILS = REPO_ROOT / "utils/rust-native"
STATUS = REPO_ROOT / "docs/rust-native/status/scope.md"
REPORT = "docs/rust-native/status/scope.md"


class BranchError(Exception):
    pass


def toml(path: Path) -> dict:
    try:
        with path.open("rb") as handle:
            return tomllib.load(handle)
    except (FileNotFoundError, tomllib.TOMLDecodeError) as error:
        raise BranchError(f"{path.relative_to(REPO_ROOT)}: {error}") from None


def read_list(name: str) -> list[str]:
    return [line.strip() for line in (UTILS / name).read_text().splitlines()
            if line.strip() and not line.lstrip().startswith("#")]


def tree() -> list[tuple[int, str]]:
    """(size, path) for every tracked or new unignored file in the worktree.

    Reading the worktree, rather than HEAD, makes `--update` stable when it runs
    before the new files are committed. The report itself is excluded so its
    content cannot change the count it reports.
    """
    output = subprocess.run(
        ["git", "-C", str(REPO_ROOT), "ls-files", "-z", "--cached", "--others",
         "--exclude-standard"], check=True, stdout=subprocess.PIPE).stdout.decode()
    files = []
    for path in output.split("\0"):
        if not path or path == REPORT:
            continue
        try:
            files.append(((REPO_ROOT / path).stat().st_size, path))
        except OSError:
            continue
    return files


def is_under(path: str, roots: list[str]) -> bool:
    return any(path == root or path.startswith(root + "/") for root in roots)


def check_rustc_needs(needs: dict) -> list[str]:
    failures = []
    for target in needs.get("targets", []):
        if not (REPO_ROOT / "llvm/lib/Target" / target).is_dir():
            failures.append(f"missing rustc target llvm/lib/Target/{target}")
    for tool in needs.get("tools", []):
        if not (REPO_ROOT / "llvm/tools" / tool).is_dir():
            failures.append(f"missing rustc tool llvm/tools/{tool}")
    for path in needs.get("files", []):
        if not (REPO_ROOT / path).is_file():
            failures.append(f"missing rustc file {path}")
    prune = read_list("prune-list.txt")
    oracle = read_list("oracle-paths.txt")
    for product in needs.get("product", []):
        if is_under(product, prune):
            failures.append(f"product path is pruned: {product}")
        if not is_under(product, oracle):
            failures.append(f"product path is not an oracle path: {product}")
    return failures


def summarise() -> dict:
    needs = toml(UTILS / "rustc-needs.toml")
    oracle = read_list("oracle-paths.txt")
    files = tree()
    categories = [
        ("oracle", lambda path: is_under(path, oracle)),
        ("owned", lambda path: not is_under(path, oracle)),
        ("llvm/test", lambda path: is_under(path, ["llvm/test"])),
        ("llvm/unittests", lambda path: is_under(path, ["llvm/unittests"])),
        ("llvm/docs", lambda path: is_under(path, ["llvm/docs"])),
        ("compiler-rt/test", lambda path: is_under(path, ["compiler-rt/test"])),
        ("libc/test", lambda path: is_under(path, ["libc/test"])),
        ("lld/test", lambda path: is_under(path, ["lld/test"])),
    ]
    counts = {}
    for name, predicate in categories:
        selected = [(size, path) for size, path in files if predicate(path)]
        counts[name] = (len(selected), sum(size for size, _ in selected))
    total_files = len(files)
    total_bytes = sum(size for size, _ in files)
    budget = needs.get("monorepo", {})
    llvm_test_files = counts["llvm/test"][0]
    triggers = []
    if total_files > budget.get("max_tracked_files", 10**18):
        triggers.append(f"tracked files {total_files:,} > {budget['max_tracked_files']:,}")
    if total_bytes > budget.get("max_tracked_bytes", 10**18):
        triggers.append(f"tracked bytes {total_bytes:,} > {budget['max_tracked_bytes']:,}")
    if llvm_test_files > budget.get("max_llvm_test_files", 10**18):
        triggers.append(f"llvm/test files {llvm_test_files:,} > {budget['max_llvm_test_files']:,}")
    return {
        "files": total_files,
        "bytes": total_bytes,
        "categories": counts,
        "triggers": triggers,
        "needs": needs,
        "failures": check_rustc_needs(needs),
    }


def render(data: dict) -> str:
    needs = data["needs"]
    lines = [
        "# Branch scope",
        "",
        "Generated by `cargo xtask docs --update` (`utils/rust-native/rn_branch.py`).",
        "",
        "`rust-native` keeps the C++ oracle in the same tree while it fits the budget in",
        "`utils/rust-native/rustc-needs.toml`. The test and documentation trees are",
        "**oracle**, not rustc runtime: pruning them would remove the lit/differential",
        "reference. If a limit below is exceeded, the branch moves to ADR-0009 instead of",
        "pruning inside `llvm/`.",
        "",
        f"At this revision: **{data['files']:,} files, {data['bytes'] / 1e9:.2f} GB tracked**.",
        "",
        "| Category | Files | Bytes |",
        "| --- | ---: | ---: |",
    ]
    for name, (files, size) in data["categories"].items():
        lines.append(f"| {name} | {files:,} | {size / 1e6:.1f} MB |")
    lines += [
        "",
        "## ADR-0009 trigger",
        "",
    ]
    if data["triggers"]:
        lines += ["* **met:**", "", *[f"  * {trigger}" for trigger in data["triggers"]]]
    else:
        lines += ["* **not met**: the monorepo is within its budget."]
    lines += [
        "",
        "The limits are:",
        "",
        f"* {needs['monorepo']['max_tracked_files']:,} tracked files;",
        f"* {needs['monorepo']['max_tracked_bytes'] / 1e9:.1f} GB tracked content;",
        f"* {needs['monorepo']['max_llvm_test_files']:,} files under `llvm/test`.",
        "",
        "## rustc needs",
        "",
        f"{len(needs.get('targets', []))} target backends, {len(needs.get('tools', []))} tools and "
        f"{len(needs.get('files', []))} required files. `llvm/test`, `llvm/unittests` and "
        "`llvm/docs` are oracle/specification, not rustc runtime.",
        "",
    ]
    if data["failures"]:
        lines += ["**Missing product requirements:**", ""]
        lines += [f"* {failure}" for failure in data["failures"]]
        lines.append("")
    else:
        lines += ["All product requirements in `rustc-needs.toml` are present.", ""]
    return "\n".join(lines)


def write() -> dict:
    data = summarise()
    STATUS.write_text(render(data), encoding="utf-8")
    return data


def check() -> list[str]:
    data = summarise()
    failures = list(data["failures"])
    if not STATUS.is_file():
        failures.append(f"{REPORT} is missing; run cargo xtask docs --update")
    elif STATUS.read_text(encoding="utf-8") != render(data):
        failures.append(f"{REPORT} is out of date; run cargo xtask docs --update")
    failures.extend(data["triggers"])
    return failures


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--update", action="store_true", help=f"write {REPORT}")
    mode.add_argument("--check", action="store_true", help=f"fail if {REPORT} is stale or a limit is exceeded")
    args = parser.parse_args(argv)
    try:
        data = write() if args.update else None
        failures = [] if args.update else check()
    except (BranchError, OSError, subprocess.CalledProcessError) as error:
        print(f"rn_branch: {error}", file=sys.stderr)
        return 2
    if args.update:
        failures = list(data["failures"]) + list(data["triggers"])
    if failures:
        print("rn_branch: FAILED:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        data = data if data is not None else summarise()
        if data["triggers"]:
            print("rn_branch: execute ADR-0009; do not add more prune rules inside llvm/.", file=sys.stderr)
        elif data["failures"]:
            print("rn_branch: fix the missing rustc product requirements.", file=sys.stderr)
        else:
            print("rn_branch: run cargo xtask docs --update for a fresh scope report.", file=sys.stderr)
        return 1
    if args.update:
        print(f"rn_branch: updated {REPORT} ({data['files']:,} files, {data['bytes'] / 1e9:.2f} GB)")
    else:
        data = summarise()
        print(f"rn_branch: monorepo is within budget ({data['files']:,} files, {data['bytes'] / 1e9:.2f} GB); ADR-0009 not required")
    return 0


if __name__ == "__main__":
    sys.exit(main())
