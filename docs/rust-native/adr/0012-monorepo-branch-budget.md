# 0012: Monorepo branch budget and the ADR-0009 trigger

- Status: Accepted
- Date: 2026-12-30

## Context

ADR-0001 keeps `llvm/`, `lld/`, `compiler-rt/`, `libunwind/`, `libc/`,
`cmake/`, `runtimes/` and `third-party/` byte-identical to upstream because
they are the same-revision C++ oracle, the lit suite and the specification.
The rest of the monorepo is pruned.

That leaves a large tree: 107,870 tracked files and 1.72 GB of tracked content,
of which 75,098 files and 1.32 GB are `llvm/test`. Pruning `llvm/test`,
`llvm/docs` or target backends would make the oracle and the parity gates
incomplete. ADR-0009 has the alternative: keep the project and the oracle in
separate repositories, pin the oracle as a submodule and move the pin on sync.

## Decision

1. **Stay with the monorepo while it fits the budget** in
   `utils/rust-native/rustc-needs.toml`:
   - at most 130,000 tracked files;
   - at most 2.5 GB of tracked content;
   - at most 85,000 files under `llvm/test`.
2. `cargo xtask ci` runs `utils/rust-native/rn_branch.py --check`, and
   `cargo xtask docs --update` writes `docs/rust-native/status/scope.md`. The
   check reads the counts and fails when a limit is exceeded. **Do not add a prune rule inside `llvm/` to make the numbers fit.**
3. When a limit is exceeded, execute ADR-0009: move the project files to the
   standalone layout and pin the C++ tree as a submodule. That is the point at
   which the sync changes from a merge of the monorepo to a change of one pin.
4. Tests and documentation are classified as **oracle**, not rustc runtime, in
   `rustc-needs.toml`. Removing them is a parity decision under ADR-0001, not a
   size optimisation.
5. The budget is data, not prose. Changing a limit is a change to
   `rustc-needs.toml` and this ADR, reviewed together.

## Consequences

- The current branch is within budget, so the monorepo stays and the oracle
  continues to be checked in-tree.
- A large future change (another target's full test suite, more vendored
  third-party code, or a test-suite import) cannot silently grow the tree: the
  gate fails and points at ADR-0009.
- `status/scope.md` records the measured counts on every generated-docs update,
  so the decision is driven by data rather than by a feeling that the tree is
  large.
- Moving to ADR-0009 remains a separate migration; this ADR does not perform
  it.

## Alternatives considered

- **Prune `llvm/test` or `llvm/docs` now.** Rejected: it removes the oracle,
  the lit ledger and the differential reference. Track B did this and could not
  make parity claims (ADR-0001).
- **Prune target backends that rustc does not build.** Rejected: rustc needs
  all 19 targets in `compiler/rustc_llvm/build.rs`; see `rustc-needs.toml`.
- **Move to ADR-0009 immediately.** Kept as the trigger, not the default: it
  is a large migration and the current tree still fits the budget. The daily
  sync cost is measured by the sync job, not assumed.
- **A sparse checkout only.** It makes a developer worktree smaller but does
  not shrink the branch or the upstream merge.
