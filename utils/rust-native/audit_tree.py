#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Audit the `rust-native` tree.

Checks, in order:

  1. Pruned paths (prune-list.txt) contain no file that upstream has.
  2. Every tracked top-level entry is either an oracle path or owned by the
     branch. A new upstream top-level directory must be classified explicitly.
  3. Rule R1: oracle paths (oracle-paths.txt) are byte-identical to the
     upstream commit last merged into this branch. This includes uncommitted
     changes in the working tree.
  4. The LLVM pieces rustc needs are present (targets, tools, files).

Adapted from irhasar/llvm-project@071ae221 .github/scripts/audit_tree.py.
The upstream base is `git merge-base HEAD <upstream>`; `<upstream>` defaults
to `main`, the read-only mirror of llvm/llvm-project.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[1]

# Entries owned by the rust-native branch. `utils` is mixed: utils/docs is an
# oracle path, utils/rust-native is owned.
OWNED_TOP_LEVEL = {
    ".claude",
    ".github",
    "AGENTS.md",
    "CLAUDE.md",
    "README.md",
    "docs",
    "llvm-rs",
    "utils",
}
OWNED_UTILS = {"utils/rust-native", "utils/docs"}

# rustc: compiler/rustc_llvm/build.rs OPTIONAL_COMPONENTS (target names as
# spelled under llvm/lib/Target).
RUSTC_TARGETS = {
    "AArch64", "AMDGPU", "ARM", "AVR", "BPF", "CSKY", "Hexagon", "LoongArch",
    "M68k", "MSP430", "Mips", "NVPTX", "PowerPC", "RISCV", "Sparc", "SystemZ",
    "WebAssembly", "X86", "Xtensa",
}

# rustc: LLVM tools it builds or ships (llvm-tools component), plus the tools
# the differential oracle needs.
REQUIRED_TOOLS = {
    "llc", "lto", "llvm-ar", "llvm-as", "llvm-bcanalyzer", "llvm-config",
    "llvm-cov", "llvm-dis", "llvm-link", "llvm-mc", "llvm-nm", "llvm-objcopy",
    "llvm-objdump", "llvm-profdata", "llvm-readobj", "llvm-shlib", "llvm-size",
    "llubi", "opt",
}

REQUIRED_FILES = [
    "cmake/Modules/FindLibcCommonUtils.cmake",
    "compiler-rt/CMakeLists.txt",
    "compiler-rt/lib/builtins/CMakeLists.txt",
    "libc/shared/math.h",  # LLVMSupport includes ../libc (APFloat).
    "libunwind/CMakeLists.txt",
    "libunwind/src/libunwind.cpp",
    "lld/CMakeLists.txt",
    "llvm/CMakeLists.txt",
    "llvm/docs/LangRef.md",  # the IR specification the Rust port follows
    "llvm/docs/BitCodeFormat.md",
    "llvm/include/llvm/LTO/LTO.h",
    "llvm/include/llvm/Passes/PassBuilder.h",
    "llvm/include/llvm/Plugins/PassPlugin.h",
    "llvm/include/llvm/Target/TargetMachine.h",
    "llvm/test/lit.cfg.py",
    "llvm/utils/FileCheck/CMakeLists.txt",
    "llvm/utils/TableGen/CMakeLists.txt",
    "llvm/utils/lit/lit.py",
    "llvm/utils/not/CMakeLists.txt",
    "third-party/siphash/include/siphash/SipHash.h",
    "third-party/unittest/CMakeLists.txt",
]


def read_list(name: str) -> list[str]:
    lines = (HERE / name).read_text().splitlines()
    return [line.strip() for line in lines if line.strip() and not line.startswith("#")]


def git(*args: str) -> str:
    result = subprocess.run(
        ["git", "-C", str(REPO_ROOT), *args],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    return result.stdout.decode()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--upstream", default="main", help="upstream mirror ref (default: main)")
    parser.add_argument("--base", help="upstream commit to compare oracle paths with, instead of "
                        "merge-base(HEAD, --upstream); sync-upstream.sh passes the commit it is "
                        "merging, because HEAD is still the pre-merge commit at that point")
    args = parser.parse_args()

    failures: list[str] = []
    prune = read_list("prune-list.txt")
    oracle = read_list("oracle-paths.txt")

    try:
        if args.base:
            base = git("rev-parse", "--verify", f"{args.base}^{{commit}}").strip()
        else:
            base = git("merge-base", "HEAD", args.upstream).strip()
    except subprocess.CalledProcessError as error:
        print(f"audit: cannot find merge-base with {args.upstream}: "
              f"{error.stderr.decode().strip()}", file=sys.stderr)
        return 2

    tracked = set(filter(None, git("ls-files", "-z").split("\0")))

    # 1. Pruned paths: nothing that upstream has may remain.
    upstream_pruned = set(filter(None, git("ls-tree", "-r", "-z", "--name-only", base, "--", *prune).split("\0")))
    leftovers = sorted(tracked & upstream_pruned)
    for path in leftovers[:20]:
        failures.append(f"pruned upstream file still tracked: {path}")
    if len(leftovers) > 20:
        failures.append(f"... and {len(leftovers) - 20} more pruned files")

    # 2. Top-level classification.
    oracle_top = {path.split("/", 1)[0] for path in oracle}
    for top in sorted({path.split("/", 1)[0] for path in tracked}):
        if top not in oracle_top and top not in OWNED_TOP_LEVEL:
            failures.append(
                f"unclassified top-level path: {top} (add it to prune-list.txt or "
                "oracle-paths.txt, with an ADR note)")
    for path in sorted(tracked):
        if path.startswith("utils/") and not any(path.startswith(p + "/") for p in OWNED_UTILS):
            if not any(path.startswith(p + "/") for p in prune):
                failures.append(f"unclassified utils path: {path}")

    # 3. R1: oracle paths identical to upstream base (index and worktree).
    changed = [line for line in git("diff", "--name-only", base, "--", *oracle).splitlines() if line]
    untracked = [line for line in git("ls-files", "--others", "--exclude-standard", "--", *oracle).splitlines() if line]
    for path in (changed + untracked)[:20]:
        failures.append(f"R1 violation: oracle path differs from upstream {base[:12]}: {path}")
    if len(changed) + len(untracked) > 20:
        failures.append(f"... and {len(changed) + len(untracked) - 20} more R1 violations")

    # 4. rustc requirements.
    targets = {p.name for p in (REPO_ROOT / "llvm/lib/Target").iterdir() if p.is_dir()}
    for missing in sorted(RUSTC_TARGETS - targets):
        failures.append(f"rustc target missing: llvm/lib/Target/{missing}")
    tools = {p.name for p in (REPO_ROOT / "llvm/tools").iterdir() if p.is_dir()}
    for missing in sorted(REQUIRED_TOOLS - tools):
        failures.append(f"required tool missing: llvm/tools/{missing}")
    for relative in REQUIRED_FILES:
        if not (REPO_ROOT / relative).is_file():
            failures.append(f"required file missing: {relative}")

    if failures:
        print("rust-native tree audit FAILED:", file=sys.stderr)
        for message in failures:
            print(f"  - {message}", file=sys.stderr)
        return 1

    print(f"rust-native tree audit passed (upstream base {base[:12]}): "
          f"{len(prune)} pruned paths clean, {len(oracle)} oracle paths identical (R1), "
          f"{len(RUSTC_TARGETS)} rustc targets and {len(REQUIRED_TOOLS)} tools present.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
