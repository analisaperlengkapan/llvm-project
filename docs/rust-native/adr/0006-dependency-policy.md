# 0006: Dependency policy

- Status: Accepted
- Date: 2026-12-08

## Context

The core will be part of the Rust toolchain's trusted base, and its
performance depends on data-structure control. Pure-Rust crates exist for
several parts (for example `gimli` for DWARF, `object` for object files,
`regalloc2` from Cranelift). They would save time but bring different data
models and a supply-chain surface.

## Decision

- Core crates (everything under `llvm-rs/crates`) have **no external
  dependencies** (rule R5). This matches Track B, which has none today.
- An exception requires an ADR covering: why in-house is worse, the license
  (Apache-2.0 WITH LLVM-exception, Apache-2.0 or MIT), maintenance status,
  `unsafe` review, and the performance impact. The crate is then vendored
  under `llvm-rs/vendor/` with its lockfile and checked by `cargo-deny`.
- `dev-dependencies` for testing (fuzzing, property tests) and `xtask` may use
  crates.io dependencies, pinned in `Cargo.lock`.
- The first candidate for an exception, to be decided in M7: `regalloc2`
  (Apache-2.0 WITH LLVM-exception).

## Consequences

- More code to write in DWARF and object handling (M3). It is needed anyway
  for byte-exact compatibility with LLVM's output.

## Alternatives considered

- Free use of crates.io: rejected for the core.
- Forbidding dev dependencies: rejected, fuzzing needs them.
