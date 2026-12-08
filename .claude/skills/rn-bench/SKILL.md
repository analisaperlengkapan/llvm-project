---
name: rn-bench
description: Measure llvm-rs performance against the same-revision C++ oracle with the BENCHMARKING.md protocol (pinned CPU, warmups, /usr/bin/time RSS, noise check) and report it honestly. Use for any speed or memory claim, performance investigation, or before/after comparison.
---

# Benchmark llvm-rs

Read `docs/rust-native/BENCHMARKING.md` first. Rules:

- Compare only with `build/oracle-perf` (same upstream commit, Release, no
  assertions, static). Never with a system or distro LLVM.
- The machine must be quiet: no oracle build or test run in parallel.
- Keep compiler speed and generated-code speed apart (ADR-0007).

## Before/after for one change

```sh
cd llvm-rs
git stash && cargo xtask bench > /tmp/before.txt; git stash pop
cargo xtask bench > /tmp/after.txt
```

Report median, min and max, and peak RSS for both, and the speedup. A
difference under 2% is noise unless it repeats in three runs. Discard
results flagged `NOISY`.

## Recording

Only after a deliberate, reviewed improvement:

```sh
cargo xtask bench --update     # rewrites docs/rust-native/status/perf-baseline.json
```

Put the numbers in the commit message (rule R8).

## Profiling

Use `perf record -g` on the release binary with debug info (the `release`
profile keeps `debug = 1`), or hand off to the `rn-perf-analyst` subagent.
Change one thing at a time, keep a change only if correctness gates still pass,
and add the lesson to `docs/rust-native/notes/m1-performance-playbook.md` if it
generalises.
