#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Run unmodified llvm/test suites with selected tools replaced by llvm-rs.

The oracle build (C++ LLVM at the same upstream revision) provides lit,
FileCheck, not, opt and every other tool. An overlay bin directory symlinks
all of them and swaps the mapped tools (default: llvm-as and llvm-dis) for
the llvm-rs binaries. A generated lit site config points llvm_tools_dir at
the overlay; nothing under llvm/ is modified (rule R1).

Results go to a ledger (docs/rust-native/status/lit-ledger.json) that works
as a ratchet. With --check, the command fails when a test that passed in the
ledger no longer passes, and also when the ledger is out of date: a test
passes that it lists as failing, or it was recorded for another upstream
commit. A test that passes and is not recorded could fail again unnoticed.
--update records this run.

The daily upstream sync checks the old ledger against new tests before it
records them: --synced leaves only the regressions to fail.

Usage:
  rn_lit.py [--update | --check [--synced]] [suite ...]
  suites default to Assembler Bitcode Verifier (relative to llvm/test).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_SUITES = ["Assembler", "Bitcode", "Verifier"]
DEFAULT_MAP = ["llvm-as=llvm-as-rust", "llvm-dis=llvm-dis-rust"]
PASSING = {"PASS", "XFAIL"}


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("suites", nargs="*", default=DEFAULT_SUITES)
    parser.add_argument("--oracle-build", type=Path, default=REPO_ROOT / "build/oracle-assert")
    parser.add_argument("--rust-bin", type=Path, default=REPO_ROOT / "build/llvm-rs-target/release")
    parser.add_argument("--overlay", type=Path, default=REPO_ROOT / "build/lit-overlay")
    parser.add_argument("--map", action="append", default=None,
                        help="TOOL=RUST_BINARY (repeatable; default: %s)" % ", ".join(DEFAULT_MAP))
    parser.add_argument("--ledger", type=Path, default=REPO_ROOT / "docs/rust-native/status/lit-ledger.json")
    parser.add_argument("-j", "--jobs", type=int, default=os.cpu_count() or 4)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--update", action="store_true", help="rewrite the ledger with this run")
    mode.add_argument("--check", action="store_true",
                      help="fail on regressions, and on a ledger that is out of date")
    parser.add_argument("--synced", action="store_true",
                        help="with --check, before --update after an upstream merge: only regressions fail")
    args = parser.parse_args()
    if args.synced and not args.check:
        parser.error("--synced needs --check")
    return args


def build_overlay(oracle_bin: Path, rust_bin: Path, overlay_bin: Path, mapping: dict[str, str]) -> None:
    if overlay_bin.exists():
        for entry in overlay_bin.iterdir():
            entry.unlink()
    overlay_bin.mkdir(parents=True, exist_ok=True)
    for entry in oracle_bin.iterdir():
        (overlay_bin / entry.name).symlink_to(entry.resolve())
    for tool, rust_tool in mapping.items():
        target = (rust_bin / rust_tool).resolve()
        if not target.is_file():
            sys.exit(f"rn_lit: missing Rust tool {target} (build llvm-rs with --release first)")
        link = overlay_bin / tool
        if link.exists() or link.is_symlink():
            link.unlink()
        link.symlink_to(target)


def write_site_config(oracle_build: Path, overlay: Path) -> Path:
    source = oracle_build / "test/lit.site.cfg.py"
    text = source.read_text()
    # Resolve the relocatable relative paths against the oracle test directory.
    anchor = repr(str((oracle_build / "test").resolve()))
    text, count = re.subn(r"os\.path\.dirname\(__file__\)", anchor, text)
    if count == 0:
        sys.exit(f"rn_lit: unexpected site config layout in {source}")
    overlay_bin = repr(str((overlay / "bin").resolve()))
    text, count = re.subn(
        r"^config\.llvm_tools_dir = .*$",
        f"config.llvm_tools_dir = lit_config.substitute({overlay_bin})",
        text, flags=re.MULTILINE)
    if count != 1:
        sys.exit(f"rn_lit: expected one llvm_tools_dir line in {source}, found {count}")
    # Private exec root: llvm/test/lit.cfg.py runs tests under
    # <llvm_obj_root>/test. Sharing it with the oracle (or another overlay)
    # lets a Rust tool that fails to write %t silently reuse a stale file a
    # C++ run left behind, which turns a failure into a false PASS.
    exec_root = repr(str((overlay / "exec").resolve()))
    text, count = re.subn(r"^config\.llvm_obj_root = .*$",
                          f"config.llvm_obj_root = {exec_root}", text, flags=re.MULTILINE)
    if count != 1:
        sys.exit(f"rn_lit: expected one llvm_obj_root line in {source}, found {count}")
    site = overlay / "lit.site.cfg.py"
    site.parent.mkdir(parents=True, exist_ok=True)
    site.write_text("# Generated by utils/rust-native/rn_lit.py. Do not edit.\n" + text)
    return site


def write_launcher(overlay: Path, site: Path) -> Path:
    test_cfg = os.path.normcase(str(REPO_ROOT / "llvm/test/lit.cfg.py"))
    launcher = overlay / "llvm-lit-rs.py"
    launcher.write_text(f"""# Generated by utils/rust-native/rn_lit.py. Do not edit.
import os, sys
sys.path.insert(0, {str(REPO_ROOT / 'llvm/utils/lit')!r})
from lit.main import main
main({{'build_mode': '.', 'config_map': {{{test_cfg!r}: {str(site)!r}}}}})
""")
    return launcher


