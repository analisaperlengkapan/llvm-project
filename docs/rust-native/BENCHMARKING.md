# Benchmarking: how performance is compared

Performance numbers decide milestones (ADR-0007), so they must be
reproducible and fair. A number that does not follow this protocol is not
quoted anywhere (rule R4).

## Two meanings of "faster"

| Question | Measured as | Target (ADR-0007) |
| --- | --- | --- |
| How fast and lean is the **compiler**? | wall and CPU time, peak RSS of the backend at each opt level | ≥2x faster, ≤0.5x memory (O0 gate) |
| How fast is the **program it produced**? | run time of generated code | ≥1.00x LLVM (parity), at O1–O3 |

A 2x faster *generated program* than LLVM -O3 is not a realistic gate:
mature compilers differ by a few percent on most code. The memory a program
uses is set by the program, not by the compiler. Do not mix the two meanings
in reports.

## Comparators

1. **C++ LLVM, same upstream commit**, `build/oracle-perf`: Release, no
   assertions, statically linked, same host compiler. Never a distro LLVM:
   `libLLVM.so` adds dynamic-loading cost that inflates the speedup (Track B
   measured 3.3–3.7x against the LLVM 23 distro tools; against the same-revision
   static build it is about 2x, see `status/perf-baseline.json`).
2. **llvm-rs**, `cargo --release` for daily runs, `--profile dist` for
   milestone gates.
3. **Cranelift** (`rustc_codegen_cranelift`) for O0 backend time from M4 on.
   It is the existing pure-Rust rustc backend, so it is the bar to beat or
   justify against.

Optimisation parity: compare PGO with PGO, LTO with LTO, and BOLT with BOLT.
If llvm-rs uses PGO in a gate, build the C++ oracle with PGO too.

## Protocol

- A quiet machine: no build running. Record the load average (the tool does).
- `taskset -c 0` (single pinned core) for tool runs; the multi-thread variant
  pins a fixed core set and records it.
- At least 3 warmups and 11 measured runs. Report median, min and max.
- Peak RSS from `/usr/bin/time`, not from the Python parent. `ru_maxrss`
  survives `exec`, so a child forked from Python never reports less than the
  interpreter's own RSS. That floor (about 14.6 MiB) hid part of the
  difference in Track B's numbers.
- Sanity check: a sample whose wall time is above 1.5x its CPU time waited on
  something (in M0, one run took 10 s of wall time for 86 ms of CPU). Such
  runs are flagged `NOISY` and must be repeated.
- Report process-level (CLI) and in-process (library) timings separately.
  Startup and file I/O are reported, not hidden.
- Same input corpus for both sides. Record its size and how it was generated.

## Tools

```sh
cd llvm-rs
cargo xtask bench                 # rn_bench.py on the generated mixed corpus
cargo xtask bench --update        # write status/perf-baseline.json
python3 tests/bench.py --help     # Track B micro-corpora (eh, metadata, ...)
```

`utils/rust-native/rn_bench.py` implements the protocol above.
`llvm-rs/tests/bench.py` still generates the Track B corpora (`--emit`). Its
own RSS column has the Python floor described above.

## Corpora by milestone

| Milestone | Corpus |
| --- | --- |
| M1 | generated mixed IR (`bench.py --emit`), `llvm/test/Assembler` and `Bitcode` inputs, rustc-emitted `.ll`/`.bc` of `core`/`std` |
| M3 | `llvm/test/MC/X86` inputs, assembly emitted by `llc -O0` for the rustc corpus |
| M4–M5 | rustc-perf `debug` profile; backend time via `-Zself-profile` (codegen and LLVM events) |
| M6–M7 | llvm-test-suite (SingleSource, MultiSource, benchmarks), rustc-perf `opt` profile and runtime benchmarks |

## Amdahl's law

A 2x faster backend does not make `cargo build` 2x faster: the rustc
frontend is unchanged. Always report backend time (from `-Zself-profile`)
next to end-to-end build time.

## Perf guard (rule R2)

