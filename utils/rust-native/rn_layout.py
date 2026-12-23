#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Place the functions a tool runs next to each other (ADR-0011, section 2).

A linker keeps functions in the order of its inputs, so the ones a run needs
are scattered over the whole `.text`. The kernel maps code in blocks of
64 KiB around each page a run touches, and a run then holds most of `.text`
in memory to execute a third of it. This script gives the linker an order:

  order   run llvm-as and llvm-dis on the `layout_training` inputs of
          bench-inputs/manifest.json and write the functions each one enters
          to ORDERS/<tool>.order (for lld's --symbol-ordering-file);
  check   fail unless the tools linked with those files hold the ordered
          functions in one block, and write DIR/layout.json, which names the
          tools by their SHA-256: `is_laid_out` reads it for the reports;
  oracle  do the same to the C++ tools: relink llvm-as and llvm-dis of
          build/oracle-perf into OUT, with the same linker and inputs, so
          that a comparison gives neither side a layout the other lacks.

`cargo xtask dist` runs `order` and `check` around the second link of the
Rust tools; `cargo xtask bench` also runs `oracle`.

The training inputs are never measured. The functions are found with
breakpoints: one on each function's first byte, removed when it is hit, so a
run costs one stop per function and needs no instrumented build.
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import re
import shlex
import signal
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

import rn_measure as m

PTRACE_CONT, PTRACE_GETREGS, PTRACE_SETREGS = 7, 12, 13
# <sys/user.h>: user_regs_struct is 27 registers on x86-64, and rip the 17th.
REGISTERS, RIP = ctypes.c_uint64 * 27, 16
BREAKPOINT = b"\xcc"
SHT_SYMTAB, STT_FUNC, ET_DYN = 2, 2, 3
RUST_TOOLS, CXX_TOOLS = ("llvm-as-rust", "llvm-dis-rust"), ("llvm-as", "llvm-dis")
REPORT = "layout.json"


class Program:
    """The functions of an ELF executable: address -> (size, names)."""

    def __init__(self, path: Path):
        self.path = path
        data = path.read_bytes()
        if data[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", data, 0x12)[0] != 62:
            raise m.MeasurementError(f"not an x86-64 ELF file: {path}")
        self.first_vaddr = min(vaddr for kind, vaddr in self._segments(data) if kind == 1)
        shoff, = struct.unpack_from("<Q", data, 0x28)
        shentsize, shnum = struct.unpack_from("<HH", data, 0x3A)
        sections = [struct.unpack_from("<IIQQQQIIQQ", data, shoff + k * shentsize) for k in range(shnum)]
        self.functions: dict[int, tuple[int, list[str]]] = {}
        for _, kind, _, _, offset, size, link, _, _, entsize in sections:
            if kind != SHT_SYMTAB:
                continue
            strings = sections[link][4]
            for at in range(offset, offset + size, entsize):
                name, info, _, index, value, length = struct.unpack_from("<IBBHQQ", data, at)
                # Executable sections only: SHF_EXECINSTR is 4.
                if info & 15 != STT_FUNC or not length or not 0 < index < shnum or not sections[index][2] & 4:
                    continue
                start = strings + name
                known = self.functions.setdefault(value, (length, []))
                known[1].append(data[start:data.index(b"\0", start)].decode())
        if not self.functions:
            raise m.MeasurementError(f"{path} has no function symbols: it was stripped, or is not a tool")

    @staticmethod
    def _segments(data: bytes):
        phoff, = struct.unpack_from("<Q", data, 0x20)
        phentsize, phnum = struct.unpack_from("<HH", data, 0x36)
        for k in range(phnum):
            at = phoff + k * phentsize
            yield struct.unpack_from("<I", data, at)[0], struct.unpack_from("<Q", data, at + 16)[0]

    def bias(self, pid: int) -> int:
        """What the loader added to the file's addresses in process `pid`."""
        with open(f"/proc/{pid}/maps") as maps:
            for line in maps:
                fields = line.split(maxsplit=5)
                if len(fields) == 6 and fields[2] == "00000000" and same_file(fields[5].strip(), self.path):
                    return int(fields[0].split("-")[0], 16) - (self.first_vaddr & ~0xFFF)
        raise m.MeasurementError(f"{self.path} is not mapped in the process that runs it")


def same_file(a: str, b: Path) -> bool:
    return os.path.exists(a) and os.path.samefile(a, b)


def functions_entered(command: list[str]) -> set[int]:
    """The functions of `command[0]` that one run enters: their addresses in
    the file. A set: which thread calls a function first differs by run."""
    program = Program(Path(command[0]))
    entered, status, stderr = m.run_traced(command, lambda pid: trace_entries(pid, program))
    if status != 0:
        raise m.MeasurementError(f"command failed (exit {status}): {' '.join(command)}\n{stderr[-2000:]}")
    if not entered:
        raise m.MeasurementError(f"no function entry seen in {' '.join(command)}")
    return entered


def trace_entries(pid: int, program: Program) -> tuple[set[int], int]:
    """Run the stopped tracee `pid` to its end; (functions entered, exit status)."""
    m.start_tracee(pid)
    m.ptrace(PTRACE_CONT, pid)
    entered: set[int] = set()
    waiting: dict[int, bytes] = {}  # address in the process -> the byte the breakpoint replaced
    bias = None
    while True:
        thread, status = os.waitpid(-1, m.WALL)
        if not os.WIFSTOPPED(status):
            if thread == pid:
                return entered, os.waitstatus_to_exitcode(status)
            continue
        stop, event, deliver = os.WSTOPSIG(status), status >> 16, 0
        if event == m.PTRACE_EVENT_EXEC:
            # taskset and setarch run before the tool, in the same process.
            if same_file(f"/proc/{pid}/exe", program.path):
                bias = program.bias(pid)
                with open(f"/proc/{pid}/mem", "r+b", buffering=0) as memory:
                    for address in program.functions:
                        memory.seek(address + bias)
                        waiting[address + bias] = memory.read(1)
                        memory.seek(address + bias)
                        memory.write(BREAKPOINT)
        elif event == 0 and stop == signal.SIGTRAP and bias is not None:
            registers = REGISTERS()
            m.ptrace(PTRACE_GETREGS, thread, ctypes.addressof(registers))
            address = registers[RIP] - 1
            if address - bias in program.functions:
                # Another thread may have hit the same breakpoint just before.
                if address in waiting:
                    entered.add(address - bias)
                    with open(f"/proc/{pid}/mem", "r+b", buffering=0) as memory:
                        memory.seek(address)
                        memory.write(waiting.pop(address))
                registers[RIP] = address
                m.ptrace(PTRACE_SETREGS, thread, ctypes.addressof(registers))
            else:
                deliver = stop
        elif event == 0 and stop != signal.SIGSTOP:
            deliver = stop
        m.ptrace(PTRACE_CONT, thread, deliver)


def training_inputs(directory: Path) -> dict[str, dict]:
    return m.materialize(None, directory, kind="layout_training")


def write_orders(tools: tuple[Path, Path], inputs: dict[str, dict], out: Path) -> dict[str, Path]:
    """Write `out`/<tool>.order for llvm-as and llvm-dis; tool name -> its file."""
    assembler, disassembler = tools
    out.mkdir(parents=True, exist_ok=True)
    entered: dict[Path, set[int]] = {tool: set() for tool in tools}
    with tempfile.TemporaryDirectory(prefix="rn-layout-") as scratch:
        for name, info in inputs.items():
            bitcode = str(Path(scratch) / f"{name}.bc")
            m.run_checked([str(assembler), str(info["path"]), "-o", bitcode])
            for tool, source in ((assembler, str(info["path"])), (disassembler, bitcode)):
                entered[tool] |= functions_entered([str(tool), source, "-o", str(Path(scratch) / "out")])
    orders = {}
    for tool in tools:
        functions = Program(tool).functions
        # By address, so that the same code always gives the same order. Every
        # name of an address: the linker may have folded equal functions.
        names = [name for address in sorted(entered[tool]) for name in functions[address][1]]
        orders[tool.name] = out / f"{tool.name}.order"
        orders[tool.name].write_text("\n".join(names) + "\n")
    return orders


def spread(program: Program, names: set[str]) -> dict:
    """How the functions called `names` lie in `program`."""
    found = {address: size for address, (size, own) in program.functions.items() if names.intersection(own)}
    if not found:
        raise m.MeasurementError(f"{program.path} has none of the ordered functions")
    known = {name for _, own in program.functions.values() for name in own}
    return {"functions": len(found), "bytes": sum(found.values()),
            "span": max(address + size for address, size in found.items()) - min(found),
            "missing": len(names - known), "names": len(names)}


def check(tools: tuple[Path, Path], orders: Path, inputs: dict[str, dict], extra: dict) -> None:
    """Fail unless the linker followed the order; then write layout.json."""
    report = {"generated_by": "utils/rust-native/rn_layout.py", **extra,
              "training": {name: info["sha256"] for name, info in inputs.items()}, "tools": {}}
    for tool in tools:
        names = set((orders / f"{tool.name}.order").read_text().split())
        lies = spread(Program(tool), names)
        print(f"rn_layout: {tool.name}: {lies['functions']} functions of {lies['bytes'] >> 10:,} KiB "
              f"lie within {lies['span'] >> 10:,} KiB")
        if lies["missing"] > 0.02 * lies["names"]:
            raise m.MeasurementError(f"{tool} lacks {lies['missing']} of the {lies['names']} functions in its "
                                     "order: it was not linked from the code the order was made from")
        # Padding between functions is a few bytes each.
        if lies["span"] > 1.1 * lies["bytes"]:
            raise m.MeasurementError(f"{tool} does not follow its order: the linker is not lld, or "
                                     "--symbol-ordering-file did not reach it")
        report["tools"][tool.name] = {"sha256": m.sha256(tool), **lies}
    (tools[0].parent / REPORT).write_text(json.dumps(report, indent=1) + "\n")


def is_laid_out(directory: Path, tools: tuple[str, ...]) -> bool:
    """Whether `check` accepted exactly these binaries."""
    try:
        known = json.loads((directory / REPORT).read_text())["tools"]
    except (OSError, ValueError, KeyError):
        return False
    return all(known.get(tool, {}).get("sha256") == m.sha256(directory / tool) for tool in tools)


def link_command(build: Path, tool: str, ninja: str) -> str:
    """The shell command that links `tool` in the CMake build directory `build`."""
    makefile = build / f"tools/{tool}/CMakeFiles/{tool}.dir/link.txt"
    if (build / "build.ninja").exists():
        listed = subprocess.run([ninja, "-C", str(build), "-t", "commands", f"bin/{tool}"],
                                stdout=subprocess.PIPE, text=True)
        lines = [line for line in listed.stdout.splitlines() if f"-o bin/{tool} " in line]
        if listed.returncode != 0 or not lines:
            raise m.MeasurementError(f"no link command for {tool} in {build} from `{ninja} -t commands`")
        return lines[-1].removeprefix(": && ").removesuffix(" && :")
    if makefile.exists():
        return re.sub(r"-o \S+", f"-o bin/{tool}", makefile.read_text().strip(), count=1)
    raise m.MeasurementError(f"{build} is not a CMake build; run `cargo xtask oracle perf`")


def relink(command: str, tool: str, target: Path, order: Path, lld: Path) -> str:
    """`command` with another output, lld, and an order file."""
    output = f"-o bin/{tool} "
    if command.count(output) != 1:
        raise m.MeasurementError(f"cannot redirect the output of the link of {tool}: {command[:300]}")
    # The dependency file belongs to the build directory's own link.
    command = re.sub(r"-Xlinker --dependency-file=\S+ ", "", command)
    command = command.replace(output, f"-o {shlex.quote(str(target))} ")
    options = [f"-B{lld}", "-fuse-ld=lld", "-Xlinker", f"--symbol-ordering-file={order}",
               "-Xlinker", "--no-warn-symbol-ordering"]
    return f"{command} {shlex.join(options)}"


def oracle(build: Path, out: Path, lld: Path, ninja: str, inputs: dict[str, dict]) -> None:
    linker = subprocess.run([str(lld / "ld.lld"), "--version"], stdout=subprocess.PIPE, text=True)
    if linker.returncode != 0:
        raise m.MeasurementError(f"no lld in {lld}")
    built = tuple(build / "bin" / tool for tool in CXX_TOOLS)
    orders = write_orders(built, inputs, out)
    for tool in CXX_TOOLS:
        command = relink(link_command(build, tool, ninja), tool, out / tool, orders[tool], lld)
        linked = subprocess.run(command, shell=True, cwd=build, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True)
        if linked.returncode != 0:
            raise m.MeasurementError(f"cannot link {tool} with an order:\n{linked.stdout[-2000:]}")
    check(tuple(out / tool for tool in CXX_TOOLS), out, inputs, {"linker": linker.stdout.strip()})


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("order", "check"):
        sub = commands.add_parser(name)
        sub.add_argument("--bin-dir", type=Path, required=True, help="holds llvm-as-rust and llvm-dis-rust")
        sub.add_argument("--orders", type=Path, required=True, help="directory of the order files")
    sub = commands.add_parser("oracle")
    sub.add_argument("--build", type=Path, default=m.REPO_ROOT / "build/oracle-perf")
    sub.add_argument("--out", type=Path, default=m.REPO_ROOT / "build/oracle-perf-layout")
    sub.add_argument("--lld", type=Path, required=True, help="directory of an ld.lld (rustc's gcc-ld)")
    sub.add_argument("--ninja", default="ninja")
    for sub in commands.choices.values():
        sub.add_argument("--inputs-dir", type=Path, default=m.REPO_ROOT / "build/bench-corpus/layout")
    args = parser.parse_args()
    try:
        inputs = training_inputs(args.inputs_dir)
        if args.command == "oracle":
            oracle(args.build, args.out, args.lld, args.ninja, inputs)
            return 0
        tools = tuple(args.bin_dir / tool for tool in RUST_TOOLS)
        if args.command == "order":
            write_orders(tools, inputs, args.orders)
        else:
            check(tools, args.orders, inputs, {})
    except (m.MeasurementError, OSError) as error:
        return m.fail("rn_layout", error)
    return 0


if __name__ == "__main__":
    sys.exit(main())
