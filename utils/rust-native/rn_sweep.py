#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Compare llvm-rs with C++ LLVM on every IR file in llvm/test.

lit runs the tests of three suites (rn_lit.py). The other suites test passes
and code generators that llvm-rs does not have yet, but their inputs are IR
too: about 49,000 files of what every front end and target writes. This sweep
gives each of them to C++ `llvm-as | llvm-dis` and to the same steps in
llvm-rs (parse, verify, write bitcode, read it, print) and compares whether
the file is accepted, the messages, and the printed module.

llvm-rs handles all files in a few processes (llvm-rust-sweep), so a sweep
takes about half a minute on 48 cores. The C++ side starts two processes per
file; its results are kept in build/sweep and depend only on the oracle.

Each file gets one state:

  same      the same text, or rejected with the same messages
  text      both accept it, and the printed modules differ
  message   both reject it, and the messages differ
  accepts   C++ rejects it, llvm-rs accepts it
  rejects   C++ accepts it, llvm-rs rejects it
  crash     llvm-rs panics, aborts or runs out of time

A file is not counted when C++ gives no answer to compare with: it crashes,
or its llvm-dis rejects the bitcode its llvm-as wrote. The ledger
(docs/rust-native/status/ir-sweep.txt) lists every file that is not `same`,
and works as a ratchet. With --check, the command fails when a file is worse
than its state in the ledger, and also when the ledger is out of date: a file
is better than it says, or it was recorded for another upstream commit. An
improvement that is not recorded could be lost again unnoticed. --update
records this run.

After an upstream merge the files changed under us, so nothing but a crash can
be blamed on llvm-rs: --synced reports the rest, for the daily sync to record.

Usage:
  rn_sweep.py [--update | --check [--synced]] [--show STATE] [path-prefix ...]
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
TEST_ROOT = REPO_ROOT / "llvm/test"
# Worse states have higher ranks. `text` and `message` cannot turn into each
# other unless acceptance changes, so they share one.
RANK = {"same": 0, "text": 1, "message": 1, "accepts": 2, "rejects": 3, "crash": 4}
# The status of a file that C++ crashes on or cannot read back.
NO_ANSWER = 2
CHUNK = 256
# Per chunk, for a hang; a chunk takes about a second.
TIMEOUT = 300


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("prefixes", nargs="*", help="only files under these paths in llvm/test")
    parser.add_argument("--oracle-bin", type=Path, default=REPO_ROOT / "build/oracle-assert/bin")
    parser.add_argument("--rust-bin", type=Path, default=REPO_ROOT / "build/llvm-rs-target/release")
    parser.add_argument("--work", type=Path, default=REPO_ROOT / "build/sweep")
    parser.add_argument("--ledger", type=Path, default=REPO_ROOT / "docs/rust-native/status/ir-sweep.txt")
    parser.add_argument("--show", choices=[state for state in RANK if state != "same"],
                        help="group the files in this state by their first difference")
    parser.add_argument("-j", "--jobs", type=int, default=os.cpu_count() or 4)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--update", action="store_true", help="rewrite the ledger with this run")
    mode.add_argument("--check", action="store_true",
                      help="fail when a file got worse, or the ledger is out of date")
    parser.add_argument("--synced", action="store_true",
                        help="with --check, before --update after an upstream merge: only a crash fails")
    args = parser.parse_args()
    if args.synced and not args.check:
        parser.error("--synced needs --check")
    return args


def module_text(text: str) -> str:
    """The printed module without the lines that name the input file."""
    lines = (line for line in text.splitlines()
             if not line.startswith(("; ModuleID = ", "source_filename = ")))
    return "\n".join(lines).strip()


