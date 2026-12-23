---
name: rn-bench
description: Measure llvm-rs performance against the same-revision C++ oracle with the BENCHMARKING.md protocol (ADR-0011: equal output first, instructions, heap, exact peak RSS, wall time with an interval) and report it honestly. Use for any speed or memory claim, performance investigation, or before/after comparison.
---

# Benchmark llvm-rs

Read `docs/rust-native/BENCHMARKING.md` first. Rules:

- Compare only with `build/oracle-perf` (same upstream commit, Release, no
  assertions, static). Never with a system or distro LLVM.
- The machine must be quiet: no oracle build or test run in parallel.
- Keep compiler speed and generated-code speed apart (ADR-0007).
- A build or link option goes to both sides or to neither. Measure C++ with
  it before proposing it: one that helps every program is not a gain of ours.

## Before/after for one change

```sh
cd llvm-rs
cargo xtask perf-guard <before> --report ../build/guard   # instructions, heap, RSS
cargo xtask bench --revision <before>                     # wall time, both against C++
```

Commit first: `<before>` is a revision, and both sides are built with the
working tree's `dist` profile and layout step. Instructions, peak heap and peak RSS repeat, so
a difference is a difference; the guard says INVALID when they do not. For
wall time report the 95% interval of the speedup, and the verdict as printed:
NO VERDICT means the machine was not quiet, not that nothing changed.

Never quote `/usr/bin/time %M`: the kernel rounds it, by 384 KiB on the
development host. `rn_measure.peak_rss_kib` counts the pages.

## Report the margin

ADR-0007's gates are floors (amendment of 2026-12-12). Every report states:

- the ratio against C++ and against the gate, for time and peak RSS;
- what the inputs do not cover (`bench-inputs/manifest.json` names them), and
  a realistic input when the change touches that part;
- the next lever the profile shows, with its expected gain. A met gate is
  not a reason to stop.

## Recording

Only after a deliberate, reviewed improvement:

```sh
cargo xtask bench --update     # rewrites docs/rust-native/status/perf-baseline.{json,md}
```

It refuses a run that ADR-0011 does not allow to be quoted.

Put the numbers in the commit message (rule R8).

## Profiling

Use `perf record -g` on the release binary with debug info (the `release`
profile keeps `debug = 1`), or hand off to the `rn-perf-analyst` subagent.
Change one thing at a time, keep a change only if correctness gates still pass,
and add the lesson to `docs/rust-native/notes/m1-performance-playbook.md` if it
generalises.
