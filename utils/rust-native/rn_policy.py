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
FLOW_CLOSE = {"[": "]", "{": "}"}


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
    source = root / PORT_MAP
    try:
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
    except (KeyError, TypeError) as error:
        raise PolicyError(f"{source}: {error}") from None


def check_dependencies(root: Path) -> list[str]:
    workspace = root / "llvm-rs"
    source = workspace / "Cargo.toml"
    try:
        manifest = toml(source)
        shared = manifest["workspace"].get("dependencies", {})
        failures = [f"R5: llvm-rs/Cargo.toml has [{key}], which can replace a crate by another"
                    for key in ("patch", "replace") if key in manifest]
        members = sorted({path for member in manifest["workspace"]["members"] for path in workspace.glob(member)})
    except (KeyError, TypeError) as error:
        raise PolicyError(f"{source}: {error}") from None
    for member in members:
        file = member / "Cargo.toml"
        try:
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
        except (KeyError, TypeError, AttributeError) as error:
            raise PolicyError(f"{file}: {error}") from None
    return failures


def check_toolchain(root: Path) -> list[str]:
    toolchain = root / "llvm-rs/rust-toolchain.toml"
    try:
        channel = toml(toolchain)["toolchain"]["channel"]
    except (KeyError, TypeError) as error:
        raise PolicyError(f"{toolchain}: {error}") from None
    if not re.fullmatch(r"\d+\.\d+\.\d+", channel):
        return [f"R6: the toolchain {channel} is not a stable release"]
    manifest = root / "llvm-rs/Cargo.toml"
    try:
        version = toml(manifest)["workspace"]["package"]["rust-version"]
    except (KeyError, TypeError) as error:
        raise PolicyError(f"{manifest}: {error}") from None
    failures = []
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


def is_quote_start(text: str, index: int, line_start: int) -> bool:
    """A quote opens a scalar at a line or collection boundary, not in a word."""
    prefix = text[line_start:index]
    if not prefix.strip():
        return True
    return prefix.rstrip()[-1] in "[{,:?-"


def quoted_end(text: str, index: int) -> int:
    """The index just after the quoted scalar that starts at `index`."""
    quote = text[index]
    index += 1
    while index < len(text):
        char = text[index]
        if quote == "'":
            if char == "'":
                if index + 1 < len(text) and text[index + 1] == "'":
                    index += 2
                    continue
                return index + 1
        elif quote == '"':
            if char == "\\":
                index += 2
                continue
            if char == '"':
                return index + 1
        index += 1
    return index


def strip_comments(text: str) -> str:
    """Remove YAML comments without touching `#` inside a quoted scalar."""
    out = []
    index = 0
    line_start = 0
    while index < len(text):
        char = text[index]
        if char in "'\"" and is_quote_start(text, index, line_start):
            end = quoted_end(text, index)
            out.append(text[index:end])
            newline = text.rfind("\n", index, end)
            if newline != -1:
                line_start = newline + 1
            index = end
            continue
        if char == "#" and (index == 0 or text[index - 1].isspace()):
            while index < len(text) and text[index] != "\n":
                index += 1
            continue
        if char == "\n":
            line_start = index + 1
        out.append(char)
        index += 1
    return "".join(out)


def flow_collection(text: str) -> str:
    """The value from `[` or `{` through its matching bracket, across lines."""
    stack = []
    index = 0
    line_start = 0
    while index < len(text):
        char = text[index]
        if char in "'\"" and is_quote_start(text, index, line_start):
            end = quoted_end(text, index)
            newline = text.rfind("\n", index, end)
            if newline != -1:
                line_start = newline + 1
            index = end
            continue
        if char == "\n":
            line_start = index + 1
        elif char in "[{":
            stack.append(char)
        elif char in "]}":
            if stack and FLOW_CLOSE.get(stack[-1]) == char:
                stack.pop()
                if not stack:
                    return text[:index + 1]
        index += 1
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
    index = 0
    line_start = 0
    while index < len(text):
        char = text[index]
        if char in "'\"" and is_quote_start(text, index, line_start):
            end = quoted_end(text, index)
            newline = text.rfind("\n", index, end)
            if newline != -1:
                line_start = newline + 1
            index = end
            continue
        if char == "\n":
            line_start = index + 1
        elif char in "[{":
            stack.append(char)
        elif char in "]}":
            if stack:
                stack.pop()
        elif char == separator and not stack:
            parts.append(text[start:index])
            start = index + 1
        index += 1
    parts.append(text[start:])
    return parts


