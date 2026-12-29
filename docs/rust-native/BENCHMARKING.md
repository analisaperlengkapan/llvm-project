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
   static build it is about 2x, see `status/perf-baseline.json`). Its
   `llvm-as` and `llvm-dis` get the same layout step as the Rust tools.
2. **llvm-rs**, always as `cargo xtask dist` builds it, which ships: the
   `dist` profile (fat LTO, one codegen unit) and the layout step.
   `cargo --release` is for daily work and is never measured.
3. **Cranelift** (`rustc_codegen_cranelift`) for O0 backend time from M4 on.
   It is the existing pure-Rust rustc backend, so it is the bar to beat or
   justify against.

Optimisation parity: compare PGO with PGO, LTO with LTO, BOLT with BOLT, and
layout with layout. If llvm-rs uses PGO in a gate, build the C++ oracle with
PGO too. The same holds for link options: before proposing one, measure C++
with it as well. An option that helps every program says nothing about
llvm-rs.

## Protocol

ADR-0011 (`adr/0011-performance-evidence.md`) defines every metric, input,
build rule, validity check and verdict. In short:

- **Deterministic metrics** decide per-PR gates: instructions (cachegrind),
  peak heap (DHAT) and peak RSS (counted from the page tables of a fresh copy of the binary
  on a tmpfs, `taskset -c 0`, ASLR off with `setarch -R`). `/usr/bin/time %M`
  is not exact: the kernel rounds it to a step that grows with the CPU count.
  Peak RSS with ASLR on is not a measurement: the tools stop with an error
  instead.
- **Equal work first.** A Rust number counts only when its output equals
  C++'s on that input. A row that differs is INVALID.
