# Observable divergences from C++ LLVM

The only places where llvm-rs deliberately behaves differently from C++ LLVM
at the same revision. ADR-0010 allows such a divergence only on input where
C++ does one of these:

- crashes, fails an assertion, or has undefined behaviour;
- produces output its own verifier or reader rejects;
- uses unbounded resources.

Every other difference is a bug.

Each open entry is cited, as `divergence D-NNNN`, by at least one Rust test
in `llvm-rs/` that asserts what Rust does on the input. A Rust test is one of
these:
- a `.rs` file under a `tests/` directory;
- the body of the inline `#[cfg(test)] mod` of a Rust source.

Two kinds of citation do not count as evidence:
- citations in implementation code, and in `.ll` fixtures, whose ids are
  still checked. The differential suite runs Rust only on fixtures that the
  oracle accepts, so a reproduction of an oracle crash there would never
  test Rust;
- fuzz regressions, which only check that nothing panics.

`utils/rust-native/audit_tree.py` checks both directions: every cited id has
an entry, and every open entry has a Rust test citation.
At every upstream sync, `rn-upstream-sync` re-runs the reproductions against
the new oracle. Once C++ behaves correctly, llvm-rs follows it and the entry
moves to "Closed".

Entry format: a `## D-NNNN: title` heading, then input, C++ (with the oracle
revision), Rust, reason, and upstream report. A closed entry moves under
`## Closed` with a `### D-NNNN: title` heading. Its citations may stay, and it
needs no test.

## D-0001: bitcast pair folded through a byte into a pointer vector

- **Input:** `llvm-as` on
  ```llvm
  @g = global i32 0
  @x = global <2 x ptr> bitcast (b64 bitcast (ptr @g to b64) to <2 x ptr>)
  ```
- **C++** (oracle at upstream 4dd1446f1649, assertions on): case 18 of
  `CastInst::isEliminableCastPair` allows folding the pair into
  `bitcast (ptr @g to <2 x ptr>)`. `CastInst::castIsValid` rejects that
  cast, so `ConstantExpr::getCast` fails the assertion `Invalid constantexpr
  cast!`. Without assertions, it builds an invalid constant expression.
- **Rust:** keeps the pair (`Module::fold_const_expr` checks
  `cast_is_valid` before folding). The verifier then reports
  `Invalid bitcast` (64 bits to 128), which is what LLVM would report without
  the fold. A one-lane `<1 x ptr>` still folds, as in C++.
- **Reason:** ADR-0010 exceptions 1 and 2.
- **Upstream:** not reported yet.

## Closed

None yet.
