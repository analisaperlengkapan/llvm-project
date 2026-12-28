---
name: rn-upstream-sync
description: Merge upstream LLVM (the main mirror) into rust-native, re-apply pruning, rebuild the oracle, classify new lit failures and produce the upstream port backlog. Use when asked to sync with upstream LLVM, update to a newer LLVM, or follow up upstream changes in Rust.
---

# Sync rust-native with upstream LLVM

Procedure from `docs/rust-native/UPSTREAM-SYNC.md`. Do not push without
the user's confirmation.

On GitHub the daily `rn-upstream-sync` workflow merges upstream by itself,
through a pull request from `rn/upstream-sync` with auto-merge on: the
`rust-native` ruleset merges it once `gate`, `oracle-gates` and `fuzz` pass. Nobody,
the job included, pushes to `rust-native` directly. Work by hand only in two cases:
- When its pull request stays open as "needs triage": check out
  `rn/upstream-sync`, run steps 5–8 below there, push the fixes to it, and
  merge the pull request once CI is green.
- When the job failed without a pull request (a conflict outside pruned
  paths, or the tree audit): run the steps below locally.

1. Point local `main` at upstream (never commit on it):
   ```sh
   git fetch upstream main     # remote: https://github.com/llvm/llvm-project.git
   git branch -f main upstream/main   # local main; the GitHub mirror may lag
   ```
2. Preview, then merge:
   ```sh
   utils/rust-native/sync-upstream.sh --dry-run
   utils/rust-native/sync-upstream.sh
   ```
   Conflicts outside pruned paths stop the script, usually in `README.md` (branch
   banner). Keep the banner and upstream's text, then run `audit_tree.py` and
   commit. If the audit reports an *unclassified top-level path*, upstream added
   a project: decide prune or keep, edit `prune-list.txt` or
   `oracle-paths.txt`, and add a note to ADR-0001.
3. Rebuild the oracle in the background: `cd llvm-rs && cargo xtask oracle`.
   Then regenerate the intrinsic table:
   `python3 utils/rust-native/gen_intrinsics.py`.
4. Check rustc compatibility: `python3 utils/rust-native/check_rustc_wrapper.py`.
5. Run `cargo xtask lit --check --synced`, `cargo xtask sweep --check
   --synced` and `cargo xtask diff`. For each new
   failure, use `rn-lit-triage`: is it a new upstream feature (backlog) or a
   regression in llvm-rs (fix now)?
6. Re-run the reproduction of every open entry in
   `docs/rust-native/divergences.md` with the new oracle. If C++ now behaves
   correctly, make llvm-rs follow it and move the entry to "Closed" (ADR-0010).
7. `cargo xtask lit --update` and `cargo xtask sweep --update` record the
   ledgers for this upstream commit: `oracle-gates` fails with older ones.
   `cargo xtask upstream-delta --write` writes `status/upstream-backlog.md`.
   Summarise it per component and milestone for the user.
8. Commit the regenerated status files:
   `rust-native: update status after upstream <sha>`.
