#!/usr/bin/env python3
"""Compare llvm-as-rust with C++ llvm-as on short sources, most of them wrong.

`llvm-rs/tests/messages/*.txt` holds the cases. Each starts with `>>> <name>`,
then comes the source, and after `<<<` what C++ llvm-as says about it, or `ok`
if it accepts it. The Rust test `crates/tools/tests/messages.rs` compares
llvm-as-rust with that text and needs no oracle.

What the verifier says has the numbers of metadata nodes. C++ numbers them in
the order in which its parser made them, and llvm-as-rust as the printed module
does. So both are compared with the nodes numbered as the text names them.

This script runs both tools. A case fails if what C++ llvm-as says is not what
the file has (`--update` rewrites the files), if llvm-as-rust says something
else, or if C++ llvm-dis prints another module for the bitcode that
llvm-as-rust writes than for that of C++ llvm-as.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
CASES = REPO / "llvm-rs/tests/messages"
TIMEOUT = 60


def read_cases(text: str) -> list[tuple[str, str, str]]:
    """The name, the source and the expected text of each case."""
    cases = []
    for block in ("\n" + text).split("\n>>> ")[1:]:
        name, _, rest = block.partition("\n")
        source, _, expected = rest.partition("\n<<<\n")
        cases.append((name, source.rstrip("\n") + "\n", expected.rstrip("\n")))
    return cases


def write_cases(cases: list[tuple[str, str, str]]) -> str:
    return "".join(
        f">>> {name}\n{source}<<<\n{expected}\n" for name, source, expected in cases
    )


def run(command: list[str]) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(command, capture_output=True, timeout=TIMEOUT, check=False)


def renumber(said: str) -> str:
    """The text with the metadata nodes numbered in the order of their names."""
    numbers: dict[str, str] = {}
    return re.sub(r"!\d+", lambda name: numbers.setdefault(name[0], f"!{len(numbers)}"), said)


def assemble(tool: str, source: Path, bitcode: Path) -> str:
    """What `tool` says about `source`, without its own name and the file's."""
    result = run([tool, str(source), "-o", str(bitcode)])
    if result.returncode == 0:
        return "ok"
    said = result.stderr.decode(errors="replace").replace(f"{tool}: ", "")
    said = said.replace(f"{source}:", "").replace(str(source), "case.ll").rstrip("\n")
    if "does not verify" in said:
        said = renumber(said)
    return said if result.returncode == 1 else f"exit {result.returncode}: {said}"


def disassemble(tool: str, bitcode: Path) -> bytes:
    result = run([tool, str(bitcode), "-o", "-"])
    if result.returncode != 0:
        return b"llvm-dis: " + result.stderr
    # A summary has the path of its module.
    lines = result.stdout.replace(os.fsencode(bitcode), b"case.bc").split(b"\n")
    skip = (b"; ModuleID", b"source_filename")
    return b"\n".join(line for line in lines if not line.startswith(skip))


def compare(
    case: tuple[str, str, str], cxx: Path, rust: Path | None, update: bool
) -> tuple[str, list[str]]:
    """What C++ llvm-as says about the case, and what is wrong with the case."""
    _, source, expected = case
    with tempfile.TemporaryDirectory(prefix="rn-messages-") as directory:
        path = Path(directory) / "case.ll"
        path.write_text(source)
        theirs, ours = Path(directory) / "cxx.bc", Path(directory) / "rust.bc"
        said = assemble(str(cxx / "llvm-as"), path, theirs)
        wrong = []
        if said.startswith("exit "):
            wrong.append(f"C++ llvm-as crashes: {said}")
        elif said != expected and not update:
            wrong.append(f"the file has:\n{expected}\nC++ llvm-as says:\n{said}")
        if rust:
            rust_said = assemble(str(rust / "llvm-as-rust"), path, ours)
            if rust_said != said:
                wrong.append(f"C++ llvm-as says:\n{said}\nllvm-as-rust says:\n{rust_said}")
            elif said == "ok":
                dis = str(cxx / "llvm-dis")
                if disassemble(dis, theirs) != disassemble(dis, ours):
                    wrong.append("C++ llvm-dis prints another module")
        return said, wrong


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--oracle-bin", type=Path, required=True)
    parser.add_argument("--rust-bin", type=Path)
    parser.add_argument("--update", action="store_true")
    parser.add_argument("-j", "--jobs", type=int, default=os.cpu_count() or 1)
    options = parser.parse_args()
    failed = total = 0
    with concurrent.futures.ThreadPoolExecutor(options.jobs) as pool:
        for path in sorted(CASES.glob("*.txt")):
            cases = read_cases(path.read_text())
            results = pool.map(
                lambda case: compare(
                    case, options.oracle_bin, options.rust_bin, options.update
                ),
                cases,
            )
            updated = []
            for (name, source, _), (said, wrong) in zip(cases, results, strict=True):
                updated.append((name, source, said))
                total += 1
                failed += bool(wrong)
                for message in wrong:
                    print(f"FAIL messages {path.name}: {name}\n{message}")
            if options.update:
                path.write_text(write_cases(updated))
    print(f"messages: {total - failed} of {total} cases as C++ LLVM has them")
    return 1 if failed or not total else 0


if __name__ == "__main__":
    sys.exit(main())
