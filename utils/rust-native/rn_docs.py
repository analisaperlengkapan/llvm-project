#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Generate and check the generated parts of docs/rust-native.

The data comes from:
  - gates.toml:      gate/command matrix and the AGENTS command list;
  - status-files.toml: the status/README.md table;
  - adr/*.md:        the ADR index.

Prose outside a `<!-- BEGIN GENERATED: name -->` block is never rewritten.
`--check` also runs the branch-scope freshness check and the manifest checks,
and checks relative Markdown links and `cargo xtask` commands, so a document
cannot point at a command, file or stale status report.

  rn_docs.py [--update | --check]
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import tomllib
from pathlib import Path

import rn_branch
import rn_manifest

REPO_ROOT = Path(__file__).resolve().parents[2]
DOCS = REPO_ROOT / "docs/rust-native"
UTILS = REPO_ROOT / "utils/rust-native"
STATUS = DOCS / "status"


class DocsError(Exception):
    pass


def display(path: Path) -> str:
    try:
        return str(path.relative_to(REPO_ROOT))
    except ValueError:
        return str(path)


def read(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except FileNotFoundError:
        raise DocsError(f"{display(path)} is missing") from None


def toml(path: Path) -> dict:
    try:
        with path.open("rb") as handle:
            return tomllib.load(handle)
    except (FileNotFoundError, tomllib.TOMLDecodeError) as error:
        raise DocsError(f"{path.relative_to(REPO_ROOT)}: {error}") from None


def begin(name: str) -> str:
    return f"<!-- BEGIN GENERATED: {name} -->"


def end(name: str) -> str:
    return f"<!-- END GENERATED: {name} -->"


def replace_block(path: Path, name: str, content: str) -> str:
    text = read(path)
    start = text.find(begin(name))
    if start < 0 or text.find(end(name), start) < 0:
        raise DocsError(f"{display(path)} has no generated block {name!r}")
    after = start + len(begin(name))
    finish = text.find(end(name), after)
    return text[:after] + "\n" + content.rstrip("\n") + "\n" + text[finish:]


def status_table() -> str:
    data = toml(UTILS / "status-files.toml")
    rows = ["| File | Producer | Content |", "| --- | --- | --- |"]
    for row in data["file"]:
        rows.append(f"| `{row['name']}` | `{row['producer']}` | {row['content']} |")
    return "\n".join(rows)


def adr_index() -> str:
    rows = ["| ADR | Title | Status |", "| --- | --- | --- |"]
    for path in sorted((DOCS / "adr").glob("[0-9][0-9][0-9][0-9]-*.md")):
        text = read(path)
        heading = re.search(r"^# (\d{4}): (.+)$", text, re.MULTILINE)
        status = re.search(r"^- Status: (.+)$", text, re.MULTILINE)
        if not heading or not status:
            raise DocsError(f"adr/{path.name} has no '# NNNN: title' or '- Status:'")
        rows.append(f"| [{heading[1]}]({path.name}) | {heading[2].strip()} | {status[1].strip()} |")
    return "\n".join(rows)


def gate_table() -> str:
    data = toml(UTILS / "gates.toml")
    rows = ["| Gate | Workflow / job | Commands | Required |", "| --- | --- | --- | --- |"]
    for gate in data["gate"]:
        commands = "<br>".join(f"`{command}`" for command in gate["commands"])
        rows.append(f"| `{gate['name']}` | `{Path(gate['workflow']).name}` / `{gate['job']}` | "
                    f"{commands} | {'yes' if gate['required'] else 'no'} |")
    return "\n".join(rows)


def command_block() -> str:
    data = toml(UTILS / "gates.toml")
    lines = []
    for command in data["command"]:
        lines.append(f"{command['run']:<52} # {command['description']}")
    return "\n".join(lines)


GENERATED = {
    "status-files": (STATUS / "README.md", status_table),
    "adr-index": (DOCS / "adr/README.md", adr_index),
    "gate-matrix": (DOCS / "TESTING.md", gate_table),
    "agents-commands": (REPO_ROOT / "AGENTS.md", command_block),
}


def update() -> None:
    rn_branch.write()
    for name, (path, render) in GENERATED.items():
        path.write_text(replace_block(path, name, render()), encoding="utf-8")
        print(f"rn_docs: updated {path.relative_to(REPO_ROOT)} ({name})")


def check_generated() -> list[str]:
    failures = []
    for name, (path, render) in GENERATED.items():
        expected = replace_block(path, name, render())
        if expected != read(path):
            failures.append(f"{path.relative_to(REPO_ROOT)}: generated block {name} is out of date")
    return failures


LINK = re.compile(r"\[[^\]]*\]\(([^)]+)\)")
XTASK = re.compile(r"\bcargo xtask ([a-z-]+)")
KNOWN = {"help", "oracle", "diff", "lit", "sweep", "perf-guard", "scale", "dist", "bench",
         "upstream-delta", "progress", "docs", "fuzz", "ci"}


def check_links() -> list[str]:
    failures = []
    for path in sorted(DOCS.rglob("*.md")):
        for target in LINK.findall(read(path)):
            target = target.split("#", 1)[0].strip()
            if not target or target.startswith(("http://", "https://", "mailto:", "/")):
                continue
            if target.startswith("<") or " " in target:
                continue
            resolved = (path.parent / target).resolve()
            if not resolved.exists():
                failures.append(f"{path.relative_to(REPO_ROOT)}: broken link {target}")
    return failures


def check_commands() -> list[str]:
    failures = []
    for path in sorted(DOCS.rglob("*.md")):
        text = read(path)
        for match in XTASK.finditer(text):
            if match.group(1) not in KNOWN:
                failures.append(f"{path.relative_to(REPO_ROOT)}: unknown command cargo xtask "
                                f"{match.group(1)}")
        for script in re.findall(r"utils/rust-native/([\w-]+\.py)", text):
            if not (UTILS / script).is_file():
                failures.append(f"{path.relative_to(REPO_ROOT)}: missing script utils/rust-native/{script}")
    return failures


def check_all() -> list[str]:
    failures = check_generated() + check_links() + check_commands()
    for label, checker in (("scope", rn_branch.check), ("manifest", rn_manifest.check)):
        try:
            failures += [f"{label}: {failure}" for failure in checker()]
        except (rn_branch.BranchError, rn_manifest.ManifestError,
                OSError, subprocess.CalledProcessError) as error:
            failures.append(f"{label}: {error}")
    return failures


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--update", action="store_true", help="rewrite generated blocks and status/scope.md")
    mode.add_argument("--check", action="store_true",
                      help="fail if docs, links, commands, manifests or status/scope.md are stale")
    args = parser.parse_args(argv)
    try:
        if args.update:
            update()
            return 0
        failures = check_all()
    except DocsError as error:
        print(f"rn_docs: {error}", file=sys.stderr)
        return 2
    if failures:
        print("rn_docs: documentation check FAILED:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        print("rn_docs: fix the listed files; `cargo xtask docs --update` regenerates docs/scope.md.", file=sys.stderr)
        return 1
    print("rn_docs: generated blocks, links, commands, manifests and scope are current")
    return 0


if __name__ == "__main__":
    sys.exit(main())
