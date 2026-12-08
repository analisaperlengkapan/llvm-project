# 0002: IR memory model: arenas and dense ids

- Status: Accepted
- Date: 2026-12-08

## Context

LLVM's IR is a graph of heap objects with intrusive lists, eager use lists and
pointer identity. Translating it line by line into Rust needs `Rc<RefCell<_>>`
or raw pointers: slow, unsafe, or both. The compile-speed and memory goals
(ADR-0007) depend on a compact representation. Track B's M1 work already uses
arenas and dense ids, and measured about 2x faster and 0.56–0.67x peak RSS
against the same-revision C++ tools (`status/perf-baseline.json`).

## Decision

- Module-owned typed tables indexed by `u32` newtypes (`TypeId`, `ConstId`,
  `GlobalId`, `FuncId`, `BlockId`, `InstId`, `MetadataId`).
- Interned, uniqued types and constants: equality is id equality.
- Inline small operand arrays (four inline, measured in M1).
- Use lists and other derived data computed on demand as analyses, with
  invalidation through the pass manager, instead of being maintained on every
  mutation.
- Functions detachable for parallel processing. Interned module data is
  read-only while functions are processed, and new items are merged in a
  deterministic order.
- Interned names; borrowed source text while parsing.

## Consequences

- No raw pointers or `unsafe` are needed for the IR.
- Passes that rely on eager use lists in C++ need a different formulation, for
  example an explicit use-list analysis or a worklist with recomputation.
  This is a design task per pass, not a transliteration.
- Deleting values leaves holes; compaction happens at pass-manager boundaries.

## Alternatives considered

- `Rc<RefCell<>>` object graph: rejected (overhead, borrow panics at run time).
- Raw-pointer port of the C++ model: rejected (unsafe everywhere, no gain).
- Eager use lists: may be revisited per analysis, with measurements, through a
  new ADR.
