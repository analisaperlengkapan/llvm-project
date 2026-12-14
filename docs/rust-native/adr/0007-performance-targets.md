# 0007: Performance targets per optimisation level

- Status: Accepted
- Date: 2026-12-08

## Context

The owner's goal: compile speed and memory first (`opt-level=0`), and code
generated at the highest levels that is never slower than LLVM. The first
proposal also asked for programs that run 2x faster and use 2x less memory
than LLVM's. Two corrections apply:

- **Generated-code speed:** mature optimising compilers differ by a few
  percent on most code. A 2x gain over LLVM -O3 is not a realistic gate;
  large gains appear only on narrow cases where LLVM misses an optimisation.
- **Program memory** is set by the program, not by the compiler (apart from
  stack frame size). It is not a compiler target.

The 2x goal stays for the compiler's own time and memory, where the design
(ADR-0002) gives a structural advantage.

## Decision

Gates ("gate", mandatory for the milestone exit) and targets ("target",
north star) relative to C++ LLVM at the same revision (ADR-0003), measured
by the BENCHMARKING.md protocol:

| Level | Backend compile time | Peak compiler RSS | Generated-code speed | Code size |
| --- | --- | --- | --- | --- |
| O0 | gate ≥2.0x faster (Cranelift reported) | gate ≤0.5x | correct; reported only | reported |
| O1, O2 | gate ≥1.5x, target 2x | gate ≤0.5x | gate geomean ≥1.00x, no benchmark below 0.95x | ≤1.05x |
| O3 | gate ≥1.3x, target 2x | gate ≤0.6x, target 0.5x | gate geomean ≥1.00x; stretch: faster on a subset | ≤1.05x |
| Os, Oz | ≥1.5x | ≤0.5x | ≥0.95x | gate ≤1.00x |

Tool-level gates (M1): `llvm-as`/`llvm-dis` equivalents at ≥2.0x wall and
≤0.5x peak RSS on the bench corpus.

Starting point (M0, `status/perf-baseline.json`): assemble 2.15x and 0.56x RSS,
disassemble 1.93x and 0.67x RSS. Neither RSS figure meets the gate yet, and
the Rust tools implement fewer features (lit pass rate 33.7%).

## Consequences

- Each PR runs the smoke benchmark (BENCHMARKING.md, perf guard).
- A milestone cannot close on correctness alone.
- If O0 cannot reach 1.5x after profiling (M4), the project re-scopes
  (ROADMAP kill criteria).

## Amendment (2026-12-12): gates are floors

The owner asked that llvm-rs lead C++ LLVM by as wide a margin as it can,
not stop at the gates: at `opt-level=0` on compile time and memory, and at
the highest levels on the speed of the code it generates.

- The gates above stay as they are, and stay the minimum for a milestone
  exit. They are not a stopping point: while profiles show headroom, work
  on the priority of this ADR continues after a gate passes.
- Each performance report gives the margin against C++ and against the
  gate, and names the next measured lever (`rn-bench`, `rn-perf-analyst`).
- Generated code: the Context still holds, so there is no blanket 2x
  promise. The direction is never slower than LLVM, and faster wherever
  LLVM leaves performance on the table. Each such gain is an output that
  differs by design, so it needs the evidence ADR-0010 sets (Alive2,
  execution, performance), and reports count the benchmarks where llvm-rs
  is faster.
- No margin is bought with correctness, with `unsafe` outside the ADR
  process, or with a measurement that flatters: compare only with the
  same-revision oracle (ADR-0003), and say what the corpus does not cover.

## Alternatives considered

- One 2x target for everything: rejected (see Context).
- Correctness only, performance later: rejected; the architecture must prove
  the performance case early (M1, M4).
