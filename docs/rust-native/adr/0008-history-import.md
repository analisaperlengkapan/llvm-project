# 0008: Importing Track B with history

- Status: Accepted
- Date: 2026-12-08

## Context

The owner's earlier branch `irhasar/llvm-project@rust-migration-track-b-roundtrip-parity`
(tip `071ae221fc90cade306bf1dae469594abd71a880`) contains:

- `llvm-rust/`: the Track B pure-Rust workspace (support, ir, bitcode, tools,
  differential corpus, benchmarks): 312 commits, linear, by `irhasar` and
  `openhands`;
- Track A material: Rust leaf crates behind a C ABI in
  `llvm/lib/Support/rust`, `llvm/lib/Demangle/rust`,
  `llvm/cmake/modules/AddRustLibrary.cmake` and `MIGRATION_TO_RUST.md`;
- documents (`RUST_LLVM_TRACK_B.md`, `AGENTS.md`) and CI scripts for a pruned
  tree.

Its merge base is about 25,000 commits behind `main`, and it removed
`llvm/test` and `llvm/docs`, so merging the branch itself was not an option.

The commit messages explain why each optimisation was made ("use a dense seen
map while ordering metadata", ...). That is worth keeping for `git blame` and
for bisecting performance changes.

## Decision

- Replay the 312 commits that touch `llvm-rust/` as a linear history whose
  trees contain only that directory, renamed to `llvm-rs/`. Keep the original
  author, committer, dates and messages. Add an `Imported-from:` trailer with
  the source commit. Merge it into `rust-native` with
  `--allow-unrelated-histories`.
- Verified: the final tree equals `071ae221:llvm-rust`; no secrets matched a
  scan of every blob; the largest blob is 784 KB (`intrinsic_attrs.rs`).
- Do not import Track A material.
- Rewrite the documents instead of importing them: their substance (bootstrap
  stages, gates, kill criteria, measurement policy) is in ROADMAP.md,
  ARCHITECTURE.md, TESTING.md and BENCHMARKING.md. The performance playbook is
  kept verbatim in `notes/m1-performance-playbook.md` and the journal in
  `notes/m1-journal.md`.
- Adapt rather than import the CI scripts (`audit_tree.py`,
  `check_rustc_wrapper.py`, `rustc-integration.yml`).

## Consequences

- `git log -- llvm-rs` shows the full Track B history; `git blame` works.
- Commits from before the import have `llvm-rust:` titles and say "LLVM 19"
  or "LLVM 23" where they describe the earlier oracles (ADR-0003 supersedes
  that).

## Alternatives considered

- A squashed snapshot: simpler, but it loses the reasoning behind each
  optimisation.
- `git subtree split`: equivalent result, but it walks the whole monorepo
  history and is very slow on LLVM.
