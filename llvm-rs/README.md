# llvm-rs

The pure-Rust LLVM core of the `rust-native` branch. Read `/AGENTS.md` first.

## Crates today

| Crate | Package | Contents |
| --- | --- | --- |
| `crates/support` | `llvm-rust-support` | arena, errors, diagnostics |
| `crates/ir` | `llvm-rust-ir` | IR model, textual parser and printer, verifier, auto-upgrade |
| `crates/bitcode` | `llvm-rust-bitcode` | bitstream, bitcode reader and writer |
| `crates/tools` | `llvm-rust-tools` | `llvm-as-rust`, `llvm-dis-rust`, `llvm-rust-bench` |
| `xtask` | `xtask` | `cargo xtask ...` developer commands (not shipped) |

Packages keep their Track B names until the M1 crate split
(`docs/rust-native/ROADMAP.md`), which also renames them to `llvm-rs-*` and
moves the parser, printer and verifier out of `crates/ir`.

## Commands

```sh
cargo xtask ci          # fmt --check, clippy -D warnings, tests
cargo xtask oracle      # configure and build the C++ oracle in ../build (once)
cargo xtask diff        # tests/differential.sh against ../build/oracle-assert
cargo xtask lit --check # unmodified llvm/test with llvm-as/llvm-dis swapped
cargo xtask bench       # tools vs ../build/oracle-perf
cargo xtask audit       # tree layout and rule R1
```

`CARGO_TARGET_DIR` defaults to `../build/llvm-rs-target` through
`.cargo/config.toml`, so the overlay and benchmark scripts find the binaries.

## Status

Do not record status here. The generated files in `docs/rust-native/status/`
are the only source for pass rates and performance numbers (rule R4). The
Track B development journal, with the reasoning behind each optimisation, is
in `docs/rust-native/notes/m1-journal.md`.
