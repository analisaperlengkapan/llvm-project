# Generated status

Files here are produced by tools. They are the only source for pass rates and
performance numbers in any document or commit message (rule R4). Do not edit
them by hand; regenerate them.

| File | Producer | Content |
| --- | --- | --- |
| `lit-ledger.json` | `cargo xtask lit --update` | result of every lit test in the ledger suites, and whether it exercises a Rust tool |
| `ir-sweep.txt` | `cargo xtask sweep --update` | every IR file in `llvm/test` that llvm-rs and C++ LLVM treat differently, and how |
| `perf-baseline.json`, `perf-baseline.md` | `cargo xtask bench --update` | tool timings, instructions, peak heap and peak RSS vs `build/oracle-perf` (ADR-0011); the Markdown file appears with the first update under that ADR |
| `upstream-backlog.md` | `cargo xtask upstream-delta --write` | upstream commits touching ported components since their `synced_upstream` |
| `progress.json`, `progress.md` | `python3 utils/rust-native/rn_progress.py --update` | deterministic milestone progress report from `progress-model.toml`, the ledgers and the port map |
| `m0-rebaseline.md` | M0 (one-off record) | what changed when the oracle became the in-tree build |

Each file records the upstream base commit it was produced against. Two M1
gate inputs, `differential.json` and `fuzz.json`, are not produced yet; the
progress report marks them unmeasured instead of estimating them.