`cargo xtask perf-guard <base-rev>` builds the tools at `<base-rev>` in a
scratch worktree and compares them with the working tree's tools, on the same
machine and in the same run, by two metrics:

- **instructions executed**, counted by valgrind's cachegrind (median of 3);
  rustc-perf uses the same metric for its CI;
- **peak RSS** from `/usr/bin/time` (minimum of 11), with ASLR off
  (`setarch -R`). Under ASLR the same binary's peak RSS is bimodal, 3-4%
  apart, so a median of 3 failed the guard at random.

Peak RSS also counts the tool's own file pages, and how many of them a page
fault maps depends on how the page cache holds the file, which follows how
the file was written. Two builds of `llvm-dis-rust` whose code differed by
720 bytes measured 7,992 and 7,704 KiB as the linker wrote them, and 7,808
each once copied. So the guard measures copies of both sides' tools, written the
same way; with ASLR off each copy then gives the same peak RSS on every run.

Both metrics run under `taskset -c 0`, so the tools use one thread and the
result does not depend on the core count. More than 3% on either metric
fails. The `rn-oracle-gates` workflow runs it on every push and PR against the
base revision, on a free hosted runner. A manual or scripted dispatch takes the
base from its `base` input. Without it, the base is the first parent on
`rust-native` and the merge base with `rust-native` elsewhere. The guard
never skips, because `oracle-gates` is a required check for merges into
`rust-native`.

Both revisions are built with the working tree's `dist` profile (fat LTO, one
codegen unit): the guard copies the working tree's `[profile.*]` tables into
the base worktree before building it. Otherwise a change of build profile
would be measured as a change of code. Switching the head from thin to fat
LTO, for example, shrinks `.text` by about 7%, enough to hide a 10% growth
of the code itself against a thin-LTO base. A change to a profile is
therefore measured on both sides; its own effect is the difference between
`cargo xtask bench` runs, not a perf-guard result.

The guard also prints each tool's `.text` size. It is exact, so it explains
a peak RSS change (mapped code or heap) without the noise of RSS. It is
reported, not gated.

Why not wall time: shared CI machines vary by more than 3% from run to run,
so a wall-time gate would fail at random. Instruction counts of identical
binaries repeat to a small fraction of a percent. They are a proxy, though:
they miss cache and branch-prediction effects, so a change that is faster
with more instructions can trip the guard. Say so in the PR and back it with
wall-time numbers from `cargo xtask bench` on a quiet machine.

## Scaling probe (rule R2)

The perf guard measures one fixed corpus, so a tool that is quadratic in
some construct passes it as long as the corpus has few of them; a fuzzer
then finds it as a timeout. `cargo xtask scale --check`
(`utils/rust-native/rn_scale.py`) writes each of about 60 shapes (blocks,
phi operands, attribute groups, named types, named metadata, debug records,
...) with N and with 8N copies of the construct, and measures the CPU time of
`llvm-as-rust` (with and without the verifier) and `llvm-dis-rust`, best of
3, with each tool pinned to one CPU. A linear tool takes 5 to 10 times as
long on the larger module and a quadratic one about 64 times. More than 8
times fails (`--max-growth`: the ideal ratio; n log n reaches 10.4 at N=1,000
and n^1.5 22.6, so both fail), when the larger module takes at least 25 ms (below that,
process start-up dominates), and only if a second measurement with 9 runs
agrees: on a loaded machine one measurement of a linear shape reached 17
times. Ratios of CPU time on the same machine in the same run do not depend
on its speed, so `rn-oracle-gates` runs the probe on every push and PR.
`--cxx` adds C++ `llvm-as` and `llvm-dis` columns from `build/oracle-perf`
for comparison.

Add a shape for any construct a change makes a tool loop over. A shape that
C++ cannot parse (an input only the Rust parser accepts, to reach a reader
path) is marked Rust-only.

Wall time and RSS against C++ LLVM (`cargo xtask bench`, recorded in
`status/perf-baseline.json` with `--update`) are measured on a quiet,
dedicated machine, never on a hosted runner. `bench --check` compares with
that recorded baseline and is only meaningful on the machine that recorded
it.
