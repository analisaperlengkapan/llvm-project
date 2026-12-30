#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Check the rules of AGENTS.md that no compiler or test sees.

  rn_policy.py --check   (`cargo xtask ci` runs it)
    R3   every source file of a crate in llvm-rs, but for the developer tools
         in DEVELOPER_CRATES, belongs to a component of port-map.toml,
         the paths there exist, and no component is started before its
         milestone, unless an open or closed one needs a part of it
         (`needed_by`)
    R5   no crate depends on one from outside llvm-rs, but for tests
    R6   the toolchain is a stable release, and the documented one
    R8   the subjects of the commits since RN_BASE (origin/rust-native by default)
    and every GitHub action is pinned to a full commit hash

  rn_policy.py --live-rulesets   (rn-ruleset-audit, weekly)
    the rulesets on GitHub are those in rulesets/. Needs `gh`; what it cannot
    read is a failure, too. GitHub shows who can bypass a ruleset only to a
    token that may change it (RN_RULESET_TOKEN in the workflow).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
PORT_MAP = "docs/rust-native/port-map.toml"
BASE = os.environ.get("RN_BASE") or "origin/rust-native"
# Crates in llvm-rs that port nothing, so that R3 does not concern them.
# These are paths, not names: a component named `fuzz` under crates/ is not
# the fuzz harness.
DEVELOPER_CRATES = {"llvm-rs/xtask", "llvm-rs/fuzz"}


class PolicyError(Exception):
    """A rule cannot be checked."""


def toml(path: Path) -> dict:
    try:
        return tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise PolicyError(f"{path}: {error}") from None


def output(*command: str) -> str:
    try:
        return subprocess.run(command, check=True, capture_output=True, text=True).stdout
    except subprocess.CalledProcessError as error:
        raise PolicyError(f"{' '.join(command[:4])} failed: {error.stderr.strip()}") from None


def is_under(path: str, roots: list[str]) -> bool:
    return any(path == root or path.startswith(f"{root}/") for root in roots)


def check_port_map(root: Path) -> list[str]:
    failures = []
    roadmap = (root / "docs/rust-native/ROADMAP.md").read_text(encoding="utf-8")
    current = re.search(r"^- \*\*Open milestone:\*\* M(\d+)", roadmap, re.MULTILINE)
    if not current:
        raise PolicyError("ROADMAP.md has no `- **Open milestone:** M<number>`")
    components = toml(root / PORT_MAP)["component"]
    ids = [component["id"] for component in components]
    failures += [f"R3: two components have the id {name}" for name in sorted({i for i in ids if ids.count(i) > 1})]
    for component in components:
        name = f"R3: {component['id']}"
        rust, synced = component["rust"], component["synced_upstream"]
        failures += [f"{name}: there is no {path}" for key in ("cpp", "tests", "rust") for path in component[key]
                     if not (root / path).exists()]
        if component["status"] == "planned":
            if rust or synced != "none":
                failures.append(f"{name}: is planned, but has Rust paths or a synced_upstream")
            continue
        if not rust or not re.fullmatch(r"[0-9a-f]{40}", synced):
            failures.append(f"{name}: is {component['status']}, but has no Rust path or no full hash in synced_upstream")
        needed = component.get("needed_by", component["milestone"])
        if int(needed.removeprefix("M")) > int(current[1]):
            failures.append(f"{name}: is started, but M{current[1]} is open and the component is of {needed}. If "
                            "M{0} needs a part of it, say so with needed_by = \"M{0}\"".format(current[1]))
    named = [path for component in components for path in component["rust"]]
    crates = [path.parent for pattern in ("*/Cargo.toml", "crates/*/Cargo.toml")
              for path in sorted((root / "llvm-rs").glob(pattern))]
    for path in (path for crate in crates
                 if crate.relative_to(root).as_posix() not in DEVELOPER_CRATES
                 for path in sorted(crate.glob("src/**/*.rs"))):
        file = path.relative_to(root).as_posix()
        if not is_under(file, named):
            failures.append(f"R3: no component of port-map.toml has {file}")
    return failures


def check_dependencies(root: Path) -> list[str]:
    workspace = root / "llvm-rs"
    manifest = toml(workspace / "Cargo.toml")
    shared = manifest["workspace"].get("dependencies", {})
    failures = [f"R5: llvm-rs/Cargo.toml has [{key}], which can replace a crate by another"
                for key in ("patch", "replace") if key in manifest]
    members = sorted({path for member in manifest["workspace"]["members"] for path in workspace.glob(member)})
    for member in members:
        file = member / "Cargo.toml"
        crate = toml(file)
        for table in (crate, *crate.get("target", {}).values()):
            for key in ("dependencies", "build-dependencies"):
                for name, dependency in table.get(key, {}).items():
                    folder = member
                    if isinstance(dependency, dict) and dependency.get("workspace"):
                        dependency, folder = shared.get(name), workspace
                    path = dependency.get("path") if isinstance(dependency, dict) else None
                    if path is None or not (folder / path).resolve().is_relative_to(workspace.resolve()):
                        failures.append(f"R5: {file.relative_to(root)}: {name} in [{key}] is not a crate of llvm-rs")
    return failures


