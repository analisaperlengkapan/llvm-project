# Glossary

**Optimisation levels.** rustc `-C opt-level`: `0` (the `dev`/debug
profile: fastest compile, no optimisation), `1`, `2`, `3` (the `release`
profile), `s` and `z` (optimise for size). They correspond to LLVM `-O0` to
`-O3`, `-Os` and `-Oz`. ADR-0007 sets different goals per level.

**Oracle.** The C++ LLVM built from the same upstream commit as the branch.
Its output is the definition of correct behaviour. Its sources are read-only
here (rule R1).

**Oracle paths.** The directories that make up the oracle, listed in
`utils/rust-native/oracle-paths.txt`.

**Same-revision oracle.** An oracle built from exactly the upstream commit the
branch last merged, never a system or distro LLVM (ADR-0003).

**Differential test.** Running the same input through C++ and Rust and
comparing the outputs.

**lit / FileCheck.** LLVM's test runner and its output-matching tool. Tests
live in `llvm/test` and state their commands in `RUN:` lines.

**Lit overlay.** A bin directory where some tools are swapped for llvm-rs
binaries, so unmodified `llvm/test` tests run against Rust
(`utils/rust-native/rn_lit.py`).

**Ledger.** `status/lit-ledger.json`: the result of every lit test against the
Rust tools.

**Ratchet.** A number that may only move in one direction: passing tests only
go up, performance only improves, unsafe only shrinks. CI fails on a move in
the wrong direction.

**Alive2 / alive-tv.** A tool that proves an LLVM IR transformation correct
(translation validation) or gives a counterexample.

**TableGen (`.td`).** LLVM's declarative language for target descriptions
(registers, instructions, encodings, scheduling). `llvm-tblgen --dump-json`
prints the evaluated records.

**MC layer.** Machine code: instructions as `MCInst`, assembly parsing and
printing, encoding, and object file emission.

**ISel.** Instruction selection: lowering IR to target instructions.
SelectionDAG and GlobalISel are LLVM's two frameworks.

**`rustc_codegen_ssa`.** rustc's backend-neutral code generation layer.
`rustc_codegen_llvm`, `rustc_codegen_cranelift` and `rustc_codegen_gcc`
implement its traits; `llvm-rs/rustc-backend` will too (ADR-0004).

**Cranelift.** A pure-Rust code generator focused on compile speed, usable
as a rustc backend for debug builds. It is the O0 comparison point.

**rustc-perf.** rustc's benchmark suite (compile-time profiles `check`,
`debug`, `opt`, and runtime benchmarks).

**`-Zself-profile`.** rustc's profiler. Used to measure backend time apart from
frontend time.

**Stage 0/1/2/3.** Bootstrap steps: a compiler built by the previous stage.
Stage 2 and stage 3 must be identical for a reproducible bootstrap (M11).

**Upstream base.** `git merge-base HEAD main`: the upstream commit the branch
last merged.

**Track A / Track B.** Names from the earlier irhasar branches. Track A put Rust
leaf functions behind a C ABI inside C++ LLVM (not imported here). Track B was
the pure-Rust core, now `llvm-rs/`.
