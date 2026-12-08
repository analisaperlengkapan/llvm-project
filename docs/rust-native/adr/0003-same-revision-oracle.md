# 0003: Same-revision in-tree C++ oracle

- Status: Accepted
- Date: 2026-12-08

## Context

Track B compared against prebuilt LLVM 19.1.7, then 23.1.8 from apt.llvm.org,
while the tree itself was a newer `main`. The documents disagreed on which
version was the oracle. When M0 rebuilt the oracle from the tree's own commit
(LLVM 24.0.0git), the differential corpus dropped from 161/161 to 38/187:

- upstream now writes `!guid` metadata on every global value (109 failures
  with a `!guid`-only diff);
- new verifier rules reject 11 fixtures (`captures(ret: ...)` on non-pointer
  returns, `va_arg` of aggregates, alias-scope domains);
- one fixture triggers an assertion failure in C++ LLVM itself.

Distro tools also link `libLLVM.so`, which made the performance comparison
look better than it is (BENCHMARKING.md).

## Decision

- The oracle is C++ LLVM built from this branch's upstream base (`git
  merge-base HEAD main`), in two configurations: `build/oracle-assert`
  (assertions on, for correctness) and `build/oracle-perf` (assertions off,
  static, for performance).
- `cargo xtask oracle` builds both. Every upstream sync rebuilds them.
- System and distro LLVM installs are never used as an oracle in scripts or CI.

## Consequences

- An upstream behaviour change appears as a test failure in the same sync that
  brings it, and becomes a backlog item (UPSTREAM-SYNC.md).
- The oracle build costs about 5 minutes on 48 cores for `oracle-assert`, and
  needs CMake 3.31 or newer (`cargo xtask oracle` uses `build/tools-venv` when
  the system CMake is too old).

## Alternatives considered

- Pinning a released LLVM as oracle: rejected because the tree would drift away
  from it, and rustc follows newer LLVM.