def check_toolchain(root: Path) -> list[str]:
    channel = toml(root / "llvm-rs/rust-toolchain.toml")["toolchain"]["channel"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", channel):
        return [f"R6: the toolchain {channel} is not a stable release"]
    failures = []
    version = toml(root / "llvm-rs/Cargo.toml")["workspace"]["package"]["rust-version"]
    if version != channel.rpartition(".")[0]:
        failures.append(f"R6: rust-version is {version}, but the toolchain is {channel}")
    if f"**R6: Stable Rust {channel}**" not in (root / "AGENTS.md").read_text(encoding="utf-8"):
        failures.append(f"R6: AGENTS.md does not name the toolchain {channel}")
    return failures


def is_titled(subject: str, parents: int) -> bool:
    return bool(re.match(r'(llvm-rs\([\w,-]+\)|rust-native): \S|Revert "', subject)
                or parents > 1 and subject.startswith("Merge "))


def has_ref(git: tuple[str, ...], name: str) -> bool:
    # Without `^{commit}`, git takes any 40 hex digits for a commit it has.
    return subprocess.run([*git, "rev-parse", "--quiet", "--verify", f"{name}^{{commit}}"],
                          stdout=subprocess.DEVNULL).returncode == 0


def check_subjects(root: Path) -> list[str]:
    """R8, for what this branch adds. What it merges from `main` is LLVM's."""
    git = ("git", "-C", str(root))
    if not has_ref(git, BASE):
        if os.environ.get("CI"):
            raise PolicyError(f"no {BASE} to compare with")
        print(f"rn_policy: no {BASE}, so R8 is not checked")
        return []
    revs = [f"{BASE}..HEAD"]
    # A local clone need not have a local `main` branch; origin/rust-native is
    # enough for R8, and the fetched upstream main is an optional exclusion.
    if has_ref(git, "main"):
        revs += ["--not", "main"]
    log = output(*git, "log", "--format=%h%x09%p%x09%s", *revs)
    commits = [line.split("\t", 2) for line in log.splitlines()]
    return [f"R8: {commit} is not titled `llvm-rs(<crate>): ...` or `rust-native: ...`: {subject}"
            for commit, parents, subject in commits if not is_titled(subject, len(parents.split()))]


def job_uses_lines(path: Path, lines: list[str]) -> set[int]:
    """Line numbers of job-level `uses`, which call reusable workflows.

    Workflow YAML may use any indent, quoted keys and an indentless sequence
    after `steps:`. The line is a step when it is in the `steps` block or in
    one of its sequence items; otherwise it is a job-level call.
    """
    if path.parent.name != "workflows":
        return set()
    result = set()
    steps_indent = None
    item_indent = None
    key = re.compile(r"""^(?P<indent> *)(?P<item>- +)?(?P<quote>["']?)(?P<key>[A-Za-z0-9_-]+)(?P=quote)[ \t]*:""")
    for number, line in enumerate(lines):
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        match = key.match(line)
        if not match:
            continue
        indent = len(match["indent"])
        item = bool(match["item"])
        name = match["key"]
        if item_indent is not None and not item and indent <= item_indent:
            item_indent = None
        if steps_indent is not None and indent <= steps_indent and not (item and indent == steps_indent):
            steps_indent = None
            item_indent = None
        if name == "steps" and not item:
            steps_indent = indent
            item_indent = None
        elif name == "uses":
            if item and steps_indent is not None and indent >= steps_indent:
                item_indent = indent
            elif item_indent is not None and indent > item_indent:
                pass
            elif steps_indent is not None and indent > steps_indent:
                # A step mapping line (for example after `- name:`) without a
                # separately recorded item is still inside the steps block.
                pass
            else:
                result.add(number)
        elif item and steps_indent is not None and indent >= steps_indent:
            item_indent = indent
    return result


def quote_starts(text: str, index: int) -> bool:
    """A quote opens a scalar at a line or collection boundary, not in a word."""
    line_start = text.rfind("\n", 0, index) + 1
    prefix = text[line_start:index]
    if not prefix.strip():
        return True
    return prefix.rstrip()[-1] in "[{,:?-"


def strip_comments(text: str) -> str:
    """Remove YAML comments without touching `#` inside a quoted scalar."""
    out = []
    quote = None
    escaped = False
    index = 0
    while index < len(text):
        char = text[index]
        if quote:
            out.append(char)
            if quote == "'" and char == "'":
                if index + 1 < len(text) and text[index + 1] == "'":
                    out.append("'")
                    index += 2
                    continue
                quote = None
            elif quote == '"':
                if escaped:
                    escaped = False
                elif char == "\\":
                    escaped = True
                elif char == '"':
                    quote = None
            index += 1
            continue
        if char in "'\"" and quote_starts(text, index):
            quote = char
            out.append(char)
        elif char == "#" and (index == 0 or text[index - 1].isspace()):
            while index < len(text) and text[index] != "\n":
                index += 1
            continue
        else:
            out.append(char)
        index += 1
    return "".join(out)


def flow_collection(text: str) -> str:
    """The value from `[` or `{` through its matching bracket, across lines."""
    stack = []
    quote = None
    escaped = False
    skip_next = False
    for index, char in enumerate(text):
        if skip_next:
            skip_next = False
            continue
        if quote:
            if quote == "'" and char == "'":
                if index + 1 < len(text) and text[index + 1] == "'":
                    skip_next = True
                else:
                    quote = None
            elif quote == '"' and escaped:
                escaped = False
            elif quote == '"' and char == "\\":
                escaped = True
            elif quote == '"' and char == '"':
                quote = None
            continue
        if char in "'\"" and quote_starts(text, index):
            quote = char
        elif char in "[{":
            stack.append(char)
        elif char in "]}":
            if stack and ((stack[-1] == "[" and char == "]") or (stack[-1] == "{" and char == "}")):
                stack.pop()
                if not stack:
                    return text[:index + 1]
    return text


def strip_quotes(value: str) -> str:
    value = value.strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "'\"":
        return value[1:-1]
    return value


def split_top_level(text: str, separator: str) -> list[str]:
    """Split at a separator that is outside flow collections and quotes."""
    parts = []
    start = 0
    stack = []
    quote = None
    escaped = False
    skip_next = False
    for index, char in enumerate(text):
        if skip_next:
            skip_next = False
            continue
        if quote:
            if quote == "'" and char == "'":
                if index + 1 < len(text) and text[index + 1] == "'":
                    skip_next = True
                else:
                    quote = None
            elif quote == '"' and escaped:
                escaped = False
            elif quote == '"' and char == "\\":
                escaped = True
            elif quote == '"' and char == '"':
                quote = None
            continue
        if char in "'\"" and quote_starts(text, index):
            quote = char
        elif char in "[{":
            stack.append(char)
        elif char in "]}":
            if stack:
                stack.pop()
        elif char == separator and not stack:
            parts.append(text[start:index])
            start = index + 1
    parts.append(text[start:])
    return parts


def flow_events(value: str) -> set[str]:
    """Top-level event names in a flow sequence or mapping."""
    value = value.strip()
    if not value or value[0] not in "[{":
        return set()
    collection = flow_collection(value)
    if not collection or collection[0] != value[0] or collection[-1] not in "]}":
        return set()
    events = set()
    for entry in split_top_level(collection[1:-1], ","):
        entry = entry.strip()
        if not entry:
            continue
        if value[0] == "[":
            # A sequence entry is an event name; a mapping entry is not one.
            if len(split_top_level(entry, ":")) == 1:
                events.add(strip_quotes(entry))
        else:
            events.add(strip_quotes(split_top_level(entry, ":")[0]))
    return events


def block_events(tail: str, on_indent: int) -> set[str]:
    """Top-level event names in a block sequence or mapping after `on:`."""
    entries = []
    for line in tail.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        indent = len(line) - len(line.lstrip())
        content = line.strip()
        if indent <= on_indent and not (indent == on_indent and content.startswith("- ")):
            break
        entries.append((indent, content))
    if not entries:
        return set()
    base = entries[0][0]
    sequence = entries[0][1].startswith("- ")
    events = set()
    for indent, content in entries:
        if sequence:
            if indent == base and content.startswith("- "):
                item = content[2:].strip()
                if len(split_top_level(item, ":")) == 1:
                    events.add(strip_quotes(item))
        elif indent == base:
            events.add(strip_quotes(split_top_level(content, ":")[0]))
    return events


def local_workflow_ok(root: Path, target: Path) -> bool:
    """A reusable workflow is directly under .github/workflows and opts in."""
    if target.suffix not in (".yml", ".yaml") or not target.is_file():
        return False
    if target.parent.resolve() != (root / ".github/workflows").resolve():
        return False
    text = strip_comments(target.read_text(encoding="utf-8"))
    on = re.search(r"""^(?:on|["']on["'])[ \t]*:[ \t]*(.*)$""", text, re.MULTILINE)
    if not on:
        return False
    line_start = text.rfind("\n", 0, on.start()) + 1
    on_indent = len(text[line_start:on.start()]) - len(text[line_start:on.start()].lstrip())
    rest = on[1].strip()
    if rest:
        if rest[0] in "[{":
            events = flow_events(text[on.start(1):].lstrip())
        else:
            events = {strip_quotes(rest)}
    else:
        tail = text[on.end():]
        stripped = tail.lstrip()
        events = flow_events(stripped) if stripped.startswith(("[", "{")) else block_events(tail, on_indent)
    return "workflow_call" in events


def check_actions(root: Path) -> list[str]:
    failures = []
    files = [path for path in (root / ".github").rglob("*") if path.suffix in (".yml", ".yaml")]
    for path in sorted(files):
        lines = path.read_text(encoding="utf-8").splitlines()
        job_uses = job_uses_lines(path, lines)
        for number, line in enumerate(lines):
            match = re.match(r"""^[ -]*(?P<quote>["']?)uses(?P=quote)[ \t]*: *["']?([^\s"'#]+)""", line)
            if not match:
                continue
            action = match[2]
            if action.startswith("./"):
                target = root / action
                if number in job_uses:
                    valid = local_workflow_ok(root, target)
                else:
                    # A step-level local action is a directory with metadata,
                    # or a Docker action whose Dockerfile is its entry point.
                    valid = target.is_dir() and (
                        any((target / name).is_file() for name in ("action.yml", "action.yaml"))
                        or (target / "Dockerfile").is_file())
                if not valid:
                    kind = "reusable workflow" if number in job_uses else "action"
                    failures.append(f"{path.relative_to(root)}: there is no {kind} {action}")
            elif not re.search(r"@(sha256:[0-9a-f]{64}|[0-9a-f]{40})$", action):
                failures.append(f"{path.relative_to(root)}: {action} is not pinned to a full commit hash")
    return failures


def differences(want: object, have: object, place: str) -> list[str]:
    """What the live value lacks or has in another way. Keys that only the
    live one has are GitHub's defaults, but a rule more or less is not."""
    if isinstance(want, dict) and isinstance(have, dict):
        return [difference for key, value in want.items() for difference in (
            differences(value, have[key], f"{place}.{key}") if key in have else [f"{place}.{key} is missing"])]
    if isinstance(want, list) and isinstance(have, list):
        if all(isinstance(item, dict) and "type" in item for item in [*want, *have]):
            return differences_of_rules(want, have, place)
        want, have = (sorted(map(json.dumps, items)) for items in (want, have))
    return [] if want == have else [f"{place} is {have}, not {want}"]


def differences_of_rules(want: list, have: list, place: str) -> list[str]:
    wanted, live = ({rule["type"]: rule for rule in rules} for rules in (want, have))
    extra = [f"{place} has the rule {name}, which the file has not" for name in sorted(live.keys() - wanted.keys())]
    return extra + differences(wanted, live, place)


def check_live_rulesets(root: Path) -> list[str]:
    repository = os.environ.get("GITHUB_REPOSITORY") or "{owner}/{repo}"

    def api(path: str) -> list | dict:
        return json.loads(output("gh", "api", f"repos/{repository}/{path}"))

    # Those of an organization are not for this repository to decide.
    ids = {ruleset["name"]: ruleset["id"] for ruleset in api("rulesets?per_page=100&includes_parents=false")}
    files = {path: json.loads(path.read_text(encoding="utf-8"))
             for path in sorted((root / "utils/rust-native/rulesets").glob("*.json"))}
    # Every ruleset of a branch applies, so one more is a difference as well.
    failures = [f"GitHub has the ruleset {name!r}, which no file has"
                for name in sorted(ids.keys() - {want["name"] for want in files.values()})]
    for path, want in files.items():
        if want["name"] not in ids:
            failures.append(f"{path.name}: GitHub has no such ruleset")
            continue
        live = api(f"rulesets/{ids[want['name']]}")
        if "bypass_actors" not in live:
            # A warning would leave the merge requirements unverified. Fail
            # closed, still compare the fields that this token can see, and
            # tell the administrator which secret supplies the full response.
            failures.append(f"{path.name}: the API did not return bypass_actors; "
                            "set RN_RULESET_TOKEN to a token with Administration write")
            want = {key: value for key, value in want.items() if key != "bypass_actors"}
        failures += differences(want, live, path.name)
    if failures:
        failures.append("an administrator applies the files with utils/rust-native/apply-rulesets.sh, "
                        "and deletes or adds a file for a ruleset that has none")
    return failures


CHECKS = (check_port_map, check_dependencies, check_toolchain, check_subjects, check_actions)


def main(root: Path = REPO_ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="check this tree")
    mode.add_argument("--live-rulesets", action="store_true", help="compare the rulesets on GitHub")
    args = parser.parse_args()
    failures = []
    for check in CHECKS if args.check else (check_live_rulesets,):
        try:
            failures += check(root)
        except PolicyError as error:
            failures.append(str(error))
    for failure in failures:
        print(f"rn_policy: {failure}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
