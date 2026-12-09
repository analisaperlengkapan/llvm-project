# Fuzz regressions

One directory per fuzz target (`assemble`, `disassemble`, `roundtrip`). Each
file is an input that once crashed that target. `cargo test` replays every
file through the target's harness (`crates/tools/tests/fuzz_regressions.rs`),
so a fixed crash stays fixed (rule R7).

To add one: minimize the artifact (`cargo xtask fuzz <target> --minimize
<file>`), fix the bug, then copy the minimized input here under a name that
says what it covers.
