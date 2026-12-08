# rust-native documentation

The `rust-native` branch ports LLVM to pure Rust as a rustc backend, while
keeping C++ LLVM in the tree as the oracle. Start here.

| Document | Purpose |
| --- | --- |
| [ROADMAP.md](ROADMAP.md) | Milestones M0–M13, entry and exit gates, kill criteria, workstreams |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Crate layout, IR memory model, parallelism, error and unsafe policy |
| [TESTING.md](TESTING.md) | How correctness is proven: oracle, lit ledger, differential, fuzzing, Alive2 |
| [BENCHMARKING.md](BENCHMARKING.md) | How performance is measured and compared |
| [UPSTREAM-SYNC.md](UPSTREAM-SYNC.md) | Merging upstream LLVM and turning its changes into port work |
| [PORTING-GUIDE.md](PORTING-GUIDE.md) | Step-by-step procedure for porting one component |
| [GLOSSARY.md](GLOSSARY.md) | Terms: opt levels, oracle, ratchet, codegen_ssa, ... |
| [adr/](adr/README.md) | Architecture decision records (why things are the way they are) |
| [port-map.toml](port-map.toml) | C++ component to Rust module map, with the last synced upstream commit |
| [status/](status/README.md) | **Generated** pass rates and performance numbers (rule R4) |
| [notes/](notes/) | Track B journal and format notes from M1 |

## The three promises

The branch is organised around three requirements:

1. **Correctness is easy to check.** The C++ oracle is built from the same
   upstream commit and the unmodified `llvm/test` suite runs against the Rust
   tools (TESTING.md).
2. **Performance is easy to compare.** One protocol, same-revision C++ build,
   generated reports (BENCHMARKING.md).
3. **Upstream LLVM can be followed.** `main` mirrors upstream; every sync
   produces a backlog of upstream changes in ported areas (UPSTREAM-SYNC.md).
