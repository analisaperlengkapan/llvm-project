@AGENTS.md

## Claude Code specifics

- Hooks in `.claude/settings.json` block edits to oracle paths (R1) and run
  `rustfmt` on edited Rust files. If a hook blocks you, do not work around it:
  the change belongs in `llvm-rs/`, `docs/rust-native/` or `utils/rust-native/`.
- Use the project skills instead of improvising a procedure:
  `rn-port` (port a component), `rn-verify` (run the full gate),
  `rn-bench` (performance protocol), `rn-upstream-sync` (merge upstream and
  update the backlog), `rn-lit-triage` (classify lit failures).
- Use the project subagents for independent review before a commit:
  `rn-parity-reviewer` (semantics against C++ and tests),
  `rn-unsafe-auditor`, `rn-perf-analyst`, `rn-upstream-scout`.
- Long builds (`cargo xtask oracle`) belong in the background; do not poll them.
