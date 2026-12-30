# Roadmap: pure-Rust LLVM as a rustc backend

This roadmap is complete on purpose: a solo developer with agents executes it
one milestone at a time, and a larger team continues the same document by
running workstreams in parallel. Do not write a new roadmap; extend this one
through an ADR.

## How to read a milestone

Every milestone has:

- **Entry gate:** what must be true before work starts.
- **Deliverables:** what exists when it is done.
- **Exit gate:** measurable conditions, checked by `cargo xtask` and the
  generated files in `status/`. A milestone is not done because features exist.
- **Kill / re-scope:** results that stop the milestone or force a scope change
  (recorded as an ADR).
- **Workstream:** the team that owns it once there is more than one person.

Rules for all milestones:

- Do not start milestone N+1 work before N's exit gate passes. Exception:
  spikes, marked `spike:` in commit titles, that do not merge into crates.
- Every exit gate includes R1–R8 (`/AGENTS.md`).
- Performance gates refer to ADR-0007. Correctness gates refer to TESTING.md.
- Effort figures assume one developer working with agents. They are orders of
  magnitude to plan with, not dates.
- **Open milestone:** M1. The owner closes a milestone by changing this line.
  `status/progress.md` (generated) says the state of every milestone and which
  conditions of the open milestone's exit gate hold.

## Overview

| M | Name | Main exit gate | Workstream | Effort (solo) |
| --- | --- | --- | --- | --- |
| M0 | Foundation | Audit green, R1, ledgers and baselines recorded | infra | days |
| M1 | IR core parity | In-scope lit 100% or documented XFAIL; fuzz clean; ≥2x and ≤0.5x RSS | ir | 2–4 months |
| M2 | TableGen in Rust | `--dump-json` identical for every rustc target | tablegen | 1–3 months |
| M3 | MC + object, x86-64 ELF | `llvm/test/MC/X86`, `MC/ELF` in scope pass | mc, object | 3–6 months |
| M4 | x86-64 O0 codegen | rustc `--emit=llvm-bc` → `llc-rs` → runs; O0 gates | codegen | 6–12 months |
| M5 | rustc backend | std builds; rustc test subset at O0; rustc-perf debug gate | rustc | 3–6 months |
| M6 | Middle-end (O1) | Alive2 clean; generated-code gate at O1 | opt | 6–12 months |
| M7 | Optimising x86 codegen (O1–O3) | ADR-0007 gates at O2/O3 | codegen | 12+ months |
| M8 | rustc components | LTO/ThinLTO, coverage, PGO, sanitizer passes | lto, instr | 6–12 months |
| M9 | AArch64 | M4–M7 gates for AArch64 | target | 6–12 months |
| M10 | Remaining rustc targets | Per-target gates, rustc tier order | target | ongoing |
| M11 | Bootstrap | Reproducible stage 2 = stage 3 | release | 3–6 months |
| M12 | Tools and ecosystem | `llvm-tools` parity, optional LLVM-C, Rust linker | tools | ongoing |
| M13 | Default-backend readiness | Go/no-go decision with evidence | gov | n/a |

Critical path: M0 → M1 → M2 → M3 → M4 → M5. M6 can start once M1 is done,
and M8 once M5 is done. With a team, run M2 in parallel with late M1, and M6
in parallel with M3–M5.

---

## M0: Foundation

- **Entry:** branch created from `main`.
- **Deliverables:**
  - pruned tree, audit, and rule R1 (`utils/rust-native/audit_tree.py`);
  - the Track B workspace imported with history as `llvm-rs/` (ADR-0008);
  - documents, ADRs and the port map;
  - CI workflows, Claude Code hooks, skills and subagents;
  - `cargo xtask` with `ci`, `oracle`, `diff`, `lit`, `bench`, `audit` and `upstream-delta`;
  - oracle builds and the first generated status (lit ledger, differential
    re-baseline, perf baseline).
- **Exit gate:** audit green; `cargo xtask ci` green on 1.100.0; lit ledger and
  perf baseline committed; `check_rustc_wrapper.py` passes against the oracle.
- **Kill:** none. This is infrastructure.

## M1: IR core parity (text IR, bitcode, verifier)

- **Entry:** M0 done.
- **Deliverables:**
  1. Split `crates/ir` into `adt`, `ir` (data model), `asmparser`, `asmwriter`,
     `verifier`, `autoupgrade`, and rename packages to `llvm-rs-*`. This is a
     pure refactor: ledger and differential results must not change.
  2. Re-baseline against upstream (M0 found that `main` writes a GUID list
     record, reads bitcode without one as legacy and attaches `!guid` to every
     definition, and has new verifier rules). Port those changes.
  3. Tool CLI compatibility for the flags `llvm/test` uses (`-disable-output`,
     `--disable-verify`, `-o -`, multi-module output, ...) and diagnostic texts
     checked by lit.
  4. Full metadata and debug records, module summaries, use-list order, and
     auto-upgrade of old bitcode.
  5. Fuzz targets for the lexer, parser, bitcode reader and verifier, plus
     differential fuzzing against the oracle.
