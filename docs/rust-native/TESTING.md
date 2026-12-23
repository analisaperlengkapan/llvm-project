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
Every check must pass: `oracle-gates` fails on any difference. A fixture
that the oracle crashes on, or rejects only because the C++ tool has a bug,
is changed to input that both tool chains accept. The Rust behaviour on the
original input is then recorded in `divergences.md` and kept by a Rust test.
Later milestones compare objects with `llvm-readobj --all` and
`llvm-objdump -d`, and assembly with `llvm-mc`.

### Every IR file in `llvm/test` (the sweep)

```sh
cargo xtask sweep                        # counts, compared with C++
cargo xtask sweep --check                # fail when a file got worse
cargo xtask sweep --update               # after an improvement: record it
cargo xtask sweep --show rejects         # group the files of a state by cause
cargo xtask sweep Transforms/InstCombine # part of the tree
```

lit covers the suites whose tools exist in Rust. The other suites test
passes and code generators, but their inputs are IR of every front end and
target: about 49,000 files. `utils/rust-native/rn_sweep.py` gives each one to
C++ `llvm-as | llvm-dis` and to the same steps in llvm-rs, and compares
whether it is accepted, the messages, and the printed module. The file states
are explained at the top of the script.

- llvm-rs takes all files in a few processes (`llvm-rust-sweep`), so the Rust
  side takes about half a minute on 48 cores. The C++ results depend only on
  the oracle and the file, and are kept in `build/sweep`.
- The ledger `status/ir-sweep.txt` lists every file that is not the same, one
  per line. It is a ratchet: a file whose state gets worse fails the check.
  A file that is not in the ledger was the same, or is new after an upstream
  sync; only the first fails.
- Work down the ledger with `--show`: one cause often covers hundreds of
  files.

## 4. Fuzzing (from M1)

```sh
cargo xtask fuzz all --seconds 300 --jobs 16 --keep-going   # every target, every crash
cargo xtask fuzz assemble --minimize build/fuzz/artifacts/assemble/crash-...
```

`llvm-rs/fuzz/` is a cargo-fuzz project. It is its own workspace, built with
the nightly pinned in its `rust-toolchain.toml` (rule R6 allows this). The
targets are thin wrappers around `llvm_rust_tools::fuzz`:

| Target | Code path | A finding is |
| --- | --- | --- |
| `assemble` | llvm-as: parse, verify, print | a panic, hang (>10 s) or >2 GB |
| `disassemble` | llvm-dis: read bitcode, verify, print | the same |
| `roundtrip` | modules that verify: print → parse → print gives the same text; a second bitcode write/read cycle changes nothing | the same, or a difference |

Details:
- **Seeds:** the `.ll` and `.bc` files of `llvm/test/{Assembler,Bitcode,
  Verifier,Feature}` and `tests/corpus`, plus `fuzz/regressions/<target>/`.
- **Output:** the corpus grows in `build/fuzz/corpus`. Each campaign writes
  its findings to a directory of its own,
  `build/fuzz/artifacts/<target>/<time>-<pid>/`. libFuzzer names an input
  after its hash, and with `--keep-going` it exits with its last child's
  status. A crash that an earlier campaign already found would otherwise
  overwrite the old file and go uncounted.
- **No sanitizer:** the core forbids `unsafe`, so the targets build without
  one (`-s none`). They keep debug assertions and overflow checks, so integer
  overflow is a finding too. Without a sanitizer, a stack overflow kills
  the process before libFuzzer can save the input. Fork mode still counts
  it (`oom/timeout/crash: A/B/C`), and xtask fails a campaign whose last
  count is not zero, whether or not an input was saved.

`rn-fuzz.yml` runs every target:
- daily for 15 minutes each, with the corpus cached across runs;
- for 2 minutes on pull requests that touch the crates.

A finding in `assemble` or `disassemble` fails the run. `roundtrip` still
fails on the known gaps below, so its findings are uploaded without failing
the run until that backlog is empty. Every run uploads its findings.

Every crash becomes a test (rule R7):
1. minimize the input, or reduce it by hand to a readable one;
2. fix the bug. Compare with the oracle first: Rust follows C++ wherever C++
   is defined. Where C++ also crashes, asserts or exhausts memory, the fix is
   a divergence with an entry in `divergences.md` (ADR-0010);
3. add the input to `fuzz/regressions/<target>/`. `cargo test` replays those
   inputs with the stable toolchain (`crates/tools/tests/fuzz_regressions.rs`);
4. assert what Rust does on it in a Rust test (`fuzz/regressions/README.md`
   says where). The replay alone only proves the absence of a panic.

Known `roundtrip` gaps, found by the first campaign and not fixed yet:
- the bitcode writer and reader disagree on attribute encodings: enum
  attribute codes the reader does not know, parameter attributes, integer
  attributes, `denormal_fpenv` modes, `nofpclass` names;
- the bitcode writer rejects metadata strings in some operand positions,
  and some function constants;
- printing a parsed module and parsing it again changes the text;
- a second bitcode write/read cycle changes the module;
- a few printed modules do not parse again (forward references to functions,
  alignments that are not a power of two).

The M1 exit gate asks for 24 hours without a finding.

Still to come:
- differential fuzzing: generated IR (`llvm-stress` from the oracle, mutated
  corpus) through both implementations, comparing results;
- execution fuzzing for codegen (M4+): csmith and yarpgen programs compiled by
  both back ends and executed; outputs must match.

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
| `status/perf-baseline.{json,md}` | `cargo xtask bench --update` |
| `status/m0-rebaseline.md` | M0 record of the differential and lit re-baseline |
| `status/upstream-backlog.md` | `cargo xtask upstream-delta --write` |
