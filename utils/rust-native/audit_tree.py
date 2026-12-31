#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Audit the `rust-native` tree.

Checks, in order:

  1. Pruned paths (prune-list.txt) contain no file that upstream has, and
     every other file of upstream is here or under an oracle path. No path is
     both.
  2. Every tracked top-level entry is either an oracle path or owned by the
     branch. A new upstream top-level directory must be classified explicitly.
  3. Rule R1: oracle paths (oracle-paths.txt) are byte-identical to the
     upstream commit last merged into this branch. This includes uncommitted
     changes in the working tree.
  4. The LLVM pieces rustc needs are present (targets, tools, files).
  5. ADR-0010: every `divergence D-NNNN` cited in llvm-rs/ (Rust sources
     and `.ll` test files) has an entry in docs/rust-native/divergences.md,
     and every open entry is cited by a Rust test: a `.rs` file under a
     `tests/` directory or the body of an inline `#[cfg(test)] mod`.

Adapted from irhasar/llvm-project@071ae221 .github/scripts/audit_tree.py.
The upstream base is `git merge-base HEAD <upstream>`; `<upstream>` defaults
to `main`, the read-only mirror of llvm/llvm-project.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[1]

# ADR-0010 registry of deliberate behaviour differences, and how code cites it.
DIVERGENCES = "docs/rust-native/divergences.md"
DIVERGENCE_CITE = re.compile(r"\bdivergence (D-\d{4})\b")
# Text formats a citation can appear in: Rust sources and IR test files (the
# differential corpus). Binary fixtures such as `.bc` are not scanned. Only
# Rust tests count as evidence: the differential suite needs the oracle to
# accept a fixture before it runs Rust, so a reproduction of an oracle crash
# there would never test Rust.
CITING_EXTENSIONS = (".rs", ".ll")
# The start of an inline test module: `#[cfg(test)]`, maybe more attributes,
# then `mod name {`. A `#[cfg(test)]` on a helper function does not count.
TEST_MODULE = re.compile(
    r"#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{")


def rust_block_end(text: str, open_brace: int) -> int:
    """The offset just past the `}` that closes the `{` at `open_brace`,
    skipping braces in comments, strings, raw strings and char literals.
    Returns len(text) if the block is not closed."""
    depth = 0
    i = open_brace
    n = len(text)
    while i < n:
        c = text[i]
        if text.startswith("//", i):
            i = text.find("\n", i)
            if i == -1:
                return n
        elif text.startswith("/*", i):
            nesting = 1
            i += 2
            while i < n and nesting:
                if text.startswith("/*", i):
                    nesting += 1
                    i += 2
                elif text.startswith("*/", i):
                    nesting -= 1
                    i += 2
                else:
                    i += 1
            continue
        elif c == "r" and re.match(r'r#*"', text[i:i + 66]) and not (i and (text[i - 1].isalnum() or text[i - 1] == "_")):
            hashes = len(re.match(r'r(#*)"', text[i:]).group(1))
            end = text.find('"' + "#" * hashes, i + 2 + hashes)
            i = n if end == -1 else end + 1 + hashes
            continue
        elif c == '"':
            i += 1
            while i < n and text[i] != '"':
                i += 2 if text[i] == "\\" else 1
        elif c == "'":
            # A char literal ('x', '\n', '\u{..}') or a lifetime ('a).
            literal = re.match(r"'(?:\\(?:u\{[0-9a-fA-F]*\}|.)|[^\\'])'", text[i:i + 12])
            if literal:
                i += literal.end()
                continue
        elif c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    return n


def test_module_spans(text: str) -> list[tuple[int, int]]:
    """The extents of the inline test modules of a Rust source."""
    spans = []
    for module in TEST_MODULE.finditer(text):
        spans.append((module.start(), rust_block_end(text, module.end() - 1)))
    return spans


def is_test_citation(path: str, text: str, offset: int) -> bool:
    """Whether the citation at `offset` of `path` is in a Rust test: a `.rs`
    file under a `tests` directory, or inside the body of an inline
    `#[cfg(test)] mod`."""
    if not path.endswith(".rs"):
        return False
    if "tests" in path.split("/")[:-1]:
        return True
    return any(start <= offset < end for start, end in test_module_spans(text))