- **Exit gate:**
  - lit `Assembler/`, `Bitcode/`, `Verifier/`: every test that exercises
    `llvm-as`/`llvm-dis` passes, or is an XFAIL with a reason in the ledger;
  - differential corpus 100% against the same-revision oracle;
  - 24 h of fuzzing without a panic;
  - ADR-0007 tool gates on the bench corpus: ≥2.0x wall, ≤0.5x peak RSS.
- **Kill / re-scope:** if parity requires reproducing C++ internals that
  contradict the arena model (ADR-0002), write an ADR before continuing. If RSS
  cannot reach 0.5x, re-examine the IR layout before M3.

## M2: TableGen in Rust

- **Entry:** M1 data-model crates stable.
- **Deliverables:** a `tablegen` crate that parses `.td` files and evaluates
  records; `llvm-tblgen-rs --dump-json`; Rust emitters for register info,
  instruction info, encodings, subtarget features and scheduling models, which
  feed `mc` and `target-*`. Generated Rust is produced at build time and never
  edited by hand (ADR-0005).
- **Exit gate:** `--dump-json` output identical to `llvm-tblgen --dump-json`
  for the X86, AArch64 and RISCV `.td` roots, and for `llvm/test/TableGen` inputs
  in scope.
- **Kill / re-scope:** if a record-evaluation feature cannot be matched, note it
  in the ADR and keep consuming the oracle's `--dump-json` output as a stopgap,
  with a CI check that the stopgap is not used in release builds.

## M3: MC layer and object files (x86-64 ELF)

- **Entry:** M2 exit gate passes for X86.
- **Deliverables:** `mc` (MCInst, streamer, assembler, fixups, relaxation),
  x86 encoder, assembler parser and disassembler from TableGen data, `object`
  (ELF writer and reader), `debuginfo` (DWARF line tables and `.debug_info`
  basics), and an `llvm-mc-rs` tool.
- **Exit gate:** in-scope `llvm/test/MC/X86` and `llvm/test/MC/ELF` pass through
  the lit overlay. Objects compare equal with `llvm-readobj --all` and
  `llvm-objdump -d` against the oracle on a corpus. Fuzz targets for the
  assembler parser and the object reader are clean.
- **Kill / re-scope:** encoding mismatches that require hand-written tables
  outside TableGen beyond 5% of instructions need an ADR.

## M4: x86-64 codegen at O0

- **Entry:** M3 done.
- **Deliverables:** machine IR, the calling convention from TableGen, an O0
  instruction selector (fast-ISel style), a fast register allocator, frame
  lowering, prologue and epilogue, and emission through `mc` and `object`;
  DWARF line info and variable locations at O0; an `llc-rs -O0` tool.
  Per-function pipeline with function-level parallelism (ARCHITECTURE.md).
- **Exit gate:**
  - correctness: `rustc --emit=llvm-bc` for `core`, `alloc`, `std` and rustc's
    `tests/ui` run-pass subset, compiled with `llc-rs -O0`, links with the
    system linker and runs; in-scope `llvm/test/CodeGen/X86` `-O0` tests pass;
    csmith/yarpgen differential execution is clean for 24 h;
  - performance (ADR-0007 O0): backend time ≥2.0x faster than `llc -O0`, peak
    RSS ≤0.5x, on the rustc-perf debug corpus. Also report Cranelift.
- **Kill / re-scope:** if O0 cannot reach 1.5x after profiling, or Cranelift
  already meets the O0 need with no gap llvm-rs can close, stop and re-scope
  the project around M6/M7 value (ADR).

## M5: rustc backend (`rustc_codegen_llvmrs`)

- **Entry:** M4 done.
- **Deliverables:** `llvm-rs/rustc-backend` implementing `rustc_codegen_ssa`
  traits (ADR-0004), loaded with `-Zcodegen-backend`, pinned to a rustc
  nightly; it builds IR in memory with no text round-trip. CI job for rustc
  tests with the backend.
- **Exit gate:** `core`, `alloc` and `std` build; rustc `tests/ui` (run-pass),
  `tests/codegen-llvm` where applicable, and `tests/run-make` subsets pass at
  `opt-level=0`. rustc-perf `debug` profile: backend time per ADR-0007,
  measured with `-Zself-profile`.
- **Kill / re-scope:** if `rustc_codegen_ssa` needs LLVM-specific behaviour
  that cannot be expressed, document the gap and keep the `--emit=llvm-bc`
  path from M4 as the integration route.

## M6: Middle-end at O1

