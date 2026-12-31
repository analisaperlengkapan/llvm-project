#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Keep the documents of this branch true to what they describe.

  rn_docs.py --check     (`cargo xtask ci` runs it) fails when
    - a generated table is out of date: the ADR index from the ADRs, and the
      required checks in TESTING.md from the ruleset and the workflows;
    - a relative link leads nowhere;
    - a document names a `cargo xtask` command or a script that does not exist;
    - `cargo xtask help` does not name a command;
    - status/README.md does not list exactly the files in status/.
  rn_docs.py --update    writes the generated tables

A table is generated only from the files that decide what it says. There is no
list to keep by hand for it, which could be wrong in the same way as the table.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit

REPO_ROOT = Path(__file__).resolve().parents[2]
DOCS = "docs/rust-native"
TOOLS = "utils/rust-native"
XTASK = "llvm-rs/xtask/src/main.rs"
# The documents this branch owns; the others are LLVM's (rule R1).
OWNED = ("AGENTS.md", "CLAUDE.md", ".claude", DOCS, "llvm-rs")
# Files that status/README.md lists before the first run that writes them.
NOT_WRITTEN_YET = {"perf-baseline.md"}


class DocsError(Exception):
    """A file does not have what a check needs."""


def read(root: Path, path: str) -> str:
    try:
        return (root / path).read_text(encoding="utf-8")
    except FileNotFoundError:
        raise DocsError(f"{path} is missing") from None


def adr_index(root: Path) -> str:
    rows = ["| ADR | Title | Status |", "| --- | --- | --- |"]
    for path in sorted((root / DOCS / "adr").glob("[0-9]*.md")):
        text = path.read_text(encoding="utf-8")
        title = re.match(r"# (\d{4}): (.+)\n", text)
        status = re.search(r"^- Status: (.+)$", text, re.MULTILINE)
        if not title or not status or not path.name.startswith(f"{title[1]}-"):
            raise DocsError(f"{DOCS}/adr/{path.name} needs `# NNNN: Title`, with the number of its name, and `- Status:`")
        rows.append(f"| [{title[1]}]({path.name}) | {title[2]} | {status[1]} |")
    return "\n".join(rows)


def required_checks(root: Path) -> str:
    path = f"{TOOLS}/rulesets/rust-native.json"
    try:
        rules = json.loads(read(root, path))["rules"]
        checks = [check["context"] for rule in rules if rule["type"] == "required_status_checks"
                  for check in rule["parameters"]["required_status_checks"]]
    except json.JSONDecodeError as error:
        raise DocsError(f"{path}: {error}") from None
    except (KeyError, TypeError) as error:
        raise DocsError(f"{path}: {error}") from None
    workflows = {path.name: path.read_text(encoding="utf-8")
                 for path in sorted((root / ".github/workflows").glob("rn-*.yml"))}
    rows = ["| Required check | Workflow | Runs |", "| --- | --- | --- |"]
    for check in checks:
        found = [name for name, text in workflows.items() if re.search(rf"^  {re.escape(check)}:$", text, re.MULTILINE)]
        if len(found) != 1:
            raise DocsError(f"the required check {check} is a job of {len(found)} workflows")
        commands = re.findall(r"^[ -]+(?:run: )?(cargo xtask [a-z-]+(?: --(?:check|rust-only))?"
                              rf"|python3 -m unittest discover"
                              rf"|python3 {TOOLS}/(?!rn_changed)\w+\.py(?: --check)?)(?= |$)",
                              workflows[found[0]], re.MULTILINE)
        if not commands:
            raise DocsError(f"no command of a gate in {found[0]}")
        runs = ", ".join(f"`{command}`" for command in dict.fromkeys(commands))
        rows.append(f"| `{check}` | `{found[0]}` | {runs} |")
    return "\n".join(rows)


# The documents with a generated table, its name there, and what makes it.
GENERATED = [
    (f"{DOCS}/adr/README.md", "adr-index", adr_index),
    (f"{DOCS}/TESTING.md", "required-checks", required_checks),
]


