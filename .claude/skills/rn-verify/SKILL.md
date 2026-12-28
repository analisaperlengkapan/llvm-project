---
name: rn-verify
description: Run the full rust-native gate (rule R2) locally before a commit or PR - tree audit, fmt, clippy, tests, determinism, differential, lit ledger ratchet and the perf smoke check - and report the results. Use before committing llvm-rs changes or when asked whether the branch is green.
---

# Run the rust-native gate

Run in this order and stop at the first failure. Report each step's result.

```sh
python3 utils/rust-native/audit_tree.py     # layout + R1 (oracle identical to upstream)
cd llvm-rs
cargo xtask ci                              # fmt, clippy -D warnings, tests, determinism, audit
cargo xtask diff                            # differential corpus vs build/oracle-assert
cargo xtask lit --check                     # no regression in status/lit-ledger.json
cargo xtask sweep --check                   # no IR file in llvm/test got worse (status/ir-sweep.txt)
cargo xtask perf-guard rust-native         # ADR-0011: instructions, heap (>1%) and rustc-input peak RSS (>3%) vs the base branch
cargo xtask scale --check                   # every tool linear in its input (N vs 8N per construct)
cargo xtask fuzz all --seconds 120 --jobs 4 --keep-going   # no finding in any target (R7)
```

Prerequisites: `build/oracle-assert` exists (`cargo xtask oracle assert`, run
in the background), and valgrind is installed for `perf-guard` and `scale`.
CI runs the same gates (`rn-ci`, `rn-oracle-gates`, `rn-fuzz`), and all three
are required for a merge. For wall-time numbers against C++
LLVM, use the `rn-bench` skill on a quiet machine.

Interpretation:
- `lit --check` failing on newly passing tests is good news: run
  `cargo xtask lit --update` and commit the ledger with the change. The same
  goes for `sweep`.
- A `perf-guard` REGRESSION in instructions on a change meant to be faster
  can be a proxy artefact (cache or branch effects): confirm with
  `cargo xtask bench` wall-time numbers before arguing it in the PR.
- A `scale` failure names the shape and tool that grew more than 8x from N
  to 8N, in instructions (always for a run under 25 ms) or, past 1.25 times that, in time: profile that shape (`--shape NAME`, inputs in build/scale) and
  replace the scan, do not raise the threshold.
- `diff` must have zero failures.
- A `fuzz` finding is a bug even when the change did not add it: fix it, and
  add it to `llvm-rs/fuzz/regressions/`.

Never "fix" a gate by editing a ledger by hand, loosening a lint, or skipping a
test. If a gate is wrong, propose an ADR.
