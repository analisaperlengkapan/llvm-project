# 0010: How far llvm-rs may diverge from C++ LLVM, and the evidence each kind of divergence needs

- Status: Accepted
- Date: 2026-12-09

## Context

ADR-0001 fixes a contract on observable surfaces: textual IR, bitcode,
objects, DWARF, tool flags and the diagnostics lit checks. AGENTS.md says
not to transliterate C++. Neither says how far the Rust code may depart from
the C++ code, or what proof a departure needs. On 2026-12-09 the owner asked:

- whether the port may be restructured, simplified or extended to suit Rust;
- how to make sure this costs nothing in speed, correctness, security,
  backend viability or code quality.

Four cases from PR #5 (M1) show where the risks are. Cases 2 to 4 passed
every lit test; review found them:

1. **Free restructuring worked.** Debug-field diagnostics use two span stacks
   instead of LLParser's location variables. lit checks every position, so
   the new structure was safe to adopt.
2. **A simplification lost a rule.** The constant fold of two bitcasts
   compared store sizes instead of following `isEliminableCastPair`. It
   produced casts that castIsValid rejects.
3. **A behaviour divergence went unnoticed for a long time.** The text parser
   upgraded the data layout, which LLParser does not do. That changed what
   llvm-as verifies and the bytes it writes. No lit test looks at either.
4. **Matching C++ was impossible.** On
   `bitcast (b64 bitcast (ptr @g to b64) to <2 x ptr>)`, LLVM folds into an
   invalid cast and fails an assertion in `ConstantExpr::getCast`.

M0 also found an assertion failure in the C++ verifier
(`tests/corpus/debug_composite.ll`).

## Decision

Every change to llvm-rs is in one of three classes, and each class needs the
evidence listed for it. When a change touches more than one class, it needs
the evidence of each.

### Class 1: internal structure (free)

Covers data structures, ownership, crate APIs, error plumbing, parallelism,
and algorithms that compute the same function as the C++ code (same input,
same observable output). Rust idioms are preferred (ADR-0002):
- arenas and ids;
- exhaustive `match` over enums;
- newtype ids;
- `Result` instead of `report_fatal_error`;
- per-function parallelism with deterministic output.

Evidence: the R2 gate (`cargo xtask ci`, differential, lit ratchet,
determinism, perf guard, unsafe ratchet), plus a unit test for every C++ rule
the new code implements.

Simplifying is class 1 only if no rule is lost. Before merging or dropping a
C++ special case:
- find why it exists: a lit test, the upstream commit (blame on GitHub, since
  the local clone is shallow), or LangRef;
- keep a test for it.

Inputs are untrusted, and Rust does not prevent these bugs:
- unbounded recursion;
- integer overflow in release builds (it wraps);
- quadratic algorithms on input-controlled sizes.

Code that reads input must bound recursion, use checked arithmetic on sizes,
and have a fuzz target (R7).

### Class 2: output that differs by design

Covers heuristics whose output LLVM does not specify:
- optimisation decisions and cost models;
- instruction selection, register allocation and scheduling;
- code layout.

The output may differ from LLVM as long as semantics are preserved.

Evidence, in addition to class 1:
- **IR transforms:** Alive2 on the inputs of the matching `llvm/test/Transforms`
  tests and on fuzzed IR (TESTING.md, layer 5). A reported miscompile blocks
  the pass.
- **Code generation:** execution tests with matching results: csmith and
  yarpgen programs, llvm-test-suite, rustc's test suites (TESTING.md, layers
  4 and 6).
- **Quality:** the ADR-0007 gates for compile time, generated-code speed and
  code size, measured by the BENCHMARKING.md protocol.
- **Algorithm:** start from LLVM's algorithm. A different one needs its own
  ADR with those measurements.

A lit test that checks exact class 2 output may fail by design. The test is
listed in the ledger notes with the ADR that allows the difference, but only
after the Alive2 or execution evidence for the same code passes.

### Class 3: observable contract (no divergence, with three exceptions)

Text, bitcode, objects, DWARF, tool flags and diagnostics match LLVM at the
same revision (ADR-0003). In particular, none of these is allowed:
- better diagnostic text;
- equivalent but different formatting;
- accepting input that C++ rejects, even if harmless;
- rejecting input that C++ accepts.

The only exceptions are inputs on which matching C++ is impossible or harmful:

1. C++ crashes, fails an assertion, or has undefined behaviour.
2. C++ produces output that its own verifier or reader rejects.
3. C++ uses unbounded resources on adversarial input. Rust must bound them
   (R7), and should give LLVM's diagnostic where one exists.

Every exception has an entry in `docs/rust-native/divergences.md`. An entry
records:
- the input;
- what C++ does, and at which oracle revision;
- what Rust does;
- why;
- the upstream report, or "not reported".

It also has a test whose source mentions the entry's id (`divergence D-NNNN`).
`utils/rust-native/audit_tree.py` checks the link in both directions:
- every id cited in `llvm-rs/` (Rust sources and `.ll` test files) has an
  entry;
- every open entry is cited by at least one Rust test: a `.rs` file under
  `tests/`, or the body of an inline `#[cfg(test)] mod`.

Citations in implementation code or in `.ll` fixtures do not count. The
differential suite fails before it runs Rust on a fixture the oracle rejects, so
a fixture cannot test a case where C++ crashes. The `rn-upstream-sync` skill re-runs each entry's reproduction against
the new oracle. When C++ behaviour changes, Rust follows it and the entry is
closed.

## Consequences

- Most porting work is class 1 and proceeds at the speed of the R2 gate.
  Class 2 is slower by design, because each heuristic needs semantic and
  performance evidence. Class 3 exceptions should stay rare and visible.
- Reviews classify every behaviour change. `rn-parity-reviewer` reports a
  class 3 change without a registry entry as a mismatch.
- A divergence found in review that no test covered gets a test, a
  differential corpus file, or both, at the layer that would have caught it.
  For example, bitcode bytes are checked by the differential corpus, not by
  lit.
- Class 1 and class 2 code cannot take upstream patches by cherry-picking.
  Their intent is ported through `cargo xtask upstream-delta` and the port
  map, as before.

## Alternatives considered

- **Transliterate the C++ code.** Rejected:
  - it keeps pointer graphs and intrusive lists, which gives up the memory
    and speed design of ADR-0002;
  - it is not bug-for-bug compatible either, because the two languages
    differ on overflow, aliasing and destruction order.
- **Diverge freely and judge only by lit.** Rejected: lit covers what LLVM
  chose to test. Cases 2 to 4 above passed every lit test.
- **Bug-for-bug compatibility, crashes included.** Rejected: a crash is a
  bug (R7), and undefined behaviour cannot be reproduced.