def with_table(text: str, path: str, name: str, table: str) -> str:
    begin, end = f"<!-- BEGIN GENERATED: {name} -->\n", f"\n<!-- END GENERATED: {name} -->"
    if text.count(begin) != 1 or text.count(end) != 1 or text.index(begin) > text.index(end):
        raise DocsError(f"{path} needs one block `BEGIN GENERATED: {name}` to `END GENERATED: {name}`")
    return text[:text.index(begin)] + begin + table + text[text.index(end):]


def update(root: Path) -> None:
    for path, name, render in GENERATED:
        (root / path).write_text(with_table(read(root, path), path, name, render(root)), encoding="utf-8")


def check_generated(root: Path) -> list[str]:
    return [f"{path}: the table {name} is out of date; run `cargo xtask docs --update`"
            for path, name, render in GENERATED
            if with_table(read(root, path), path, name, render(root)) != read(root, path)]


def documents(root: Path) -> dict[str, str]:
    """The Markdown files of this branch, also before `git add`."""
    listed = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", *OWNED],
        check=True, stdout=subprocess.PIPE, text=True).stdout.split("\0")
    return {path: read(root, path) for path in sorted(set(listed))
            if path.endswith(".md") and (root / path).is_file()}


def skip_link_space(text: str, index: int) -> int:
    """Whitespace allowed around a link destination, without a blank line."""
    start = index
    while index < len(text) and text[index] in " \t":
        index += 1
    if index < len(text) and text[index] == "\n":
        index += 1
        while index < len(text) and text[index] in " \t":
            index += 1
        if index < len(text) and text[index] == "\n":
            return start
    return index


def link_targets(prose: str) -> list[str]:
    """Targets of inline Markdown links, with balanced destination parentheses."""
    targets = []
    index = 0
    while index < len(prose):
        close = prose.find("](", index)
        if close < 0:
            break
        start = close + 2
        cursor = skip_link_space(prose, start)
        if cursor >= len(prose):
            break
        if prose[cursor] == "<":
            end = prose.find(">", cursor + 1)
            if end < 0:
                index = start
                continue
            target = prose[cursor + 1:end]
            cursor = end + 1
        else:
            target_start = cursor
            depth = 0
            escaped = False
            while cursor < len(prose):
                char = prose[cursor]
                if escaped:
                    escaped = False
                    cursor += 1
                    continue
                if char == "\\":
                    escaped = True
                    cursor += 1
                    continue
                if char == "(":
                    depth += 1
                elif char == ")":
                    if depth == 0:
                        break
                    depth -= 1
                elif char.isspace():
                    break
                cursor += 1
            if depth != 0 or cursor == target_start:
                index = start
                continue
            target = prose[target_start:cursor]
        after = skip_link_space(prose, cursor)
        spaced = after != cursor
        titled = False
        if spaced and after < len(prose) and prose[after] in "'\"":
            titled = True
            quote = prose[after]
            after += 1
            while after < len(prose):
                char = prose[after]
                if char == "\\":
                    after += 2
                    continue
                if char == quote:
                    after += 1
                    break
                after += 1
            after = skip_link_space(prose, after)
        if after < len(prose) and prose[after] == ")" and (not spaced or titled):
            targets.append(target)
            index = after + 1
        else:
            index = start
    return targets


REFERENCE_DEFINITION = re.compile(
    r"^ {0,3}\[([^\]]+)\]:[ \t]*(?:\n[ \t]+)?(?:<([^>]+)>|(\S+))", re.MULTILINE)
REFERENCE_LINK = re.compile(r"!?\[([^\]]*)\]\[([^\]]*)\]")
HTML_TARGET = re.compile(r"""\b(?:href|src)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))""", re.IGNORECASE)


def _label(text: str) -> str:
    return " ".join(text.split()).casefold()


def _reference_definitions(prose: str) -> dict[str, str]:
    return {_label(match[1]): match[2] or match[3]
            for match in REFERENCE_DEFINITION.finditer(prose) if not match[1].startswith("^")}


def _reference_targets(prose: str, definitions: dict[str, str]) -> list[str]:
    targets = []
    for match in REFERENCE_LINK.finditer(prose):
        label = match[2] or match[1]
        target = definitions.get(_label(label))
        if target is not None:
            targets.append(target)
    return targets


