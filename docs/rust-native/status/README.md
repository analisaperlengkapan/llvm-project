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
| `progress.md` | `cargo xtask progress --update`, and every command above | the status of each milestone and which conditions of the open milestone's exit gate are met, open, enforced or not measured, from the files above, the port map, the roadmap and the required-check configuration; there is no score, and its git history is the progress over time |
| `m0-rebaseline.md` | M0 (one-off record) | what changed when the oracle became the in-tree build |

Each file records the upstream base commit it was produced against.
