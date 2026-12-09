# M0 re-baseline (2026-12-08)

A one-off record of what happened when the oracle changed from prebuilt
LLVM 19.1.7 / 23.1.8 releases (Track B) to the in-tree build at the upstream
base `334b050eeef1a1c15e4dca6e111d042ae339c195` (LLVM 24.0.0git, ADR-0003).
Inputs: `llvm-rs` at the import commit, after clippy fixes that leave behaviour
unchanged (651 unit and integration tests pass).

## Differential corpus (`cargo xtask diff`)

`tests/differential.sh` against `build/oracle-assert/bin`:
`PASS=38 FAIL=149` (Track B recorded 161/161 against LLVM 23.1.8).

| Cause | Failures | Backlog item (M1) |
| --- | ---: | --- |
| Upstream writes `!guid` metadata on every global value; the diff is `!guid` only | 109 | port AssignGUID behaviour into the writer and IR model (M1 found the real cause: see below) |
| Other diffs, mostly debug-info and metadata numbering (partly shifted by `!guid` nodes) | 28 | re-check after `!guid`; then triage |
| Fixtures the in-tree C++ verifier now rejects | 11 | update fixtures and port the verifier rules |
| Writer case without a diff body | 1 | triage |

Correction (M1, 2026-12-09): the C++ writer does not put `!guid` on globals.
It writes a `MODULE_CODE_GUIDLIST` record in every module, and the C++ reader
treats bitcode without that record as legacy and attaches `!guid` to every
definition. The Rust writer wrote no record, so the oracle's `llvm-dis`
added `!guid` when it read Rust output.

New verifier rules seen in the rejected fixtures:

- `captures(ret: ...)` requires a pointer return type;
- `va_arg` with an aggregate type is not supported;
- alias-scope domains: the second operand must be an `i1` constant.

`tests/corpus/debug_composite.ll` makes the C++ `llvm-as` (assertions on)
fail an assertion in `cast_if_present<DINode>` (`Casting.h:686`). It may be
an upstream bug: reduce it and report it upstream (M1 backlog).

## lit ledger (`cargo xtask lit`)

Unmodified `llvm/test/{Assembler,Bitcode,Verifier}` with `llvm-as` and `llvm-dis`
swapped for the Rust tools (`status/lit-ledger.json`):

| Scope | Tests | Passing (PASS + XFAIL) |
| --- | ---: | ---: |
| All tests in the three suites | 1345 | 569 |
| Tests whose RUN lines invoke `llvm-as` or `llvm-dis` | 1161 | 391 (33.7%) |

Control run with the C++ tools mapped onto themselves: 1309 PASS,
35 UNSUPPORTED, 1 XFAIL, 0 FAIL. The harness itself causes no failures.

Two tests (`Assembler/multi-mod-disassemble.ll`,
`Assembler/multi-summary-disassemble.ll`) first showed as false passes: the Rust
`llvm-dis` does not write per-module outputs (`%t.0`, `%t.1`), and stale files
from the C++ control run satisfied the checks. The overlay now uses a private,
emptied exec root.

## Performance (`cargo xtask bench`)

Same-revision static C++ oracle (`build/oracle-perf`), 11 runs, 3 warmups,
`taskset -c 0`, 1,308,925-byte generated mixed corpus (`status/perf-baseline.json`):

| Operation | C++ median | Rust median | Speedup | C++ RSS | Rust RSS | RSS ratio |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| assemble | 76.1 ms | 35.5 ms | 2.15x | 17.8 MiB | 10.0 MiB | 0.56x |
| disassemble (C++ bitcode) | 49.7 ms | 25.8 ms | 1.93x | 14.6 MiB | 9.8 MiB | 0.67x |

Track B reported 3.3–3.7x against the distro LLVM 23 tools, which load the
148 MiB `libLLVM.so`, and its RSS column had a floor of about 14.6 MiB from
the Python parent process. ADR-0007's M1 gate (≥2.0x, ≤0.5x RSS) is not met
yet, and the Rust tools still implement fewer features (lit 33.7%).
