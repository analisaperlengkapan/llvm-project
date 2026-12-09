# 0009: A standalone repository if Actions is blocked on the fork

- Status: Accepted (contingency: carried out only if GitHub blocks Actions again)
- Date: 2026-12-09

## Context

`analisaperlengkapan/llvm-project` is a public fork of `llvm/llvm-project`.
It holds about 3.9 GB, and its daily sync builds LLVM for about an hour on
a free runner. On 2026-12-09, from about 00:16 UTC, GitHub cancelled every
Actions run in it with "repository invocation blocked", and new pushes
started no runs. GitHub's reason was that a fork should not need Actions.
Actions came back after the owner asked GitHub to re-enable it.

While Actions is blocked, the project cannot work:

- no CI runs on pull requests;
- the daily upstream sync does not run;
- the `rust-native` ruleset can merge nothing, because its required checks
  `gate` and `oracle-gates` never arrive.

## Decision

If GitHub blocks or disables Actions on the fork again, the project moves to
a new repository that is not a fork. It holds only the files this project
owns:

- `llvm-rs/`
- `docs/rust-native/`
- `utils/rust-native/`
- `.github/`
- `.claude/`
- `AGENTS.md`
- `CLAUDE.md`

C++ LLVM is not copied in. It is a git submodule of `llvm/llvm-project`,
pinned to one upstream commit, and CI fetches that commit shallowly. The
oracle is built from the pinned commit, so the same-revision oracle of
ADR-0003 still holds. The daily sync becomes a pull request that moves the
pin, then runs the lit ledger ratchet and records the upstream backlog as
today. The rulesets in `utils/rust-native/rulesets/` are applied to the new
repository.

The move is not made pre-emptively. The owner confirms it when the trigger
happens.

## Consequences

- The repository shrinks from gigabytes to megabytes, and its content
  differs clearly from LLVM.
- R1 becomes structural: the oracle is not in the repository at all, so
  `prune-list.txt`, the pruning in `sync-upstream.sh` and merge conflicts
  with upstream go away.
- Work when the trigger happens, in one pull request series:
  - make the LLVM source path configurable in `xtask` (oracle, lit, diff),
    `check_rustc_wrapper.py` and `rn_lit.py`;
  - rework `audit_tree.py`, `sync-upstream.sh`, `ci-fetch-base.sh`, the
    R1 hooks in `.claude/settings.json`, and the layout in AGENTS.md;
  - carry the `llvm-rs/` history over with `git subtree split`;
  - write an ADR that supersedes the in-tree layout of ADR-0003 and R1's
    wording.
- Issues and pull requests (#1 onward) stay in the old repository, which
  becomes a read-only archive.
- Until the move, if Actions is blocked, an administrator sets the
  `rust-native` ruleset to "Disabled" so that urgent fixes can merge
  (UPSTREAM-SYNC.md, "Branch protection").

## Alternatives considered

- Detaching the fork from the fork network: GitHub's self-service "Leave
  fork network" accepts only forks under 1 GB, so this one needs GitHub
  Support. Issues and pull requests are not kept. The repository would
  still be an LLVM-sized copy, so the heuristic that flagged it could flag
  it again.
- A standalone repository with a full copy of the tree and its history: it
  has the same size problem. It also needs a full clone of LLVM, and pushes
  split under GitHub's 2 GB limit per push.
- Self-hosted runners: rejected in M0 for a public repository, because
  pull requests from forks could run code on them.
