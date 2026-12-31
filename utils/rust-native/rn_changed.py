#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Whether a pull request changes more than prose.

  python3 utils/rust-native/rn_changed.py >> "$GITHUB_OUTPUT"

prints `code=false` for a pull request that changes only the documents that
`is_prose` names. The Rust job of rn-ci, rn-oracle-gates and rn-fuzz skip those
paths; docs-policy still checks them. For anything else, and for every event
that is not a pull request, it prints `code=true`. So a path that nobody
thought of runs the gates, and does not skip them. rn-ci always checks the
documents, policy, progress and tree audit; only its Rust job skips prose.

GitHub checks out a merge of the pull request into its base, so what the pull
request changes is the difference from the first parent of HEAD.
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
ROOT_DOCUMENTS = {"AGENTS.md", "CLAUDE.md", "README.md"}
# Generated status that no --check validates. A change to it is code, so it
# cannot skip the gates by being Markdown.
GENERATED_PROSE = {"docs/rust-native/status/upstream-backlog.md"}


def is_prose(path: str) -> bool:
    """Only Markdown: docs/rust-native also has the ledgers and the port map."""
    return (path in ROOT_DOCUMENTS or path.endswith(".md") and path.startswith(("docs/rust-native/", ".claude/"))) \
        and path not in GENERATED_PROSE


def changed_paths(root: Path) -> list[str]:
    # A rename must show the old path, too: code can become a document.
    return subprocess.run(
        ["git", "-C", str(root), "diff", "--name-only", "--no-renames", "-z", "HEAD^1", "HEAD"],
        check=True, stdout=subprocess.PIPE).stdout.decode(errors="surrogateescape").split("\0")[:-1]


def changes_code(event: str, root: Path = REPO_ROOT) -> bool:
    if event != "pull_request":
        return True
    paths = changed_paths(root)
    return not paths or not all(map(is_prose, paths))


if __name__ == "__main__":
    code = changes_code(os.environ.get("GITHUB_EVENT_NAME", ""))
    print(f"code={str(code).lower()}")
    print(f"rn_changed: the gates {'run' if code else 'are skipped: only prose changed'}", file=sys.stderr)
