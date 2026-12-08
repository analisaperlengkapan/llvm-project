# 0004: rustc integration through `rustc_codegen_ssa`

- Status: Accepted
- Date: 2026-12-08

## Context

rustc uses LLVM through `rustc_codegen_llvm` and the C++ files in
`compiler/rustc_llvm/llvm-wrapper/` (`RustWrapper.cpp` about 72 KB,
`PassWrapper.cpp` about 63 KB, plus coverage, linker and symbol wrappers).
They use LLVM's C++ API directly: `PassBuilder`, `TargetMachine`, LTO/ThinLTO
internals, sanitizer passes and more. An LLVM-C-compatible library would not
be enough, and offering the C++ API would need a C++ facade, against the
pure-Rust goal.

rustc already supports alternative backends behind the `rustc_codegen_ssa`
traits: `rustc_codegen_cranelift` and `rustc_codegen_gcc`, loaded with
`-Zcodegen-backend=<path>`.

## Decision

- The product integration is a new backend, `llvm-rs/rustc-backend`
  (`rustc_codegen_llvmrs`), implementing `rustc_codegen_ssa`. It builds llvm-rs
  IR in memory.
- It is built with the rustc nightly it targets (`rustc_private`), outside the
  stable workspace (rule R6). The nightly is pinned and bumped on purpose.
- Before the backend exists, rustc output reaches llvm-rs through files:
  `rustc --emit=llvm-bc` (C++ LLVM) → `llc-rs` → object → system linker. M4
  uses this path.
- LLVM-C compatibility is optional (ADR-0001, M12).

## Consequences

- Behaviour that rustc gets from LLVM-specific wrapper code (LTO, coverage,
  sanitizers, PGO) has to be implemented behind `rustc_codegen_ssa` (M8).
- The backend needs an update for each rustc nightly bump.

## Alternatives considered

- Drop-in replacement for `libLLVM` (C++ ABI): rejected, it needs C++.
- LLVM-C only: rejected, rustc's wrappers use the C++ API.
- Forking rustc to change `rustc_codegen_llvm`: rejected, not maintainable.
