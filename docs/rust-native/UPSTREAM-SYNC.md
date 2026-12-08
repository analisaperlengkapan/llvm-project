# Following upstream LLVM

## Branch model

| Branch | Content | Who changes it |
| --- | --- | --- |
| `main` | exact mirror of `llvm/llvm-project` `main` | fast-forward only, never edited |
| `rust-native` | pruned tree + `llvm-rs/` + docs + CI | PRs and `sync-upstream.sh` |
| `rn/<milestone>-<topic>` | work branches | merged into `rust-native` by PR |

## Sync procedure (daily on GitHub; by hand when the daily job needs triage)

```sh
# once: git remote add upstream https://github.com/llvm/llvm-project.git
git fetch upstream main && git push origin upstream/main:main   # update the mirror
git switch rust-native
utils/rust-native/sync-upstream.sh            # merge main, re-apply pruning, audit
cd llvm-rs && cargo xtask oracle              # rebuild both oracle builds
cargo xtask lit --check                       # classify new failures
cargo xtask diff
cargo xtask upstream-delta --write            # status/upstream-backlog.md
```

`sync-upstream.sh`:

1. Refuses to run with a dirty tree.
2. Merges `main` (`--no-ff`, no commit yet).
3. Resolves modify/delete conflicts in pruned paths by deleting again
   (`prune-list.txt`: every upstream file under those paths is removed).
4. Fails on any other conflict. Oracle paths never conflict, because they are
   never edited on this branch (R1).
5. Runs `audit_tree.py`. A new upstream top-level directory makes the audit fail
   until it is classified in `prune-list.txt` or `oracle-paths.txt` with an ADR
   note.
6. Commits the merge as `rust-native: merge upstream <sha>`.

## Turning upstream changes into port work

The port map (`port-map.toml`) records, for every component that has a Rust
port:

- `cpp`: C++ paths it mirrors;
- `tests`: lit directories that check it;
- `synced_upstream`: the upstream commit whose behaviour the port matches.

`cargo xtask upstream-delta` lists upstream commits between
`synced_upstream` and `main` that touch those C++ or test paths, grouped by
component. `--write` writes `status/upstream-backlog.md`. The
`rn-upstream-sync` skill then:

1. Runs the lit ledger. New upstream tests appear automatically; a failing new
   test is classified as *new feature to port* or *regression*.
2. Ports each backlog item (`rn-port`), or records why it does not apply.
3. Sets `synced_upstream` to the merged commit once the component's tests pass
   again.

Example from M0: upstream started writing `!guid` metadata for every global
value (the AssignGUID change) and added verifier rules. The differential
harness showed it at once (109 failures with a `!guid`-only diff), and it
became the first backlog item of M1.

## Shallow clones

`upstream-delta` needs the history between `synced_upstream` and `main`. In a
shallow clone, run `git fetch --deepen=<n> origin main` or
`git fetch --unshallow origin main` first; the command says so when history is
missing.

## rustc compatibility

`utils/rust-native/check_rustc_wrapper.py` compiles rustc's C++ LLVM wrapper
(`compiler/rustc_llvm/llvm-wrapper`) against the oracle headers in syntax-only
mode. It shows when an upstream API change would break rustc's own LLVM
backend. Run it after each sync. The `rn-oracle-gates` workflow runs it on
every push and PR against rustc `main`. The `rn-rustc-integration` workflow
goes further: it vendors the oracle paths as rustc's `src/llvm-project` and
builds `rustc_llvm` whenever the oracle paths or the prune list change (that
is, after each sync), or stage 1 and `tests/codegen-llvm` on demand. Its
Monday and Thursday runs check a newer rustc `main` against the same tree.

LLVM's compiles go through ccache, kept in the Actions cache (about 0.2 GB per
tree). It only pays off while the tree stays the same, because upstream
changes headers that nearly every file includes. Measured on 48 cores
(2026-12-08, rustc `4eff78e21974`, quick mode):

| Run | Hits | Wall | CPU |
| --- | --- | --- | --- |
| Empty cache | 0% | 15.4 min | 628 min |
| Same tree | 100% | 2.1 min | 17 min |
| After the sync `334b050eeef1..b7b29373cb3a` (44 commits, touches `llvm/ADT/SmallVector.h`) | 2.6% | 15.3 min | 627 min |

On a free 4-vCPU runner, a scheduled run therefore takes minutes. The run
after a sync still rebuilds nearly all of LLVM, which takes about three hours.

## Automation on GitHub

- **Daily merge.** `rn-upstream-sync` runs every day at 20:00 UTC (03:00 WIB).
  Upstream lands dozens of commits a day, so daily merges keep each triage
  small. It runs these steps:

  1. Fast-forward the `main` mirror.
  2. Merge it into `rust-native` with `sync-upstream.sh`.
  3. Build the oracle for the new upstream commit (about 45 minutes on the
     free runner). It goes to the Actions cache, so the CI of the push restores
     it instead of building it again.
  4. Run the lit ledger ratchet.
  5. If the ratchet passes, commit the regenerated `status/lit-ledger.json`
     and `status/upstream-backlog.md` and push `rust-native`.
  6. If the merge or a gate fails, `rust-native` stays as it was. The merge
     goes to the branch `rn/upstream-sync` with a pull request "needs triage".
     While that pull request is open, later runs merge upstream into its
     branch, so fixes pushed there are kept. Merge the pull request once its
     CI is green.
- **Token.** The job needs the `RN_MIRROR_TOKEN` secret. This is a
  fine-grained token for this repository only, with these permissions set to
  write:
  - Contents
  - Workflows
  - Pull requests

  `GITHUB_TOKEN` cannot do the job, for two reasons:
  - It may not push commits that change files under `.github/workflows/`, and
    upstream changes them often.
  - Pushes made with it start no workflows, so the merge would skip CI.

  Without the secret, the job only dry-runs the merge against
  `llvm/llvm-project` and lists conflicts outside pruned paths. To update the
  mirror by hand, use "Sync fork" on the `main` branch page, or
  `gh api -X POST repos/<owner>/llvm-project/merge-upstream -f branch=main`.
- **rustc wrapper.** `check_rustc_wrapper.py` does not block. rustc pins its
  own LLVM, so an upstream API change can break its C++ wrapper until rustc
  catches up, and nothing on this branch can fix that (R1). A failure is a
  warning to plan M5 around.
- **Default branch.** GitHub runs `schedule` and `workflow_dispatch` triggers
  only for workflow files on the default branch. `main` is a pure mirror and
  cannot carry them, so the default branch must be `rust-native` for the
  scheduled jobs and the "Run workflow" button to exist.
- **Shallow CI clones.** Workflows fetch with `ci-fetch-base.sh`, which
  deepens the clone in steps until `HEAD` and the mirror share a merge base,
  instead of a fixed depth that breaks once upstream is a few weeks ahead.