def digest(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()


def messages(stderr: str, tool: str, path: str) -> str:
    """Messages without the names of the program and the file."""
    return stderr.replace(tool, "llvm-as").replace(path, "FILE")


def run_cxx(oracle_bin: Path, path: str) -> tuple[int, str]:
    """C++ `llvm-as | llvm-dis` on one file: 0 and the text, 1 and the
    messages, or NO_ANSWER."""
    tool = str(oracle_bin / "llvm-as")
    source = str(TEST_ROOT / path)
    with tempfile.NamedTemporaryFile(suffix=".bc") as bitcode:
        result = subprocess.run([tool, source, "-o", bitcode.name], capture_output=True)
        if result.returncode == 1:
            return 1, messages(result.stderr.decode(errors="replace"), tool, source)
        if result.returncode == 0:
            result = subprocess.run([oracle_bin / "llvm-dis", bitcode.name, "-o", "-"],
                                    capture_output=True)
            if result.returncode == 0:
                return 0, module_text(result.stdout.decode(errors="replace"))
    return NO_ANSWER, ""


def reference_one(oracle_bin: Path, path: str) -> list:
    status, text = run_cxx(oracle_bin, path)
    return [status, digest(text)]


def reference(args: argparse.Namespace, files: list[str]) -> dict[str, list]:
    """[status, digest] of `run_cxx` for each file, from the cache when these
    tools made it."""
    key = hashlib.sha256()
    for tool in ("llvm-as", "llvm-dis"):
        key.update((args.oracle_bin / tool).resolve().read_bytes())
    cache_file = args.work / "reference.json"
    known: dict[str, list] = {}
    if cache_file.is_file():
        cache = json.loads(cache_file.read_text())
        if cache["tools"] == key.hexdigest():
            known = cache["files"]
    # A file is known by its content, so an edited one is run again.
    hashes = {path: hashlib.sha256((TEST_ROOT / path).read_bytes()).hexdigest()[:16] for path in files}
    missing = [path for path in files if known.get(path, [None])[0] != hashes[path]]
    if missing:
        print(f"rn_sweep: C++ results for {len(missing)} files", flush=True)
        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            for path, result in zip(missing, pool.map(lambda p: reference_one(args.oracle_bin, p), missing)):
                known[path] = [hashes[path], *result]
        args.work.mkdir(parents=True, exist_ok=True)
        cache_file.write_text(json.dumps({"tools": key.hexdigest(), "files": known}))
    return {path: known[path][1:] for path in files}


def read_records(data: bytes) -> list[tuple[int, str]]:
    """llvm-rust-sweep's output: `<status> <bytes>\\n<text>\\n` per file. The
    last record is dropped when the process died in the middle of it."""
    records = []
    at = 0
    while (end := data.find(b"\n", at)) >= 0:
        status, size = data[at:end].split()
        text = data[end + 1:end + 1 + int(size)]
        if len(text) < int(size):
            break
        records.append((int(status), text.decode(errors="replace")))
        at = end + 1 + int(size) + 1
    return records


def sweep_chunk(tool: Path, paths: list[str]) -> dict[str, tuple[int, str]]:
    """Runs llvm-rust-sweep on `paths`. A file that ends the process (a stack
    overflow, a hang) is a crash, and the rest runs in a new one."""
    results: dict[str, tuple[int, str]] = {}
    while paths:
        listing = "\n".join(str(TEST_ROOT / path) for path in paths)
        try:
            data = subprocess.run([tool], input=listing.encode(), stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, timeout=TIMEOUT).stdout
        except subprocess.TimeoutExpired as error:
            data = error.stdout or b""
        records = read_records(data)
        for path, (status, text) in zip(paths, records):
            text = module_text(text) if status == 0 else text.replace(str(TEST_ROOT / path), "FILE")
            results[path] = (status, text)
        if len(records) < len(paths):
            results[paths[len(records)]] = (-1, "the process died")
        paths = paths[len(records) + 1:]
    return results


def state_of(cxx: list, rust: tuple[int, str]) -> str | None:
    cxx_status, cxx_digest = cxx
    status, text = rust
    if cxx_status == NO_ANSWER:
        return None
    if status not in (0, 1):
        return "crash"
    if status != cxx_status:
        return "accepts" if status == 0 else "rejects"
    if digest(text) == cxx_digest:
        return "same"
    return "text" if status == 0 else "message"


def read_ledger(path: Path) -> tuple[str, dict[str, str]]:
    """The upstream commit of the ledger, and the state of each file in it."""
    base, states = "", {}
    if path.is_file():
        for line in path.read_text().splitlines():
            if line.startswith("# upstream "):
                base = line.split()[2]
            elif line and not line.startswith("#"):
                state, name = line.split(" ", 1)
                states[name] = state
    return base, states


def write_ledger(path: Path, base: str, states: dict[str, str], skipped: int) -> None:
    counts = collections.Counter(states.values())
    total = len(states)
    lines = [
        "# Generated by `cargo xtask sweep --update` (utils/rust-native/rn_sweep.py).",
        "# Every IR file in llvm/test that llvm-rs and C++ LLVM treat differently.",
        f"# upstream {base}",
        f"# {total} files, and {skipped} on which C++ gives no answer",
        *(f"# {state}: {counts[state]} ({counts[state] / total:.1%})" for state in RANK),
        *(f"{state} {name}" for name, state in sorted(states.items()) if state != "same"),
    ]
    path.write_text("\n".join(lines) + "\n")


def upstream_base() -> str:
    result = subprocess.run(["git", "merge-base", "HEAD", "main"], cwd=REPO_ROOT,
                            capture_output=True, text=True)
    return result.stdout.strip()[:12]


def show(args: argparse.Namespace, states: dict[str, str], rust: dict[str, tuple[int, str]]) -> None:
    """Groups the files in one state by what llvm-rs says about them, or by
    the first line that differs."""
    groups: dict[tuple[str, str], list[str]] = collections.defaultdict(list)

    def shape(line: str) -> str:
        line = re.sub(r'[%@!#][\w.$"-]+', "V", re.sub(r"^.*?: error: ", "", line))
        return re.sub(r"\d+", "N", line)[:120]

    def first_difference(path: str) -> tuple[str, str]:
        _, cxx = run_cxx(args.oracle_bin, path)
        ours, theirs = rust[path][1].splitlines(), cxx.splitlines()
        if args.show == "rejects":
            ours = [line for line in ours if "does not verify" not in line]
            return "", shape(ours[0]) if ours else ""
        at = next((n for n, (a, b) in enumerate(zip(theirs, ours)) if a != b),
                  min(len(ours), len(theirs)))
        pick = lambda lines: shape(lines[at]) if at < len(lines) else "<end>"
        return pick(theirs), pick(ours)

    paths = [path for path, state in states.items() if state == args.show]
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for path, group in zip(paths, pool.map(first_difference, paths)):
            groups[group].append(path)
    for (theirs, ours), members in sorted(groups.items(), key=lambda item: -len(item[1])):
        print(f"{len(members):6d}  {members[0]}")
        if theirs:
            print(f"        C++:  {theirs}")
        print(f"        Rust: {ours}")


def compare(ledger: dict[str, str], states: dict[str, str], rust: dict[str, tuple[int, str]],
            synced: bool) -> int:
    """The ratchet: 1 when a file is not in the state the ledger gives it. A
    file that the ledger does not list was `same`. When upstream was `synced`
    since, a file may be new or changed, and only a crash fails."""
    def before(path: str) -> str:
        return ledger.get(path, "same")

    worse = [path for path, state in states.items() if RANK[state] > RANK[before(path)]]
    better = [path for path, state in states.items() if RANK[state] < RANK[before(path)]]
    for path in worse:
        print(f"{'CHANGED' if synced else 'WORSE'} {path}: {before(path)} -> {states[path]}")
        if states[path] in ("message", "rejects", "crash"):
            print("    " + rust[path][1].strip().replace("\n", "\n    ")[:600])
    # A pull request has to record every improvement, so the list is complete
    # there; a sync may move thousands of files.
    for path in (better[:50] if synced else better):
        print(f"BETTER {path}: {before(path)} -> {states[path]}")
    print(f"rn_sweep: {len(worse)} files are worse than the ledger says, {len(better)} better")
    crashes = [path for path in worse if states[path] == "crash"]
    if synced:
        if crashes:
            print(f"rn_sweep: FAIL: llvm-rs crashes on {len(crashes)} files (rule R7)")
        return 1 if crashes else 0
    if worse:
        print("rn_sweep: FAIL: files got worse")
    elif better:
        print("rn_sweep: FAIL: out of date; run with --update to record the better ones")
    return 1 if worse or better else 0


def main() -> int:
    args = parse_args()
    if args.prefixes and args.update:
        sys.exit("rn_sweep: --update needs every file")
    tool = args.rust_bin / "llvm-rust-sweep"
    if not tool.is_file():
        sys.exit(f"rn_sweep: missing {tool} (cargo xtask sweep builds it)")
    listed = subprocess.run(["git", "ls-files", "-z", "--", "*.ll"], cwd=TEST_ROOT,
                            capture_output=True, check=True).stdout
    files = [name for name in listed.decode().split("\0") if name
             and (not args.prefixes or name.startswith(tuple(args.prefixes)))]
    if not files:
        sys.exit("rn_sweep: no IR files; is llvm/test checked out?")
    cxx = reference(args, files)
    rust: dict[str, tuple[int, str]] = {}
    chunks = [files[at:at + CHUNK] for at in range(0, len(files), CHUNK)]
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for part in pool.map(lambda chunk: sweep_chunk(tool, chunk), chunks):
            rust.update(part)
    states = {path: state for path in files if (state := state_of(cxx[path], rust[path]))}
    counts = collections.Counter(states.values())
    print("rn_sweep: " + ", ".join(f"{counts[state]} {state}" for state in RANK)
          + f" of {len(states)} files ({len(files) - len(states)} without an answer from C++)")
    if args.show:
        show(args, states, rust)
    if args.update:
        write_ledger(args.ledger, upstream_base(), states, len(files) - len(states))
        return 0
    if not args.check:
        return 0
    base, ledger = read_ledger(args.ledger)
    if not base:
        sys.exit(f"rn_sweep: no ledger at {args.ledger}")
    if args.synced or upstream_base() == base:
        return compare(ledger, states, rust, args.synced)
    print(f"rn_sweep: the ledger is of upstream {base}, "
          f"this tree of {upstream_base() or 'an unknown commit (is there a local main?)'}")
    compare(ledger, states, rust, synced=True)
    print("rn_sweep: FAIL: out of date; run with --update to record this upstream commit")
    return 1


if __name__ == "__main__":
    sys.exit(main())