def event_name(entry: str, mapping: bool) -> str | None:
    """An event name from one flow/block entry, or None for a mapping item."""
    entry = entry.strip()
    if not entry:
        return None
    parts = split_top_level(entry, ":")
    if mapping:
        return strip_quotes(parts[0])
    return strip_quotes(entry) if len(parts) == 1 else None


def flow_events(value: str) -> set[str]:
    """Top-level event names in a flow sequence or mapping."""
    value = value.strip()
    if not value or value[0] not in "[{":
        return set()
    collection = flow_collection(value)
    if not collection or collection[-1] not in "]}":
        return set()
    kind = value[0]
    events = set()
    for entry in split_top_level(collection[1:-1], ","):
        name = event_name(entry, mapping=kind == "{")
        if name is not None:
            events.add(name)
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
                name = event_name(content[2:].strip(), mapping=False)
                if name is not None:
                    events.add(name)
        elif indent == base:
            name = event_name(content, mapping=True)
            if name is not None:
                events.add(name)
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
    on_line = text[line_start:on.start()]
    on_indent = len(on_line) - len(on_line.lstrip())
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


BLOCK_SCALAR = re.compile(r"(?:^|[:\-][ \t]*)[|>][0-9+-]*[ \t]*$")


def mask_block_scalars(text: str) -> str:
    """Blank the body of YAML block scalars, which is shell text, not YAML."""
    lines = text.splitlines(keepends=True)
    out = []
    block_indent = None
    for line in lines:
        body = line.rstrip("\n")
        content = body.strip()
        indent = len(body) - len(body.lstrip())
        if block_indent is not None:
            if not content:
                out.append(line)
                continue
            if indent > block_indent:
                out.append(" " * len(body) + ("\n" if line.endswith("\n") else ""))
                continue
            block_indent = None
        out.append(line)
        if content and BLOCK_SCALAR.search(content):
            block_indent = indent
    return "".join(out)


def uses_in_flow_collection(text: str) -> bool:
    """Whether a `uses` key is inside a flow sequence or mapping."""
    text = mask_block_scalars(text)
    stack = []
    index = 0
    line_start = 0
    while index < len(text):
        char = text[index]
        if char in "'\"" and is_quote_start(text, index, line_start):
            end = quoted_end(text, index)
            if stack and strip_quotes(text[index:end]) == "uses":
                after = end
                while after < len(text) and text[after] in " \t":
                    after += 1
                if after < len(text) and text[after] == ":":
                    return True
            newline = text.rfind("\n", index, end)
            if newline != -1:
                line_start = newline + 1
            index = end
            continue
        if char == "\n":
            line_start = index + 1
        elif char in "[{":
            stack.append(char)
        elif char in "]}":
            if stack:
                stack.pop()
        elif stack and text.startswith("uses", index):
            before = text[index - 1] if index else ""
            after = index + 4
            if not before or not (before.isalnum() or before in "_-"):
                while after < len(text) and text[after] in " \t":
                    after += 1
                if after < len(text) and text[after] == ":":
                    return True
        index += 1
    return False


def check_actions(root: Path) -> list[str]:
    failures = []
    files = [path for path in (root / ".github").rglob("*") if path.suffix in (".yml", ".yaml")]
    for path in sorted(files):
        text = strip_comments(path.read_text(encoding="utf-8"))
        lines = text.splitlines()
        if uses_in_flow_collection(text):
            failures.append(f"{path.relative_to(root)}: uses in a flow collection is not checked; "
                            "write it as a block")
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


def json_file(path: Path) -> object:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        raise PolicyError(f"{path}: {error}") from None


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
        try:
            return json.loads(output("gh", "api", f"repos/{repository}/{path}"))
        except json.JSONDecodeError as error:
            raise PolicyError(f"gh api {path}: {error}") from None

    # Those of an organization are not for this repository to decide.
    try:
        ids = {ruleset["name"]: ruleset["id"] for ruleset in api("rulesets?per_page=100&includes_parents=false")}
    except (KeyError, TypeError) as error:
        raise PolicyError(f"the ruleset list: {error}") from None
    files = {path: json_file(path)
             for path in sorted((root / "utils/rust-native/rulesets").glob("*.json"))}
    wanted = set()
    for path, want in files.items():
        try:
            wanted.add(want["name"])
        except (KeyError, TypeError) as error:
            raise PolicyError(f"{path}: {error}") from None
    # Every ruleset of a branch applies, so one more is a difference as well.
    failures = [f"GitHub has the ruleset {name!r}, which no file has"
                for name in sorted(ids.keys() - wanted)]
    for path, want in files.items():
        name = want["name"]
        if name not in ids:
            failures.append(f"{path.name}: GitHub has no such ruleset")
            continue
        live = api(f"rulesets/{ids[name]}")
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
