#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Check the manifests that the branch and its gates depend on.

The files are:
  - docs/rust-native/port-map.toml: every C++/test/Rust path exists;
  - utils/rust-native/oracle-paths.txt and prune-list.txt: disjoint, and
    every tracked top-level path is classified;
  - utils/rust-native/rustc-needs.toml: every rustc target/tool/file exists
    and no product path is pruned;
  - utils/rust-native/gates.toml: every workflow file and job exists;
  - utils/rust-native/status-files.toml: every non-optional status file exists.

  rn_manifest.py --check
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import tomllib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
UTILS = REPO_ROOT / "utils/rust-native"
DOCS = REPO_ROOT / "docs/rust-native"
STATUS = DOCS / "status"
HEX40 = re.compile(r"^[0-9a-f]{40}$")


class ManifestError(Exception):
    pass


def read(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except FileNotFoundError:
        raise ManifestError(f"{path.relative_to(REPO_ROOT)} is missing") from None


def toml(path: Path) -> dict:
    try:
        with path.open("rb") as handle:
            return tomllib.load(handle)
    except (FileNotFoundError, tomllib.TOMLDecodeError) as error:
        raise ManifestError(f"{path.relative_to(REPO_ROOT)}: {error}") from None


def read_list(name: str) -> list[str]:
    return [line.strip() for line in (UTILS / name).read_text().splitlines()
            if line.strip() and not line.lstrip().startswith("#")]


def exists(relative: str) -> bool:
    return (REPO_ROOT / relative).exists()


def check_port_map(failures: list[str]) -> None:
    data = toml(DOCS / "port-map.toml")
    seen: set[str] = set()
    for component in data.get("component", []):
        ident = component.get("id")
        if not ident or not isinstance(ident, str):
            failures.append("port-map: a component has no id")
            continue
        if ident in seen:
            failures.append(f"port-map: duplicate id {ident}")
        seen.add(ident)
        if component.get("status") not in {"planned", "partial", "parity"}:
            failures.append(f"port-map: {ident}: invalid status {component.get('status')!r}")
        for key in ("cpp", "tests", "rust"):
            for path in component.get(key, []):
                if not exists(path):
                    failures.append(f"port-map: {ident}: {key} path does not exist: {path}")
        synced = component.get("synced_upstream")
        if synced not in (None, "none") and not HEX40.match(str(synced)):
            failures.append(f"port-map: {ident}: synced_upstream is not a 40-hex commit or 'none'")


def check_scope(failures: list[str]) -> None:
    oracle = read_list("oracle-paths.txt")
    prune = read_list("prune-list.txt")
    overlap = sorted(set(oracle) & set(prune))
    if overlap:
        failures.append(f"scope: paths are both oracle and pruned: {', '.join(overlap)}")
    for path in oracle:
        if not exists(path):
            failures.append(f"scope: oracle path does not exist: {path}")
    tracked = subprocess.run(["git", "-C", str(REPO_ROOT), "ls-files", "-z"],
                             check=True, stdout=subprocess.PIPE).stdout.decode().split("\0")
    tops = {path.split("/", 1)[0] for path in tracked if path}
    oracle_tops = {path.split("/", 1)[0] for path in oracle}
    owned = {".claude", ".github", "AGENTS.md", "CLAUDE.md", "README.md", "docs", "llvm-rs", "utils"}
    for top in sorted(tops - oracle_tops - owned):
        failures.append(f"scope: unclassified top-level path: {top}")


def check_rustc_needs(failures: list[str]) -> None:
    data = toml(UTILS / "rustc-needs.toml")
    for target in data.get("targets", []):
        if not (REPO_ROOT / "llvm/lib/Target" / target).is_dir():
            failures.append(f"rustc-needs: missing target llvm/lib/Target/{target}")
    for tool in data.get("tools", []):
        if not (REPO_ROOT / "llvm/tools" / tool).is_dir():
            failures.append(f"rustc-needs: missing tool llvm/tools/{tool}")
    for path in data.get("files", []):
        if not exists(path):
            failures.append(f"rustc-needs: missing file {path}")
    prune = read_list("prune-list.txt")
    oracle = read_list("oracle-paths.txt")
    for product in data.get("product", []):
        if any(product == p or product.startswith(p + "/") for p in prune):
            failures.append(f"rustc-needs: product path is pruned: {product}")
        if not any(product == p or product.startswith(p + "/") for p in oracle):
            failures.append(f"rustc-needs: product path is not an oracle path: {product}")


def check_gates(failures: list[str]) -> None:
    data = toml(UTILS / "gates.toml")
    for gate in data.get("gate", []):
        workflow = REPO_ROOT / gate["workflow"]
        if not workflow.is_file():
            failures.append(f"gates: workflow is missing: {gate['workflow']}")
            continue
        text = workflow.read_text()
        if not re.search(rf"(?m)^  {re.escape(gate['job'])}:", text):
            failures.append(f"gates: {gate['name']}: job {gate['job']!r} is not in {gate['workflow']}")


def check_status(failures: list[str]) -> None:
    data = toml(UTILS / "status-files.toml")
    for row in data.get("file", []):
        if row.get("optional"):
            continue
        if not (STATUS / row["name"]).is_file():
            failures.append(f"status: {row['name']} is listed but missing")


def check() -> list[str]:
    failures: list[str] = []
    check_port_map(failures)
    check_scope(failures)
    check_rustc_needs(failures)
    check_gates(failures)
    check_status(failures)
    return failures


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="check all manifests")
    parser.parse_args(argv)
    try:
        failures = check()
    except (ManifestError, subprocess.CalledProcessError) as error:
        print(f"rn_manifest: {error}", file=sys.stderr)
        return 2
    if failures:
        print("rn_manifest: FAILED:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("rn_manifest: port map, scope, rustc needs, gates and status files are consistent")
    return 0


if __name__ == "__main__":
    sys.exit(main())
