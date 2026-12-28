# Fuzz regressions

One directory per fuzz target (`assemble`, `disassemble`, `roundtrip`). Each
file is an input that once crashed that target. `cargo test` replays every
file through the target's harness (`crates/tools/tests/fuzz_regressions.rs`),
so a fixed crash stays fixed (rule R7).

To add one: minimize the artifact (`cargo xtask fuzz <target> --minimize
<file>`), fix the bug, then copy the minimized input here under a name that
says what it covers. A hand-reduced input that reaches the same code is
better than an unreadable one.

The replay only checks that nothing panics. Assert what Rust does on the
input in a Rust test as well: `crates/ir/tests/fuzz_findings.rs` for
`assemble`; the regression table in `crates/bitcode/tests/roundtrip.rs` for
`disassemble`; `crates/tools/tests/diagnostics.rs` for the message of a module
that does not assemble; a file in `tests/corpus`, which `cargo xtask diff`
compares with C++, for the rest of `roundtrip`. For bitcode, pick an input whose size is a multiple of four
and whose wrapper header fits the file. Otherwise the reader rejects it
before the fixed code runs, as C++ `initStream` does.

A regression is not evidence for a divergence (`docs/rust-native/divergences.md`):
only a Rust test that asserts the result is.
