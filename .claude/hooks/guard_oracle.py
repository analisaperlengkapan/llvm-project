#!/usr/bin/env python3
"""Claude Code PreToolUse hook: block file edits under oracle paths (rule R1).

Reads the hook payload on stdin. Exit code 2 blocks the tool call and shows
stderr to Claude. The oracle paths come from utils/rust-native/oracle-paths.txt,
the same list the CI audit uses. Shell commands are not inspected here; the CI
audit (`audit_tree.py`) catches any R1 violation that gets past this hook.
"""

import json
import os
import sys
from pathlib import Path


def main() -> int:
    try:
        payload = json.load(sys.stdin)
    except json.JSONDecodeError:
        return 0
    tool_input = payload.get("tool_input") or {}
    target = tool_input.get("file_path") or tool_input.get("notebook_path")
    if not target:
        return 0

    root = Path(os.environ.get("CLAUDE_PROJECT_DIR") or payload.get("cwd") or ".").resolve()
    oracle_file = root / "utils/rust-native/oracle-paths.txt"
    if not oracle_file.exists():
        return 0  # not on the rust-native branch

    path = Path(target)
    if not path.is_absolute():
        path = Path(payload.get("cwd") or root) / path
    try:
        relative = path.resolve().relative_to(root).as_posix()
    except ValueError:
        return 0  # outside the repository

    oracle = [line.strip() for line in oracle_file.read_text().splitlines()
              if line.strip() and not line.lstrip().startswith("#")]
    for prefix in oracle:
        if relative == prefix or relative.startswith(prefix + "/"):
            print(
                f"Blocked by rule R1: `{relative}` is under the oracle path `{prefix}`, which must "
                "stay identical to upstream LLVM (utils/rust-native/oracle-paths.txt). Put the change "
                "in llvm-rs/, docs/rust-native/ or utils/rust-native/ instead. Upstream changes arrive "
                "only through utils/rust-native/sync-upstream.sh.",
                file=sys.stderr,
            )
            return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