def check_divergences(registry: str, sources: dict[str, str]) -> tuple[list[str], int]:
    """ADR-0010: `registry` is divergences.md, `sources` maps llvm-rs/ paths
    to their text. Returns the failures and the number of open entries.

    Open entries are `## D-NNNN:` headings before `## Closed`; closed ones are
    `##` or `###` headings after it. Every citation must name an entry, and
    every open entry needs a citation in a test."""
    head, _, tail = registry.partition("\n## Closed")
    open_entries = set(re.findall(r"^## (D-\d{4}):", head, re.MULTILINE))
    closed = set(re.findall(r"^#{2,3} (D-\d{4}):", tail, re.MULTILINE))
    failures: list[str] = []
    tested: set[str] = set()
    for path, text in sorted(sources.items()):
        for match in DIVERGENCE_CITE.finditer(text):
            entry = match.group(1)
            if entry not in open_entries and entry not in closed:
                message = f"divergence {entry} cited in {path} has no entry in {DIVERGENCES}"
                if message not in failures:
                    failures.append(message)
            elif is_test_citation(path, text, match.start()):
                tested.add(entry)
    for entry in sorted(open_entries - tested):
        failures.append(f"divergence {entry} in {DIVERGENCES} is cited by no test in llvm-rs/ "
                        f"(add `divergence {entry}` to the test that covers it)")
    return failures, len(open_entries)


def read_sources(root: Path, paths: list[str]) -> dict[str, str]:
    """The text of each path under llvm-rs/ that can cite a divergence. A
    file deleted from the working tree but not from the index is skipped."""
    sources = {}
    for path in paths:
        if not path.startswith("llvm-rs/") or not path.endswith(CITING_EXTENSIONS):
            continue
        try:
            sources[path] = (root / path).read_text(errors="replace")
        except (FileNotFoundError, IsADirectoryError):
            continue
    return sources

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


def is_under(path: str, roots: list[str]) -> bool:
    return any(path == root or path.startswith(f"{root}/") for root in roots)


def unclassified(upstream: set[str], tracked: set[str], prune: list[str], oracle: list[str]) -> list[str]:
    """Paths of the lists that contradict each other, and upstream paths that
    are gone although no list says so, by their first two components."""
    failures = [f"both pruned and an oracle path: {path}"
                for path in sorted({*(p for p in prune if is_under(p, oracle)),
                                    *(p for p in oracle if is_under(p, prune))})]
    gone = {"/".join(path.split("/")[:2]) for path in upstream - tracked
            if not is_under(path, prune) and not is_under(path, oracle)}
    return failures + [f"upstream path neither here nor in prune-list.txt: {path}" for path in sorted(gone)[:20]]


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
    upstream = set(filter(None, git("ls-tree", "-r", "-z", "--name-only", base).split("\0")))
    upstream_pruned = {path for path in upstream if is_under(path, prune)}
    leftovers = sorted(tracked & upstream_pruned)
    for path in leftovers[:20]:
        failures.append(f"pruned upstream file still tracked: {path}")
    if len(leftovers) > 20:
        failures.append(f"... and {len(leftovers) - 20} more pruned files")
    failures.extend(unclassified(upstream, tracked, prune, oracle))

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

    # 5. ADR-0010: the divergence registry and the tests cite each other.
    # New files count before they are added, so the check works locally too.
    registry = REPO_ROOT / DIVERGENCES
    candidates = sorted(tracked | set(filter(None, git(
        "ls-files", "--others", "--exclude-standard", "-z", "--", "llvm-rs").split("\0"))))
    divergence_failures, entries = check_divergences(
        registry.read_text() if registry.is_file() else "", read_sources(REPO_ROOT, candidates))
    failures.extend(divergence_failures)

    if failures:
        print("rust-native tree audit FAILED:", file=sys.stderr)
        for message in failures:
            print(f"  - {message}", file=sys.stderr)
        return 1

    print(f"rust-native tree audit passed (upstream base {base[:12]}): "
          f"{len(prune)} pruned paths clean, {len(oracle)} oracle paths identical (R1), "
          f"{len(RUSTC_TARGETS)} rustc targets and {len(REQUIRED_TOOLS)} tools present, "
          f"{entries} open divergences cited by tests, {len(tracked):,} tracked files "
          f"({sum(path.startswith('llvm/test/') for path in tracked):,} in llvm/test).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
