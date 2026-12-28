---
name: rn-port
description: Port one LLVM component (or one upstream backlog item) to llvm-rs on the rust-native branch, following PORTING-GUIDE.md with the oracle, lit ledger and differential gates. Use when asked to port, implement, or fix parity for an LLVM feature in llvm-rs.
---

# Port an LLVM component to llvm-rs

Follow `docs/rust-native/PORTING-GUIDE.md`. This is the checklist version.

## 1. Scope
- Confirm the work belongs to the current milestone in
  `docs/rust-native/ROADMAP.md` or to `docs/rust-native/status/upstream-backlog.md`.
  If it belongs to a later milestone, stop and say so.
- Open the component in `docs/rust-native/port-map.toml`. Create the entry if
  it is missing (rule R3).

## 2. Read (do not skip)
- Spec: `llvm/docs/LangRef.md` or `BitCodeFormat.md` or the relevant doc.
- C++: every path under `cpp`. Note invariants, error texts and edge cases.
- Tests: the directories under `tests`. Read the `RUN:` and `CHECK:` lines of
  the failing ones in `status/lit-ledger.json`.
- Earlier reasoning: `docs/rust-native/adr/`, `notes/m1-performance-playbook.md`,
  and `git log -- <rust path>`.
- Linear time: `notes/linear-time.md`, the ten patterns M1 got wrong.

## 3. Loop, one small step at a time
1. Make a test fail first (unit test, `llvm-rs/tests/corpus/` file, or a ledger
   test).
2. Implement it in the Rust data model (ids and arenas, no transliterated C++).
3. Run:
   ```sh
   cd llvm-rs && cargo xtask ci && cargo xtask diff && cargo xtask lit --check && cargo xtask sweep --check
   ```
4. If tests newly pass or files got better: `cargo xtask lit --update`,
   `cargo xtask sweep --update`. CI fails on an improvement that is not recorded.
   For a construct the tool loops over (records, blocks, attributes, kinds,
   operands), add a shape to `utils/rust-native/rn_scale.py`, many small and
   a few large, and run `cargo xtask scale --check --shape <name>`.
5. Commit: `llvm-rs(<crate>): <change>`, with numbers for any performance claim.

Never edit oracle paths (R1); the hook blocks it. If C++ behaviour looks like a
bug, write it down for upstream and match the oracle anyway, unless an ADR
decides otherwise.

## 4. Close
- Ask the `rn-parity-reviewer` subagent to review the diff.
- Update the port-map entry: `status`, `rust`, `synced_upstream`.
- Report: tests newly passing, the ledger delta, and any perf change, quoting
  the generated status files only (R4).