- **Wall time** is measured only by the full benchmark: seeded interleaved
  rounds, a 95% bootstrap interval for the speedup, and a conservative
  verdict (PASS only when the interval's lower bound reaches the gate). It
  gives no verdict on a loaded machine.
- **Inputs** are named in `utils/rust-native/bench-inputs/manifest.json`,
  generated from this repository, and identified by SHA-256 in every
  report.
- **Builds:** every Rust side is built as `cargo xtask dist` builds it; an
  older revision with the working tree's profiles and layout step. The
  layout step (`rn_layout.py`) puts the functions a tool runs next to each
  other, so that a run does not map the rest. It learns them from inputs
  that are never measured.

## Tools

```sh
cd llvm-rs
cargo xtask dist                           # the tools as they ship: what every command below measures
cargo xtask bench                          # full benchmark, every input, vs build/oracle-perf
cargo xtask bench --revision <rev> ...     # add older revisions as columns (same profile)
cargo xtask bench --update                 # write status/perf-baseline.{json,md}
cargo xtask perf-guard <base> --report DIR # the per-PR gate, with JSON and Markdown reports
```

`utils/rust-native/rn_bench.py` and `rn_perf_guard.py` implement them, and
`rn_measure.py` the shared measurements. `llvm-rs/tests/bench.py` generates
the synthetic inputs; its own timing mode predates ADR-0011, and its numbers
are not quoted.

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

`cargo xtask perf-guard <base-rev>` builds the tools at `<base-rev>` (with
the working tree's `dist` profile and layout step) and compares them with the working
tree's, in the same job, interleaved. It covers each `guard` input of the
manifest (`mixed-1000`, `rustc-debug`, `metadata-4000`) and both tools.

- **Gated:** instructions (median of 3) and peak heap (DHAT `t-gmax`,
  median of 2) fail above +1% on every guard input; peak RSS (minimum of
  3) fails above +3% on `rustc-debug`, the input marked `rss_gate`. On the
  small inputs a code layout change alone moves peak RSS, so there it is
  reported only (ADR-0011). A failure exits with status 1.
- **Invalid measurement:** a gated value whose repeats spread by more than
  0.5% is not a measurement. The guard exits 2 rather than judge noise, and
  prints every value.
- **Reported, not gated:** `.text` bytes, every sample, and whether base
  and head wrote the same output.
- **Report:** `--report DIR` writes `perf-guard.json` (every sample) and
  `perf-guard.md`. `rn-oracle-gates` adds the Markdown to the job summary.

Why not wall time: shared CI machines vary by more than 3% from run to run.
Instruction counts are a proxy: they miss cache and branch-prediction
effects. A change that is faster with more instructions says so in its PR,
with `cargo xtask bench` numbers.

## Scaling probe (rule R2)

The perf guard measures three fixed inputs, so a tool that is quadratic in
some construct passes it as long as the corpus has few of them; a fuzzer
then finds it as a timeout. `cargo xtask scale --check`
(`utils/rust-native/rn_scale.py`) writes each of about 170 shapes (blocks,
phi operands, attribute groups, named types, named metadata, debug records,
...) with N and with 8N copies of the construct, and measures the CPU time of
`llvm-as-rust` (with and without the verifier) and `llvm-dis-rust`, best of
3, with each tool pinned to one CPU. A linear tool takes 5 to 10 times as
long on the larger module and a quadratic one about 64 times. More than 8
times fails (`--max-growth`: the ideal ratio; n log n reaches 10.4 at N=1,000
and n^1.5 22.6, so both fail), but only if a second measurement with 9 runs
agrees: on a loaded machine one measurement of a linear shape reached 17
times. A tool still over the limit then fails at once when it is over 1.5
times the limit (`--time-ceiling`). Below that, instructions decide:
valgrind's cachegrind counts what the tool executes at N and 8N, on one CPU,
and the same limit applies to that count. The count does not change from run
to run, so a linear tool whose time grows past 8x because more of the larger
module misses the cache passes. Without valgrind the time verdict stands.

Instructions do not show everything: the kernel's work is not in the count,
and copying memory or following pointers takes few of them for its time. Such
a tool is therefore also run at 64N, where whatever is quadratic is eight
times as large a part. It fails in two cases:

- Its time grows from 8N to 64N by more than 2.5 times the limit
  (`--larger-ceiling`). A linear tool reached 1.9 times, because its data leave
  the cache; one with a quadratic part of a quarter of the time at 8N is at
  2.75. A part under about a fifth passes if the instruction count does not
  show it either.
- Its time in the kernel, for work such as zeroing fresh pages, grows faster
  than the input by over a tenth of the tool's time.

Three tools made to be quadratic out of sight were at 8.0 to 8.3 times the
instructions at 8N, as a linear one is, and are caught by this: one that copies
memory, one that walks a list, and one for which the kernel maps pages.

Until 2026-12 a tool over 1.25 times the limit failed whatever its
instructions, and below that only the instructions counted. A linear shape of
48,000 attribute lists failed that way in CI (10.4x the time for 8.29x input;
its instructions grow 7.96x), and the tool with the busy kernel passed.

A tool that takes less than 25 ms on the larger module (`--min-ms`) is not
judged by its time, most of which is process start-up. Its instructions
decide, against the same limit, and it fails when they cannot be counted.
Over the limit, they are counted once more at 64N, and the tool fails when a
byte added from 8N to 64N costs more than one added from N to 8N. The headers
and the path in a small bitcode file cost less than the rest, which made a
linear reader of 5 KB seem to grow by 0.8% in CI. What every size has does not
count in the added bytes, and growth that is not linear is larger there.
About half of the measurements are like that; until 2026-12 they were not
checked at all.

All of this runs on one CPU, where `llvm-as-rust` has one parser. It reads a
source of 8 MiB or more that ends with metadata with two, on two threads, and
merges what they read. Every shape whose last line is metadata is therefore
also assembled on two CPUs, after a comment of 8 MiB, at N/8, N and 8N, and
fails when a byte added from N to 8N costs more instructions than one from N/8
to N. It also fails when the parts were dropped instead of merged, which shows
in the instructions: over 1.25 times those of one parser. `NOT_MERGED` lists
the shapes with metadata that a merge cannot take, and those must be dropped.
A new shape that ends with metadata gets this without a change to the probe,
unless a merge cannot take it either.

Ratios of CPU time on the same machine in the same run do not depend
on its speed, so `rn-oracle-gates` runs the probe on every push and PR: a part
of the shapes in each of a few jobs, with `--shard K/N`.
`--cxx` adds C++ `llvm-as` and `llvm-dis` columns from `build/oracle-perf`
for comparison.

Add a shape for any construct a change makes a tool loop over. A shape that
C++ cannot parse (an input only the Rust parser accepts, to reach a reader
path) is marked Rust-only.

Wall time and RSS against C++ LLVM (`cargo xtask bench`, recorded in
`status/perf-baseline.{json,md}` with `--update`) are measured on a quiet,
dedicated machine, never on a hosted runner. `--update` refuses a run that
ADR-0011 does not allow to be quoted.
