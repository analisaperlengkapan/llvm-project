# 0005: Target data from `.td` files via a Rust TableGen

- Status: Accepted
- Date: 2026-12-08

## Context

Target descriptions are about 660k lines of TableGen (`llvm/lib/Target/**/*.td`)
plus generated C++ tables. X86 alone has about 180k lines of C++. Hand-porting
encodings, register files and scheduling models would be enormous work and
would go stale with every upstream change. Track B's `intrinsic_attrs.rs` (784 KB,
checked in) shows the problem at a small scale.

## Decision

- The `.td` files stay the single source of truth, read unmodified from the
  oracle paths.
- llvm-rs implements TableGen in Rust (`crates/tablegen`): lexer, parser,
  record evaluation, and Rust emitters for the tables that `mc`,
  `target-*` and `ir` (intrinsics) need.
- Correctness oracle: `llvm-tblgen --dump-json` from the C++ oracle must equal
  `llvm-tblgen-rs --dump-json` for the same inputs (M2 exit gate).
- Generated Rust is produced at build time (`build.rs` or an xtask step whose
  output is checked by CI) and never edited by hand. Checked-in generated
  tables such as `intrinsic_attrs.rs` move to generation in M2. Until then
  `utils/rust-native/gen_intrinsics.py` writes that table from the output of
  the oracle's `llvm-min-tblgen`, by hand after a sync.

## Consequences

- An upstream `.td` change flows into llvm-rs on the next build. The lit and
  differential tests show whether behaviour changed.
- M3 (MC) depends on M2.
- Stopgap allowed during M2 only: consuming the oracle's `--dump-json`
  output, behind a feature that release builds reject.

## Alternatives considered

- Hand-written Rust tables: rejected, impossible to keep in sync.
- Adding Rust emitters to the C++ `llvm-tblgen`: rejected, it edits oracle
  paths (R1) and keeps C++ in the build.
