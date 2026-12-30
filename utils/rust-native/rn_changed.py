#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Classify a change so expensive CI runs only when it is relevant.

  RN_BASE=<sha> rn_changed.py --github-output "$GITHUB_OUTPUT"
  rn_changed.py --base <sha> --field oracle

``oracle` is true for changes to llvm-rs, the C++ oracle/test tree, or the
rust-native tooling. `fuzz` is true for changes to llvm-rs, the fuzz seed
directories, or the rust-native tooling. `gate` is true for changes to the
Rust/tooling code or the documents and workflows that the fast gate checks.
A missing base (a new branch or a dispatch) means "run everything": being slow
is safer than missing a change.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
from pathlib import Path

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

def read_roots(name: str) -> tuple[str, ...]:
    path = Path(REPO_ROOT) / "utils/rust-native" / name
    return tuple(line.strip() for line in path.read_text().splitlines()
                 if line.strip() and not line.lstrip().startswith("#"))


ORACLE_ROOTS = ("llvm-rs", "utils/rust-native", ".github/actions/rn-oracle",
                ".github/workflows/rn-oracle-gates.yml", *read_roots("oracle-paths.txt"))
FUZZ_ROOTS = ("llvm-rs", "utils/rust-native", "llvm/test/Assembler", "llvm/test/Bitcode",
              "llvm/test/Verifier", "llvm/test/Feature", ".github/workflows/rn-fuzz.yml")
GATE_ROOTS = ("llvm-rs", "utils/rust-native", "docs", ".github", ".claude")
GATE_FILES = ("AGENTS.md", "CLAUDE.md")


def is_under(path: str, roots: tuple[str, ...]) -> bool:
    return any(path == root or path.startswith(root.rstrip("/") + "/") for root in roots)


def classify(paths: list[str]) -> dict[str, bool]:
    return {
        "oracle": any(is_under(path, ORACLE_ROOTS) for path in paths),
        "fuzz": any(is_under(path, FUZZ_ROOTS) for path in paths),
        "gate": any(is_under(path, GATE_ROOTS) or path in GATE_FILES for path in paths),
    }


def changed(base: str) -> list[str]:
    output = subprocess.run(
        # Two-dot diff: the shallow CI checkout may not have the base's
        # ancestry, so `...` cannot find a merge base. The tree diff is enough.
        ["git", "-C", REPO_ROOT, "diff", "--name-only", base, "HEAD"],
        check=True, stdout=subprocess.PIPE, text=True).stdout
    return [line for line in output.splitlines() if line]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--base", default=os.environ.get("RN_BASE") or os.environ.get("GITHUB_BASE_SHA"))
    parser.add_argument("--github-output", help="append key=true/false to this file")
    parser.add_argument("--field", choices=("oracle", "fuzz", "gate"), help="print one field")
    args = parser.parse_args(argv)
    try:
        fields = {"oracle": True, "fuzz": True} if not args.base else classify(changed(args.base))
    except subprocess.CalledProcessError as error:
        print(f"rn_changed: cannot diff against {args.base}: {error}", file=sys.stderr)
        return 2
    if args.github_output:
        with open(args.github_output, "a", encoding="utf-8") as handle:
            for key, value in fields.items():
                handle.write(f"{key}={'true' if value else 'false'}\n")
    if args.field:
        print(f"{args.field}={'true' if fields[args.field] else 'false'}")
    else:
        print(" ".join(f"{key}={'true' if value else 'false'}" for key, value in fields.items()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
