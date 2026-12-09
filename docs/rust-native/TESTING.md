# Testing: how correctness is proven

The C++ LLVM in this tree is the oracle. A Rust component is correct when it
behaves like the C++ component **at the same upstream commit** on the same
inputs. Correctness is shown in six layers, from cheapest to most expensive.

## 0. The oracle builds

```sh
cd llvm-rs
cargo xtask oracle          # configures and builds both, once per upstream sync
```

| Build | Configuration | Used for |
| --- | --- | --- |
| `build/oracle-assert` | Release, **assertions on**, X86 and AArch64, tests | correctness: lit, differential |
| `build/oracle-perf` | Release, assertions off, static | performance comparisons only |

Never use a system LLVM as the oracle (ADR-0003). In M0, the imported
differential corpus passed 161 of 161 against LLVM 23.1.8, but only 38 of 187
checks against the in-tree LLVM 24.0.0git: upstream had added a GUID list
record to bitcode (and attaches `!guid` metadata to every definition when
reading bitcode without one) and new verifier rules. A system oracle would
have hidden that drift.

The assertions build also finds bugs in C++ LLVM: in M0,
`tests/corpus/debug_composite.ll` triggered an assertion failure in
`cast_if_present<DINode>`. Report such cases upstream; do not paper over them.
Where llvm-rs must behave differently on such input, record it in
`divergences.md` (ADR-0010).

## 1. Unit and property tests

`cargo xtask ci`: `cargo fmt --check`, `cargo clippy -D warnings`,
`cargo test --workspace`. Every bug fix adds a test.

## 2. Unmodified `llvm/test` through the lit overlay (the ledger)

```sh
cargo xtask lit --check          # Assembler Bitcode Verifier by default
cargo xtask lit --update         # after an improvement: record the ratchet
python3 utils/rust-native/rn_lit.py --map llvm-mc=llvm-mc-rs MC/X86   # later milestones
```

`utils/rust-native/rn_lit.py` creates `build/lit-overlay/bin`, which links
every oracle tool and swaps the mapped ones (default `llvm-as`, `llvm-dis`)
for the Rust binaries. A generated site config points lit at that directory
and gives the run a private, emptied exec root. Without the private root, a
Rust tool that fails to write `%t` can reuse a file left by a C++ run and
turn a failure into a false PASS: M0 hit this twice.

The **ledger** `status/lit-ledger.json` records the result of every test and
whether it exercises a Rust tool. With `--check`, a test that passed in the
ledger and fails now is a regression and fails CI. The pass count only goes
up (ratchet). A test that cannot pass for a principled reason (for example it
checks a C++-only debug flag) is listed with a reason in the ledger notes
during triage (`rn-lit-triage` skill). From M6 on, this includes tests that
check exact output a heuristic produces differently by design (ADR-0010,
class 2), once Alive2 or execution evidence covers the same code.

Control run: mapping each tool to itself
(`--rust-bin build/oracle-assert/bin --map llvm-as=llvm-as ...`) must give
zero failures. This proves the harness is not the cause of failures.

## 3. Differential corpus

```sh
cargo xtask diff                 # tests/differential.sh against build/oracle-assert
```

Each `llvm-rs/tests/corpus/*.ll` and `*.bc` goes through both tool chains in
both directions (Rust writer → C++ reader, C++ writer → Rust reader) and the
outputs are compared after normalising `source_filename` and `ModuleID`.
Later milestones compare objects with `llvm-readobj --all` and
`llvm-objdump -d`, and assembly with `llvm-mc`.

## 4. Fuzzing (from M1)

`llvm-rs/fuzz/` (cargo-fuzz, nightly; rule R6 allows this) has:

- crash fuzzing: lexer, parser, bitcode reader, verifier, later the assembler
  parser and object readers;
- differential fuzzing: generated IR (`llvm-stress` from the oracle, mutated
  corpus) through both implementations, comparing results;
- execution fuzzing for codegen (M4+): csmith and yarpgen programs compiled by
  both back ends and executed; outputs must match.

Every crash becomes a corpus file and a test.

## 5. Translation validation for optimisations (from M6)

Every optimisation pass runs under Alive2 (`alive-tv src.ll tgt.ll`) on the
inputs of the matching `llvm/test/Transforms` tests and on fuzzed IR.
A reported miscompile blocks the pass.

## 6. End to end

- rustc-emitted bitcode (`--emit=llvm-bc`) for `core`, `alloc`, `std` and
  rustc `tests/ui`, compiled by `llc-rs`, linked and executed (M4);
- rustc's own test suites with `-Zcodegen-backend` (M5+);
- llvm-test-suite programs, compared at run time (M4+);
- bootstrap stage comparisons (M11).

## Generated status files

| File | Producer |
| --- | --- |
| `status/lit-ledger.json` | `cargo xtask lit --update` |
| `status/perf-baseline.json` | `cargo xtask bench --update` |
| `status/m0-rebaseline.md` | M0 record of the differential and lit re-baseline |
| `status/upstream-backlog.md` | `cargo xtask upstream-delta --write` |
