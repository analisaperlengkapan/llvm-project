# AGENTS.md: `rust-native` branch

This branch ports LLVM, step by step, to a pure-Rust implementation (`llvm-rs/`)
that will become a codegen backend for rustc. C++ LLVM stays in the tree as the
**oracle**: the reference implementation, test suite and specification. This
file is for every agent (Claude Code, Codex, OpenHands, ...) and every human.
Keep it short: details live in `docs/rust-native/`.

## Mission and scope

- Goal: a Rust-native LLVM core that rustc can use. Priority order (ADR-0007):
  compile speed and memory at `opt-level=0` first, then O1–O3 with generated
  code at least as fast as LLVM. The ADR-0007 gates are floors, not goals:
  lead LLVM by as wide a margin as measurements allow.
- First target: x86-64 ELF only, until milestone M5 (`docs/rust-native/ROADMAP.md`).
- Out of scope until their milestone: other targets, LTO, sanitizers, lld,
  compiler-rt, libunwind, libc, LLVM-C.

## Rules (enforced by CI and hooks; agent instructions alone do not count)

- **R1: Oracle paths are read-only.** Everything listed in
  `utils/rust-native/oracle-paths.txt` (`llvm/`, `lld/`, `compiler-rt/`, ...)
  stays byte-identical to the last merged `main`. Only
  `utils/rust-native/sync-upstream.sh` changes them. Never edit C++ LLVM here.
- **R2: Every change passes the gate**: `cargo xtask ci` (fmt, clippy
  `-D warnings`, tests), the differential check, the lit ledger ratchet (no test
  that passed may fail), the IR sweep (no IR file in `llvm/test` may get
  worse; both ledgers must record every improvement), fuzzing (no finding in
  any target), determinism (same output twice, 1 vs N threads), the perf guard
  (ADR-0011: no regression over 1% in instructions or
  heap, 3% in peak RSS on the rustc input), the scaling probe (no tool grows
  faster than its input), and the unsafe ratchet (`unsafe_code`
  is forbidden; exceptions need an ADR). Changes reach `rust-native` only
  through pull requests from `rn/*` branches, merged once `gate`,
  `oracle-gates` and `fuzz` pass (repository ruleset,
  `utils/rust-native/rulesets/`).
- **R3: Every ported component has an entry** in `docs/rust-native/port-map.toml`
  (C++ paths, test dirs, last synced upstream commit).
- **R4: No hand-written parity or performance claims.** Quote only generated
  files in `docs/rust-native/status/`.
- **R5: No external crates in the core.** Exceptions need an ADR, vendoring and
  review. Dev-only tools (fuzzing, property tests) are allowed in `dev-dependencies`.
- **R6: Stable Rust 1.100.0** (`llvm-rs/rust-toolchain.toml`) for the core.
  Nightly only in `llvm-rs/rustc-backend/` and `llvm-rs/fuzz/`.
- **R7: Panics are bugs.** Recoverable errors use `Result`. Every parser or
  reader has a fuzz target, and every crash found becomes a corpus test.
- **R8: Commits** are titled `llvm-rs(<crate>): <summary>` (or
  `rust-native: ...` for infrastructure), contain one logical change, and
  include numbers for any performance claim.

## Design rules

- Do not transliterate C++. Use arenas and dense `u32` indices, not pointers and
  intrusive lists. See `docs/rust-native/ARCHITECTURE.md`.
- Match LLVM observable behaviour: text IR, bitcode, objects, DWARF, tool
  flags and diagnostics that lit tests check. `llvm/docs/LangRef.md` is the spec.
- ADR-0010 sets how far a change may diverge and the evidence it needs:
  internal structure is free; output that differs by design (heuristics)
  needs Alive2, execution and performance evidence; observable behaviour
  differs only where C++ crashes or emits invalid output, with an entry in
  `docs/rust-native/divergences.md`.
- Optimise only after measuring (`docs/rust-native/BENCHMARKING.md`), and keep
  every optimisation behind the correctness gate.
- Keep every tool linear in its input: no search, copy, rebuild or clear per
  element over something that grows, and no recursion on input depth. A
  construct a tool loops over gets an `rn_scale.py` shape. Patterns and fixes:
  `docs/rust-native/notes/linear-time.md`.
- Do not start a milestone before the previous one's exit gate passes.

## Layout

```
llvm/ lld/ compiler-rt/ libunwind/ libc/ cmake/ runtimes/ third-party/   oracle (R1)
llvm-rs/            Cargo workspace (crates/, tests/, xtask/)
docs/rust-native/   roadmap, architecture, ADRs, port map, generated status
utils/rust-native/  audit, lit overlay, benchmarks, upstream sync
.claude/            Claude Code hooks, skills and subagents
```

## Commands

```sh
<!-- BEGIN GENERATED: agents-commands -->
cd llvm-rs && cargo xtask ci                         # fmt, clippy, tests, docs, manifests, policy
python3 utils/rust-native/audit_tree.py              # layout and R1 tree audit
cargo xtask oracle                                   # build the C++ oracle (once per sync)
cargo xtask diff                                     # differential corpus vs oracle
cargo xtask lit --check                              # llvm/test ledger ratchet
cargo xtask sweep --check                            # every IR file in llvm/test vs C++, ratchet
cargo xtask perf-guard <base-rev>                    # perf guard (ADR-0011): instructions and heap 1%, RSS 3%
cargo xtask scale --check                            # every tool linear: N vs 8N per construct
cargo xtask dist                                     # the tools as they ship (dist profile + layout)
cargo xtask bench                                    # wall time + RSS vs same-revision C++
cargo xtask upstream-delta                           # upstream changes to port
cargo xtask progress                                 # the open milestone's exit gate, condition by condition
cargo xtask docs --check                             # generated documents, links, manifests and branch scope
python3 utils/rust-native/gen_intrinsics.py --check  # intrinsic table is current with the oracle
cargo xtask fuzz all --keep-going                    # fuzz targets (R7), nightly + cargo-fuzz
<!-- END GENERATED: agents-commands -->
```

Upstream's `.gitignore` (an oracle path, so unchanged) ignores `AGENTS.md`,
`/CLAUDE.md` and `.claude/` ("coding assistants' stuff"). On this branch they
are project files, tracked with `git add -f`. Once tracked, edits show up in
`git status`, but `git add <path>` still refuses them as ignored: stage them
with `git add -u` (edits) or `git add -f` (new files).

Build output goes to `build/` (git-ignored): `build/oracle-assert`,
`build/oracle-perf`, `build/llvm-rs-target`. Do not build all of LLVM for a
small Rust change: build the oracle once per upstream sync.

## Where to read next

| Need | Read |
| --- | --- |
| What to build next, gates | `docs/rust-native/ROADMAP.md` |
| How the Rust core is designed | `docs/rust-native/ARCHITECTURE.md`, `adr/` |
| How to port a component | `docs/rust-native/PORTING-GUIDE.md` |
| How correctness is proven | `docs/rust-native/TESTING.md` |
| How performance is measured | `docs/rust-native/BENCHMARKING.md` |
| Following upstream LLVM | `docs/rust-native/UPSTREAM-SYNC.md` |
| Current numbers | `docs/rust-native/status/` (generated) |
| Format details and M1 lessons | `docs/rust-native/notes/` |
