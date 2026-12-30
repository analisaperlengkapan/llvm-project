# Following upstream LLVM

## Branch model

| Branch | Content | Who changes it |
| --- | --- | --- |
| `main` | mirror of `llvm/llvm-project` `main` (may lag; nothing depends on it) | fast-forward only, never edited |
| `rust-native` | pruned tree + `llvm-rs/` + docs + CI | PRs, and the daily sync via `rn/upstream-sync` |
| `rn/<milestone>-<topic>` | work branches | merged into `rust-native` by PR |

## Sync procedure (daily on GitHub; by hand when the daily job needs triage)

```sh
# once: git remote add upstream https://github.com/llvm/llvm-project.git
git fetch upstream main && git branch -f main upstream/main   # local main = upstream
git switch rust-native
utils/rust-native/sync-upstream.sh            # merge main, re-apply pruning, audit
cd llvm-rs && cargo xtask oracle              # rebuild both oracle builds
cargo xtask lit --check --synced              # classify new failures
cargo xtask sweep --check --synced            # nothing may crash llvm-rs
cargo xtask lit --update && cargo xtask sweep --update   # CI wants the ledgers of this commit
cargo xtask diff
cargo xtask upstream-delta --write            # status/upstream-backlog.md
python3 ../utils/rust-native/gen_intrinsics.py  # intrinsic names, types, attributes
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

Example from M0: upstream started writing a GUID list record
(`MODULE_CODE_GUIDLIST`) in every module, and its reader treats bitcode
without one as legacy and attaches `!guid` metadata to every definition. The
Rust writer did not write the record, so the C++ `llvm-dis` printed `!guid`
on everything it read. The differential harness showed it at once (109
failures with a `!guid`-only diff), and it became the first backlog item of
M1.

`gen_intrinsics.py` writes `crates/ir/src/intrinsic_attrs.rs` with the new
oracle's `llvm-min-tblgen`. Until it runs, an intrinsic that upstream added is
unknown to the port, and one whose types changed is checked against the old
types. The daily job runs it before the lit ledger, and `oracle-gates` fails
when the table is not that of the oracle (`--check`).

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
tree). It pays off when the upstream delta leaves widely included headers
alone. That holds for most small daily syncs, but not for a sync that changes
a header such as `llvm/ADT/SmallVector.h`. Measured on 48 cores
(2026-12-08, rustc `4eff78e21974`, quick mode):

| Run | Hits | Wall | CPU |
| --- | --- | --- | --- |
| Empty cache | 0% | 15.4 min | 628 min |
| Same tree | 100% | 2.1 min | 17 min |
| After the sync `334b050eeef1..b7b29373cb3a` (44 commits, touches `llvm/ADT/SmallVector.h`) | 2.6% | 15.3 min | 627 min |

On a free 4-vCPU runner, on 2026-12-08:

| Run | Hits | Build | Job |
| --- | --- | --- | --- |
| 48089881346: sync to `ab38c8d05373` (62 commits, after a cache for another tree) | 1.85% | 65 min | 68 min |
| 48106006548: daily sync `ab38c8d05373..ef06fe5930a5` (5 commits) | 99.88% | 4.4 min | 8.4 min |

## Automation on GitHub

- **Daily merge.** `rn-upstream-sync` runs every day at 20:17 UTC (03:17 WIB).
  The minute is deliberate: GitHub delays scheduled runs at the start of an
  hour and drops some under load, and the first 20:00 UTC slot never ran.
  Upstream lands about 200 commits a day, so daily merges keep each triage
  small. Each run takes these steps:

  1. Merge `llvm/llvm-project` `main` into `rust-native` with
     `sync-upstream.sh`.
  2. Build the oracle for the new upstream commit, about 45 minutes on the
     free runner. It goes to the Actions cache, so the CI after the merge
     restores it.
  3. Regenerate the intrinsic table (`gen_intrinsics.py`) and commit it if it
     changed.
  4. Run the lit ledger ratchet.
  5. Commit the regenerated files in `status/`.
  6. Push the branch `rn/upstream-sync` and open a pull request with the
     results.

  If the ratchet passed, the job starts `rn-ci` and `rn-oracle-gates` on the
  branch, because a pull request opened with `GITHUB_TOKEN` starts no
  workflows. The perf guard there compares with the `rust-native` commit
  the merge started from. Once their jobs pass, the job merges the pull
  request (`utils/rust-native/wait-for-merge.sh --merge`): the `rust-native`
  ruleset (see "Branch protection" below) accepts nothing earlier. It then starts `rn-ci`, `rn-oracle-gates` and
  `rn-rustc-integration` on `rust-native`. If the checks take longer than
  90 minutes, the job stops waiting with a warning. Auto-merge, which the
  job also turns on, then merges the pull request later, and CI on
  `rust-native` has to be started by hand. The merge does not depend on
  auto-merge: without the "Allow auto-merge" setting the job only warns.

  If a gate failed, here or in a required check on the branch, the pull
  request stays open as "needs triage", with auto-merge off and CI started
  on its branch. Its comment says whether a check failed or the job itself
  did. While it is open, later runs merge upstream into
  its branch, which keeps the fixes pushed there, and they leave the merge to
  a human. A conflict outside pruned paths, or a failed tree audit, fails
  the job before any pull request is opened. GitHub then sends a failure
  email; finish that merge by hand.
- **No personal token needed.** GitHub refuses a push made with
  `GITHUB_TOKEN` only when files under `.github/workflows/` differ between
  the old and the new commit of the branch. For a new branch, the comparison
  is against the default branch. A probe workflow confirmed this on
  2026-12-08: a merge whose history contains upstream commits that change
  workflows is accepted, as long as the merge result does not change them.
  Upstream's workflows are pruned, so the sync merge never changes them.

  The `main` mirror is different. Its workflow files do change, so
  `GITHUB_TOKEN` cannot fast-forward it on those days, and the job only tries.
  Nothing depends on the mirror: CI and the sync read the upstream base from
  `llvm/llvm-project` directly. To keep it current, use "Sync fork" on the
  `main` branch page. Alternatively, set the optional `RN_MIRROR_TOKEN`
  secret: a fine-grained token for this repository with Contents and
  Workflows write access. The job needs "Allow GitHub Actions to create and
  approve pull requests" in the repository's Actions settings.
- **rustc wrapper.** `check_rustc_wrapper.py` does not block. rustc pins its
  own LLVM, so an upstream API change can break its C++ wrapper until rustc
  catches up, and nothing on this branch can fix that (R1). A failure is a
  warning to plan M5 around.
- **Default branch.** GitHub runs `schedule` and `workflow_dispatch` triggers
  only for workflow files on the default branch. `main` is a pure mirror and
  cannot carry them, so the default branch must be `rust-native` for the
  scheduled jobs and the "Run workflow" button to exist.
- **Branch protection.** Two repository rulesets, kept in
  `utils/rust-native/rulesets/` and applied by a repository admin with
  `utils/rust-native/apply-rulesets.sh`. For `rust-native` the script also
  turns on the repository settings "Allow merge commits" and "Allow
  auto-merge".

  - `rust-native` accepts changes only through a pull request, once the
    required checks `gate` (rn-ci), `oracle-gates` (rn-oracle-gates) and
    `fuzz` (rn-fuzz)
    pass on its head and its review threads are resolved. The head must
    contain the tip of `rust-native` ("Require branches to be up to date"):
    two pull requests that pass one by one can fail together, and the
    ledgers and `status/progress.md` can merge into numbers that no run
    gave. If `rust-native` moved, use "Update branch"; the checks run
    again. The sync job does not do that for its own pull request: a push
    with `GITHUB_TOKEN` may not bring in a change of a workflow. Then the
    pull request stays open for a human. Force pushes and
    deletion are refused. Only merge commits are allowed: squashing or
    rebasing a sync pull request would drop the upstream history that the
    next merge needs as its merge base. No approval is required, because
    the project has one maintainer; raise
    `required_approving_review_count` when it has more. GitHub then also
    applies its default `require_extra_approval_for_unattributed_changes`:
    one more approval for pull requests that Copilot opens without a human
    collaborator (it does nothing while the count is 0). Nobody bypasses it,
    administrators and the sync job included. In an emergency, an
    administrator sets the ruleset to "Disabled" in the repository settings,
    then back to "Active". A block of GitHub Actions on the repository is
    such an emergency, because no required check can arrive. If it happens
    again, the project moves to a standalone repository (ADR-0009).
  - `main` refuses force pushes and deletion. Fast-forwards still work, so
    "Sync fork" and the sync job keep the mirror current.

  `rn-ruleset-audit` compares the files with the live rulesets every week and
  fails when they differ, or when it cannot read them.

  Checks count only when GitHub Actions reports them. A commit status with
  the same name from another source does not satisfy the ruleset. The
  required checks are job names. `oracle-gates` and `fuzz` are the last jobs
  of their workflows and pass when all the others did, so a new job there
  needs no change to the ruleset. A pull request that renames one of the
  three jobs also updates `rulesets/rust-native.json`, and the
  script runs again when it merges. Otherwise every pull request waits for
  a check that never comes.
- **Shallow CI clones.** Workflows fetch with `ci-fetch-base.sh`, which
  deepens the clone in steps until `HEAD` and upstream `main` share a merge base,
  instead of a fixed depth that breaks once upstream is a few weeks ahead.
