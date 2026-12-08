---
name: rn-lit-triage
description: Classify failing llvm/test lit tests run against llvm-rs tools (from status/lit-ledger.json or a lit --check run) into root-cause groups and turn them into ordered work items. Use when asked why lit tests fail, what to fix next, or after an upstream sync.
---

# Triage lit failures

1. Collect failing tests that exercise Rust tools:
   ```sh
   python3 -c "import json; d=json.load(open('docs/rust-native/status/lit-ledger.json')); \
   print('\n'.join(n for n,e in d['tests'].items() if e['rust'] and e['code']=='FAIL'))"
   ```
2. Reproduce one test with full output:
   ```sh
   python3 build/lit-overlay/llvm-lit-rs.py -v llvm/test/<path>
   ```
   (`cargo xtask lit` creates the overlay; tools in `build/lit-overlay/bin`.)
3. Classify each failure into one cause, by the first failing RUN line:
   - **cli**: unsupported flag or option (`-disable-output`, `--disable-verify`, ...);
   - **diag**: an error is detected but the message text differs from `CHECK:`;
   - **missing-feature**: the input uses IR the Rust parser or reader does not
     support;
   - **output-diff**: output differs from the C++ tool (printing, ordering,
     numbering);
   - **verifier**: a missing or extra verifier rule;
   - **upstream-new**: behaviour upstream added after the port's `synced_upstream`;
   - **harness**: the overlay is at fault (check with the control run in TESTING.md).
4. Group by cause and by component (`port-map.toml`), count, and order by tests
   unblocked per unit of work. CLI and diagnostic fixes usually unblock the most.
5. Output a table: cause, component, count, example tests, proposed fix. Add
   it to the current milestone's work, not to a later one.

Do not mark tests XFAIL to make numbers look better. An XFAIL needs a
principled reason, for example the test checks a C++-only debug option.