def _html_targets(prose: str) -> list[str]:
    targets = []
    for tag in re.findall(r"<[^>]*>", prose, re.DOTALL):
        for match in HTML_TARGET.finditer(tag):
            targets.append(next(group for group in match.groups() if group is not None))
    return targets


def _local_target(root: Path, path: str, target: str) -> str | None:
    """Why a link target is not a local file in the repository, or None."""
    target = re.sub(r"\\([\\()<>])", r"\1", target)
    parts = urlsplit(target)
    if parts.scheme or parts.netloc:
        return None
    target = unquote(parts.path)
    if not target:
        return None
    base = root if target.startswith("/") else (root / path).parent
    place = (base / target.lstrip("/")).resolve()
    if not place.is_relative_to(root.resolve()):
        return f"{path}: the link {target} leaves the repository"
    if not place.exists():
        return f"{path}: the link {target} leads nowhere"
    return None


LIST_MARKER = re.compile(r"(?P<marker>(?:[-+*]|\d{1,9}[.)]))(?P<pad>[ \t]*)")
FOOTNOTE_MARKER = re.compile(r"\[\^[^\]]+\]:")
ATX_HEADING = re.compile(r"#{1,6}(?:[ \t]|$)")
THEMATIC_BREAK = re.compile(r"(?:[-*_][ \t]*){3,}$")
REFERENCE_DEFINITION_LINE = re.compile(r"^ {0,3}\[[^\]]+\]:[ \t]*$")
TAB_STOP = 4


def _advance(column: int, text: str) -> int:
    for char in text:
        column = column + TAB_STOP - column % TAB_STOP if char == "\t" else column + 1
    return column


def _indent_columns(line: str) -> int:
    return _advance(0, line[:len(line) - len(line.lstrip(" \t"))])


def _marker(line: str) -> tuple[int, int, int, bool, bool] | None:
    """(indent, content column, marker end, code on this line, has text)."""
    lead = line[:len(line) - len(line.lstrip(" \t"))]
    rest = line[len(lead):]
    indent = _advance(0, lead)
    match = LIST_MARKER.match(rest)
    if match:
        marker = match.group("marker")
        pad = match.group("pad")
        if not pad and rest[len(marker):]:
            return None
        end = indent + len(marker)
        padded = _advance(end, pad)
        padding = padded - end
        content = end + padding if 1 <= padding <= 4 else end + 1
        code = padding > 4
        text = rest[len(marker) + len(pad):]
        return indent, content, end, code, bool(code or text)
    match = FOOTNOTE_MARKER.match(rest)
    if match:
        return indent, indent + 4, indent + len(match.group(0)), False, True
    return None


def _block_starter(line: str, indent: int) -> bool:
    if indent > 3:
        return False
    rest = line.lstrip(" \t")
    return bool(ATX_HEADING.match(rest) or THEMATIC_BREAK.match(rest) or rest.startswith(">"))


def _prose(text: str) -> str:
    """Remove code and HTML comments, which are examples, not links.

    Indentation is relative to the active list or footnote: content four
    columns past its content indent is code, while less is a rendered
    continuation. Markers are recognised relative to the container, and
    columns are visual, so tabs and wide markers use the same stops as
    Markdown.
    """
    text = re.sub(r"^[ \t]*(`{3,}|~{3,}).*?^[ \t]*\1[ \t]*$", "", text, flags=re.MULTILINE | re.DOTALL)
    text = re.sub(r"<!--.*?-->", "", text, flags=re.DOTALL)
    text = re.sub(r"`[^`\n]*`", "", text)
    lines: list[str] = []
    containers: list[int] = []
    previous = ""
    paragraph = False
    in_code = False
    code_indent = 0
    for line in text.splitlines():
        if not line.strip():
            lines.append("")
            paragraph = False
            continue
        indent = _indent_columns(line)
        if in_code and indent >= code_indent:
            lines.append("")
            previous = line
            paragraph = False
            continue
        in_code = False
        if REFERENCE_DEFINITION_LINE.match(previous) and indent:
            lines.append(line)
            previous, paragraph = line, False
            continue
        if REFERENCE_DEFINITION_LINE.match(line) and not line.lstrip(" \t").startswith("[^"):
            while containers and indent < containers[-1]:
                containers.pop()
            lines.append(line)
            previous, paragraph = line, False
            continue
        marker = _marker(line)
        if marker:
            marker_indent, content, _end, code, has_text = marker
            while containers and marker_indent < containers[-1]:
                containers.pop()
            if containers:
                allowed = containers[-1] <= marker_indent <= containers[-1] + 3
            else:
                allowed = marker_indent <= 3
            if allowed:
                containers.append(content)
                if code:
                    lines.append("")
                    paragraph = False
                else:
                    lines.append(line)
                    paragraph = has_text
                previous = line
                continue
        if _block_starter(line, indent):
            while containers and indent < containers[-1]:
                containers.pop()
            lines.append(line)
            previous, paragraph = line, False
            continue
        if not paragraph:
            while containers and indent < containers[-1]:
                containers.pop()
        top = containers[-1] if containers else 0
        code = indent >= (top + 4 if containers else 4) and not paragraph
        if code:
            lines.append("")
            in_code, code_indent = True, (top + 4 if containers else 4)
        else:
            lines.append(line)
            paragraph = True
        previous = line
    return "\n".join(lines)


