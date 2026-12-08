#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Compile rustc's C++ LLVM wrapper against the oracle's headers.

rustc reaches LLVM through compiler/rustc_llvm/llvm-wrapper/*.cpp, which use
LLVM's C++ API (ADR-0004). Compiling them in syntax-only mode against the
in-tree oracle shows whether an upstream LLVM change would break rustc's own
LLVM backend, without building rustc. Adapted from
irhasar/llvm-project@071ae221 .github/scripts/check_rustc_wrapper.py; this
version can download the wrapper from a rust-lang/rust ref.
"""

from __future__ import annotations

import argparse
import os
import shlex
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
WRAPPER_FILES = [
    "CoverageMappingWrapper.cpp",
    "LLVMWrapper.h",
    "Linker.cpp",
    "PassWrapper.cpp",
    "RustWrapper.cpp",
    "SuppressLLVMWarnings.h",
    "SymbolWrapper.cpp",
]
RAW = "https://raw.githubusercontent.com/rust-lang/rust/{ref}/compiler/rustc_llvm/llvm-wrapper/{name}"


def run(command: list[str]) -> str:
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=600)
    output = result.stdout.decode(errors="replace")
    if result.returncode != 0:
        raise RuntimeError(f"command failed ({result.returncode}): {shlex.join(command)}\n{output}")
    return output


def fetch(ref: str, into: Path) -> None:
    for name in WRAPPER_FILES:
        with urllib.request.urlopen(RAW.format(ref=ref, name=name), timeout=60) as response:
            (into / name).write_bytes(response.read())


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--build-dir", type=Path, default=REPO_ROOT / "build/oracle-assert")
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--wrapper-dir", type=Path, help="local compiler/rustc_llvm/llvm-wrapper")
    source.add_argument("--rust-ref", default="main", help="rust-lang/rust ref to download (default: main)")
    parser.add_argument("--cxx", default=os.environ.get("CXX", "c++"))
    args = parser.parse_args()

    llvm_config = args.build_dir.resolve() / "bin/llvm-config"
    if not llvm_config.exists():
        raise FileNotFoundError(f"{llvm_config} (run `cargo xtask oracle`)")
    cxxflags = [flag for flag in shlex.split(run([str(llvm_config), "--cxxflags"]))
                if flag.startswith(("-", "/"))]

    with tempfile.TemporaryDirectory(prefix="rustc-wrapper-") as scratch:
        wrapper_dir = args.wrapper_dir.resolve() if args.wrapper_dir else Path(scratch)
        if not args.wrapper_dir:
            fetch(args.rust_ref, wrapper_dir)
        for name in WRAPPER_FILES:
            if not name.endswith(".cpp"):
                continue
            run([args.cxx, *cxxflags, "-fsyntax-only", f"-I{wrapper_dir}", str(wrapper_dir / name)])
            print(f"ok: {name}")
    origin = args.wrapper_dir or f"rust-lang/rust@{args.rust_ref}"
    print(f"rustc LLVM wrapper ({origin}) compiles against {llvm_config}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as error:  # noqa: BLE001 - CI needs a readable failure
        print(f"rustc wrapper check failed: {error}", file=sys.stderr)
        sys.exit(1)
