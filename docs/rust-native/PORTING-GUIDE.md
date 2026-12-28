# Porting guide: one component, start to finish

The `rn-port` skill follows this procedure. Humans should too.

## 0. Pick the work

- Take it from the current milestone in `ROADMAP.md` or from
  `status/upstream-backlog.md`. Nothing from a later milestone.
- Find or create the component's entry in `port-map.toml`.

## 1. Read before writing

1. The specification: `llvm/docs/LangRef.md`, `BitCodeFormat.md`, the target
   manuals, or the relevant `llvm/docs/*.md`.
2. The C++ implementation listed under `cpp` in the port map, including the
   header comments. Note invariants, error messages and edge cases.
3. The tests listed under `tests`. They define observable behaviour: output
   format, diagnostics, flags.
4. The ledger entries for those tests (`status/lit-ledger.json`).
5. Earlier decisions: `adr/`, `notes/m1-performance-playbook.md`.

## 2. Design the Rust version

- Use the data model in `ARCHITECTURE.md`: ids, arenas, interned types. Do not
  copy class hierarchies, intrusive lists or virtual dispatch. Use enums and
  tables.
- Decide what is computed on demand (use lists, analyses) and what is stored.
- If the design departs from an ADR, write a new ADR first.
- Classify the change by ADR-0010 and plan its evidence:
  - class 1: internal structure;
  - class 2: output that differs by design;
  - class 3: observable behaviour.
- Before merging or dropping a C++ special case, find why it exists (a lit
  test, the upstream commit, LangRef) and keep a test for it. Simplifying
  must not lose a rule.
- If C++ crashes or produces invalid output on an input, do not copy it. Add
  an entry to `divergences.md` and cite it from a test
  (`divergence D-NNNN`).

## 3. Implement in small, verified steps

For each step:

1. Write a failing test: a unit test, a corpus file, or a lit test that the
   ledger shows failing.
2. Implement.
3. Run `cargo xtask ci`, `cargo xtask diff`, `cargo xtask lit --check` and
   `cargo xtask sweep --check`.
4. When a check says that its ledger is out of date, because tests newly pass
   or files got better, run it with `--update`, which moves the ratchet up. CI
   fails on an improvement that is not recorded.
5. Commit: `llvm-rs(<crate>): <what changed>`.

Match LLVM's diagnostics where lit checks them (`CHECK: error: ...`). If an
output difference is intended (for example a better error message), lit will
fail: keep LLVM's text.

## 4. Performance

Only after correctness: run `cargo xtask bench` (`BENCHMARKING.md`), profile
with `perf record` (`rn-perf-analyst`), change one thing at a time, and keep a
change only if it holds correctness and improves the measured component. Put
the numbers in the commit message.

## 5. Review and close

- Ask `rn-parity-reviewer` to review the diff against the C++ code and tests.
- If any `unsafe` was proposed, ask `rn-unsafe-auditor`. It needs an ADR anyway.
- Update `port-map.toml`: `status`, `rust` paths, `synced_upstream`.
- Regenerate status files.

## Definition of done for a component

- Port map entry complete and `synced_upstream` current.
- In-scope lit tests pass or are documented XFAILs with reasons.
- Differential corpus covers the feature, in both directions.
- Fuzz target exists for any new input format.
- No performance regression; numbers recorded.
- Deterministic output (1 vs N threads).