def check_links(root: Path, texts: dict[str, str]) -> list[str]:
    failures = []
    for path, text in texts.items():
        prose = _prose(text)
        definitions = _reference_definitions(prose)
        targets = [*link_targets(prose), *definitions.values(), *_reference_targets(prose, definitions),
                   *_html_targets(prose)]
        seen = set()
        for target in targets:
            if target in seen:
                continue
            seen.add(target)
            failure = _local_target(root, path, target)
            if failure:
                failures.append(failure)
    return failures

def xtask_commands(root: Path) -> set[str]:
    source = read(root, XTASK)
    dispatch = re.search(r"^    let result = match command.*?^    };$", source, re.MULTILINE | re.DOTALL)
    commands = set(re.findall(r'^        "([a-z-]+)"', dispatch[0] if dispatch else "", re.MULTILINE))
    if not commands:
        raise DocsError(f"{XTASK} has no `let result = match command` with the commands")
    return commands


def check_commands(root: Path, texts: dict[str, str]) -> list[str]:
    commands = xtask_commands(root)
    usage = re.search(r'const USAGE: &str = "(.*?)^";', read(root, XTASK), re.MULTILINE | re.DOTALL)
    if not usage:
        raise DocsError(f"{XTASK} has no USAGE")
    helped = set(re.findall(r"^  ([a-z-]+)", usage[1], re.MULTILINE)) | {"help"}
    failures = [f"{XTASK}: USAGE does not name the command {command}" for command in sorted(commands - helped)]
    for path, text in texts.items():
        if path == f"{DOCS}/status/upstream-backlog.md":
            # Its table quotes upstream subjects, not commands of this branch.
            continue
        for command in sorted(set(re.findall(r"\bcargo xtask ([a-z][a-z-]*)", text)) - commands):
            failures.append(f"{path}: there is no command `cargo xtask {command}`")
        for script in sorted(set(re.findall(rf"\b{TOOLS}/[\w-]+\.(?:py|sh)\b", text))):
            if not (root / script).is_file():
                failures.append(f"{path}: there is no script {script}")
    return failures


def check_status_files(root: Path) -> list[str]:
    path = f"{DOCS}/status/README.md"
    rows = re.findall(r"^\| (`.+?`) \| ", read(root, path), re.MULTILINE)
    listed = {name for row in rows for name in re.findall(r"`([^`]+)`", row)}
    present = {file.name for file in (root / DOCS / "status").iterdir()} - {"README.md"}
    return [*(f"{path}: does not say what makes {name}" for name in sorted(present - listed)),
            *(f"{path}: lists {name}, which is not there" for name in sorted(listed - present - NOT_WRITTEN_YET))]


def check(root: Path) -> list[str]:
    texts = documents(root)
    return [*check_generated(root), *check_links(root, texts), *check_commands(root, texts), *check_status_files(root)]


def main(root: Path = REPO_ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="fail if a document is wrong")
    mode.add_argument("--update", action="store_true", help="write the generated tables")
    args = parser.parse_args()
    try:
        if args.update:
            update(root)
        failures = check(root)
    except DocsError as error:
        failures = [str(error)]
    for failure in failures:
        print(f"rn_docs: {failure}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