def tests_using(paths: list[Path], tools: list[str]) -> set[str]:
    """Relative test names whose RUN lines invoke one of the mapped tools."""
    pattern = re.compile(r"(?:RUN:|RUN-).*\b(?:%s)\b" % "|".join(map(re.escape, tools)))
    used: set[str] = set()
    for root in paths:
        for file in root.rglob("*"):
            if not file.is_file() or "Inputs" in file.parts:
                continue
            try:
                head = file.read_text(errors="replace")
            except OSError:
                continue
            if pattern.search(head):
                used.add(str(file.relative_to(REPO_ROOT / "llvm/test")))
    return used


def compare(old: dict[str, str], results: dict[str, str], synced: bool) -> int:
    """The ratchet: 1 when a test regressed or, unless upstream was `synced`
    since, when the ledger does not say what the tests do now."""
    # A test upstream deleted is not a regression, unless so many vanish
    # that discovery itself is broken.
    removed = [name for name in old if name not in results]
    for name in removed[:50]:
        print(f"REMOVED-UPSTREAM {name}: {old[name]}")
    if len(removed) > max(20, len(old) // 20):
        sys.exit(f"rn_lit: {len(removed)} of {len(old)} ledger tests were not found; lit discovery is broken")
    regressions = [name for name, code in old.items()
                   if name in results and code in PASSING and results[name] not in PASSING]
    fixed = [name for name, code in old.items()
             if code not in PASSING and results.get(name) in PASSING]
    new = [name for name in results if name not in old]
    for name in regressions[:50]:
        print(f"REGRESSION {name}: {old[name]} -> {results[name]}")
    for name in fixed[:50]:
        print(f"NEWLY-PASSING {name}: {old[name]} -> {results[name]}")
    print(f"rn_lit: {len(regressions)} regressions, {len(fixed)} newly passing, "
          f"{len(new)} new upstream tests, {len(removed)} removed upstream")
    if regressions:
        print("rn_lit: FAIL: tests that passed no longer pass")
        return 1
    if synced or not (fixed or new or removed):
        return 0
    print("rn_lit: FAIL: out of date; run with --update to record the newly passing tests")
    return 1


def main() -> int:
    args = parse_args()
    mapping = dict(item.split("=", 1) for item in (args.map or DEFAULT_MAP))
    oracle_bin = args.oracle_build / "bin"
    if not (oracle_bin / "FileCheck").exists():
        sys.exit(f"rn_lit: oracle build not found at {args.oracle_build} (see docs/rust-native/TESTING.md)")

    build_overlay(oracle_bin, args.rust_bin, args.overlay / "bin", mapping)
    # Start every run from an empty exec root so no %t output survives.
    shutil.rmtree(args.overlay / "exec", ignore_errors=True)
    (args.overlay / "exec/test").mkdir(parents=True)
    site = write_site_config(args.oracle_build, args.overlay)
    launcher = write_launcher(args.overlay, site)

    suite_paths = [REPO_ROOT / "llvm/test" / suite for suite in args.suites]
    with tempfile.NamedTemporaryFile(suffix=".json", delete=False) as handle:
        report = Path(handle.name)
    command = [sys.executable, str(launcher), "-q", "-j", str(args.jobs), "--output", str(report),
               *map(str, suite_paths)]
    subprocess.run(command, cwd=REPO_ROOT)
    data = json.loads(report.read_text())
    report.unlink()

    results: dict[str, str] = {}
    for test in data["tests"]:
        name = test["name"].split(" :: ", 1)[1]
        results[name] = test["code"]
    exercised = tests_using(suite_paths, list(mapping))

    def summarize(names) -> dict[str, int]:
        counts: dict[str, int] = {}
        for name in names:
            counts[results[name]] = counts.get(results[name], 0) + 1
        return dict(sorted(counts.items()))

    rust_names = sorted(name for name in results if name in exercised)
    summary = {
        "all": summarize(results),
        "exercising_rust_tools": summarize(rust_names),
    }
    rust_pass = sum(1 for name in rust_names if results[name] in PASSING)
    print(f"rn_lit: {len(results)} tests; {len(rust_names)} exercise {', '.join(mapping)}; "
          f"{rust_pass} of those pass ({100.0 * rust_pass / max(len(rust_names), 1):.1f}%)")
    print(f"rn_lit: all={summary['all']}")

    upstream = subprocess.run(["git", "-C", str(REPO_ROOT), "merge-base", "HEAD", "main"],
                              stdout=subprocess.PIPE, text=True).stdout.strip()
    ledger = {
        "schema": 1,
        "generated_by": "utils/rust-native/rn_lit.py",
        "upstream_base": upstream,
        "substitutions": mapping,
        "suites": args.suites,
        "summary": summary,
        "tests": {name: {"code": results[name], "rust": name in exercised} for name in sorted(results)},
    }

    if args.check:
        if not args.ledger.exists():
            sys.exit(f"rn_lit: no ledger at {args.ledger}; run with --update first")
        recorded = json.loads(args.ledger.read_text())
        old = {name: entry["code"] for name, entry in recorded["tests"].items()}
        if not args.synced and recorded["upstream_base"] != upstream:
            print(f"rn_lit: the ledger is of upstream {recorded['upstream_base'][:12]}, "
                  f"this tree of {upstream[:12] or 'an unknown commit (is there a local main?)'}")
            compare(old, results, synced=True)
            print("rn_lit: FAIL: out of date; run with --update to record this upstream commit")
            return 1
        return compare(old, results, args.synced)

    if args.update:
        args.ledger.parent.mkdir(parents=True, exist_ok=True)
        args.ledger.write_text(json.dumps(ledger, indent=1, sort_keys=False) + "\n")
        print(f"rn_lit: wrote {args.ledger.relative_to(REPO_ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
