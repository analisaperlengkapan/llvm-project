#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Unit tests for rn_layout.py, on a small program built with rustc."""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import rn_layout as l
import rn_measure as m

# `called` runs in a second thread too, `cold` never.
SOURCE = """
#[unsafe(no_mangle)] #[inline(never)] pub extern "C" fn cold_one(n: u64) -> u64 { std::hint::black_box(n) * 3 }
#[unsafe(no_mangle)] #[inline(never)] pub extern "C" fn called_one(n: u64) -> u64 { std::hint::black_box(n) + 1 }
#[unsafe(no_mangle)] #[inline(never)] pub extern "C" fn cold_two(n: u64) -> u64 { std::hint::black_box(n) * 5 }
#[unsafe(no_mangle)] #[inline(never)] pub extern "C" fn called_two(n: u64) -> u64 { std::hint::black_box(n) + 2 }
fn main() {
    let arguments = std::env::args().count() as u64;
    if arguments > 5 { println!("{} {}", cold_one(arguments), cold_two(arguments)); }
    let other = std::thread::spawn(move || (0..1000).map(|_| called_one(arguments)).sum::<u64>());
    let mine: u64 = (0..1000).map(|_| called_one(arguments)).sum();
    if other.join().unwrap() + mine + called_two(1) != 2000 * (arguments + 1) + 3 { std::process::exit(9); }
    if arguments == 3 { std::process::exit(7); }
}
"""


@unittest.skipUnless(shutil.which("rustc"), "needs rustc")
class Layout(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.scratch.cleanup)
        cls.dir = Path(cls.scratch.name)
        (cls.dir / "p.rs").write_text(SOURCE)
        cls.program = cls.build("p")

    @classmethod
    def build(cls, name: str, *extra: str) -> Path:
        out = cls.dir / name
        # The pinned toolchain: its lld takes the order file.
        subprocess.run(["rustc", "--edition", "2024", "-O", *extra, "-o", str(out), str(cls.dir / "p.rs")],
                       check=True, cwd=m.REPO_ROOT / "llvm-rs")
        return out

    def names(self, addresses: set[int]) -> set[str]:
        functions = l.Program(self.program).functions
        return {name for address in addresses for name in functions[address][1]}

    def test_the_functions_a_run_enters_are_found(self):
        entered = self.names(l.functions_entered([str(self.program)]))
        self.assertLessEqual({"called_one", "called_two", "main"}, entered)
        self.assertFalse({"cold_one", "cold_two"} & entered)

    def test_breakpoints_two_threads_hit_do_not_break_the_run(self):
        # The program compares its own result, and a wrong one exits with 9.
        for _ in range(10):
            l.functions_entered([str(self.program), "x"])

    def test_a_failing_run_is_an_error(self):
        with self.assertRaisesRegex(m.MeasurementError, "exit 7"):
            l.functions_entered([str(self.program), "x", "y"])

    def test_check_accepts_only_a_binary_that_follows_its_order(self):
        order = self.dir / "p.order"
        names = self.names(l.functions_entered([str(self.program)]))
        order.write_text("\n".join(sorted(names)) + "\n")
        (self.dir / "bin").mkdir(exist_ok=True)
        laid = self.dir / "bin/p"
        shutil.copy(self.program, laid)
        with self.assertRaisesRegex(m.MeasurementError, "does not follow its order"):
            l.check((laid,), self.dir, {}, {})
        self.assertFalse(l.is_laid_out(laid.parent, ("p",)))
        shutil.move(self.build("q", "-C", "link-arg=-Xlinker", "-C", f"link-arg=--symbol-ordering-file={order}",
                               "-C", "link-arg=-Xlinker", "-C", "link-arg=--no-warn-symbol-ordering"), laid)
        l.check((laid,), self.dir, {}, {})
        self.assertTrue(l.is_laid_out(laid.parent, ("p",)))
        # Another binary under the same name is not the one that was checked.
        shutil.copy(self.program, laid)
        self.assertFalse(l.is_laid_out(laid.parent, ("p",)))

    def test_a_file_that_is_no_x86_64_program_is_an_error(self):
        with self.assertRaisesRegex(m.MeasurementError, "not an x86-64 ELF"):
            l.Program(self.dir / "p.rs")


class Relink(unittest.TestCase):
    COMMAND = ("/usr/bin/c++ -O3 -Xlinker --dependency-file=tools/t/link.d a.o -o bin/t "
               "-Wl,-rpath,\"\\$ORIGIN/../lib:\" lib/x.a")

    def test_only_the_output_the_linker_and_the_order_change(self):
        command = l.relink(self.COMMAND, "t", Path("/out/t"), Path("/out/t.order"), Path("/lld"))
        self.assertEqual(command, "/usr/bin/c++ -O3 a.o -o /out/t -Wl,-rpath,\"\\$ORIGIN/../lib:\" lib/x.a "
                                  "-B/lld -fuse-ld=lld -Xlinker --symbol-ordering-file=/out/t.order "
                                  "-Xlinker --no-warn-symbol-ordering")

    def test_a_command_without_the_output_is_an_error(self):
        # Never run a link that would replace the oracle's own binary.
        with self.assertRaisesRegex(m.MeasurementError, "cannot redirect"):
            l.relink("c++ a.o -o bin/other lib/x.a", "t", Path("/out/t"), Path("/o"), Path("/lld"))


if __name__ == "__main__":
    unittest.main()
