# 0001: Scope and compatibility contract

- Status: Accepted
- Date: 2026-12-08

## Context

The goal is a pure-Rust replacement for the LLVM that rustc uses, not for all of
the LLVM monorepo. Cross-checked against rust-lang/rust:

- `compiler/rustc_llvm/build.rs`: required components `ipo bitreader bitwriter
  linker asmparser lto coverage instrumentation`, plus 19 target components
  (x86, arm, aarch64, amdgpu, avr, loongarch, m68k, csky, mips, powerpc,
  systemz, webassembly, msp430, sparc, nvptx, hexagon, riscv, xtensa, bpf);
- `src/bootstrap/src/core/build_steps/llvm.rs`: builds LLVM, LLD (`rust-lld`),
  compiler-rt (profiler and sanitizer runtimes) and libunwind, and optionally
  clang, polly, offload/openmp and Enzyme.

`LLVMSupport` includes `../libc` (APFloat uses libc's shared math), so `libc/`
is needed even though rustc does not build LLVM libc.

## Decision

1. Keep, byte-identical to upstream (oracle): `llvm/` (all of it, including
   `test/`, `unittests/`, `docs/` and every target), `lld/`, `compiler-rt/`,
   `libunwind/`, `libc/`, `cmake/`, `runtimes/`, `third-party/`, `utils/docs/`.
   Remove the rest (`utils/rust-native/prune-list.txt`).
2. Do not prune inside `llvm/`. Removing non-rustc targets or tests saves
   little and breaks the "identical to upstream" rule and test parity. (The
   Track B branch removed `llvm/test` and `llvm/docs` and then could not make
   parity claims.)
3. Compatibility contract of llvm-rs:

| Surface | Required | Notes |
| --- | --- | --- |
| Textual IR | yes | parse and print as LLVM does at the same revision |
| Bitcode | yes | read and write; deterministic |
| Object files | yes | ELF first, then COFF and Mach-O with their first target |
| DWARF | yes | checked with the oracle's tools |
| Tool CLIs | yes, for tested flags | so unmodified lit tests run |
| `rustc_codegen_ssa` backend | yes | the product (ADR-0004) |
| LLVM-C API | optional, late (M12) | for non-Rust consumers only |
| LLVM C++ API/ABI | no | would force a C++ facade |

4. Optional rustc features (clang-based tests, polly, offload, Enzyme, BOLT in
   rustc's dist pipeline) are out of scope. Restoring one needs an ADR.

## Consequences

- Merges from upstream conflict only in pruned paths, which the sync script
  resolves automatically.
- rustc's stock `rustc_codegen_llvm` cannot use llvm-rs. That is accepted;
  ADR-0004 covers the integration.

## Alternatives considered

- Prune to only what rustc builds, including `llvm/test` and `docs` (the Track B
  approach): rejected because it loses the oracle.
- Full monorepo: rejected because irrelevant projects cost CI and review time.