- **Entry:** M1 done (can run in parallel with M3–M5).
- **Deliverables:** new pass manager, analyses (dominators, loops, alias
  analysis, scalar evolution subset, target library info), O1 pipeline passes
  (SROA, mem2reg, instcombine core, simplifycfg, early-cse, GVN, DCE, inliner
  core), and an `opt-rs` tool that accepts upstream `-passes=` syntax.
- **Exit gate:** Alive2 (`alive-tv`) validates every transformation on the
  inputs of the in-scope `llvm/test/Transforms` tests. In-scope lit tests pass.
  Generated code at O1 meets ADR-0007 on llvm-test-suite and rustc-perf
  runtime benchmarks.
- **Kill / re-scope:** an Alive2-reported miscompile blocks the pass, with no
  exceptions.

## M7: Optimising x86 codegen (O1–O3)

- **Entry:** M4 and M6 done.
- **Deliverables:** an instruction selector for optimised code (ADR to choose
  between a SelectionDAG port, a GlobalISel-style design, or an
  e-graph/pattern-matching design); a greedy register allocator; machine
  scheduling from TableGen models; peephole and machine passes; O2/O3 and Os/Oz
  pipelines.
- **Exit gate:** ADR-0007 O1/O2/O3/Os/Oz gates on llvm-test-suite and rustc-perf
  runtime and opt profiles; in-scope `CodeGen/X86` passes; 24 h of
  differential execution fuzzing clean.
- **Kill / re-scope:** if generated code stays below 0.95x geomean after the
  M7 profiling round, keep O0 (M4/M5) as the product and re-scope O2/O3 (ADR).

## M8: Components rustc needs

- **Entry:** M5 done.
- **Deliverables:** IR linker, LTO and ThinLTO (summaries, import, internalize),
  coverage mapping, instrumentation for PGO and profile use, sanitizer
  instrumentation passes (runtimes stay C/C++ in compiler-rt), and the IPO
  pieces in rustc's `REQUIRED_COMPONENTS`
  (`ipo bitreader bitwriter linker asmparser lto coverage instrumentation`).
- **Exit gate:** the matching rustc test suites (`-Clto`, `-Cprofile-generate`,
  `-Cinstrument-coverage`, `-Zsanitizer`) pass with the backend.

## M9: AArch64

- **Entry:** M7 done for x86-64 (the target abstraction is proven once).
- **Deliverables:** an AArch64 target crate from TableGen data, ELF and Mach-O
  objects.
- **Exit gate:** M3, M4 and M7 gates for AArch64 Linux and macOS.

## M10: Remaining rustc targets

Order by rustc platform tier, then by user demand: i686, RISCV64, WebAssembly,
ARM, PowerPC64, SystemZ, LoongArch, then MIPS, Sparc, NVPTX, AMDGPU, BPF,
Hexagon, MSP430, AVR, M68k, CSKY and Xtensa (the 19 rustc components in
`compiler/rustc_llvm/build.rs`). Each target has its own gate: M3+M4 at
minimum, M7 for tier 1 and tier 2 with host tools. COFF (Windows) and Mach-O
object formats are part of the first target that needs them.

## M11: Bootstrap

- **Entry:** M5 done for the host target; M8 done if the stage needs LTO.
- **Deliverables:** stage 0 is rustc with C++ LLVM, which builds stage 1
  (rustc with llvm-rs); stage 1 builds stage 2, which builds stage 3.
  Documented binary seeds. A C++ LLVM-free build of the core crates.
- **Exit gate:** stage 2 and stage 3 produce identical artifacts; rustc test
  suite at stage 2 passes.

## M12: Tools and ecosystem

- **Deliverables:** Rust versions of the `llvm-tools` rustup component
  (`llvm-ar`, `llvm-objcopy`, `llvm-objdump`, `llvm-nm`, `llvm-size`,
  `llvm-readobj`, `llvm-profdata`, `llvm-cov`); an optional LLVM-C facade for
  non-Rust consumers (ADR-0001); a linker program as a separate, long-term
  project that replaces `rust-lld`.
- **Exit gate:** per-tool lit overlay parity.

## M13: Default-backend readiness

A go/no-go decision, not an implementation milestone. Evidence required:

- the full rustc test suite passes;
- a crater-like run over the top crates shows no new failures;
- ADR-0007 gates hold across rustc-perf;
- reproducible bootstrap;
- a security and fuzzing record;
- maintainer capacity for every supported target.

---

## Always-on work (every milestone)

- Upstream sync (UPSTREAM-SYNC.md): merge `main`, update the backlog, and keep
  ledgers green.
- Ratchets: the lit ledger only improves; perf only improves; unsafe only
  shrinks.
- Status generation: no milestone closes without regenerated `status/` files.

## Out of scope (separate programs)

compiler-rt runtimes (sanitizer, profile, builtins: Rust has `compiler_builtins`),
libunwind, libc, clang, lldb, mlir, and the LLVM C++ API. Revisit only through
an ADR.
