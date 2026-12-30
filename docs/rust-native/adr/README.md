# Architecture decision records

An ADR records a decision that is costly to reverse, with the context and the
alternatives that were rejected. Add one before changing scope, a gate, a
rule, the IR model, or the dependency policy. Never edit an accepted ADR's
decision; write a new ADR that supersedes it.


<!-- BEGIN GENERATED: adr-index -->
| ADR | Title | Status |
| --- | --- | --- |
| [0001](0001-scope-compat-contract.md) | Scope and compatibility contract | Accepted |
| [0002](0002-ir-memory-model.md) | IR memory model: arenas and dense ids | Accepted |
| [0003](0003-same-revision-oracle.md) | Same-revision in-tree C++ oracle | Accepted |
| [0004](0004-rustc-via-codegen-ssa.md) | rustc integration through `rustc_codegen_ssa` | Accepted |
| [0005](0005-tablegen-strategy.md) | Target data from `.td` files via a Rust TableGen | Accepted |
| [0006](0006-dependency-policy.md) | Dependency policy | Accepted |
| [0007](0007-performance-targets.md) | Performance targets per optimisation level | Accepted |
| [0008](0008-history-import.md) | Importing Track B with history | Accepted |
| [0009](0009-standalone-repository-contingency.md) | A standalone repository if Actions is blocked on the fork | Accepted (contingency: carried out only if GitHub blocks Actions again) |
| [0010](0010-divergence-from-cpp.md) | How far llvm-rs may diverge from C++ LLVM, and the evidence each kind of divergence needs | Accepted |
| [0011](0011-performance-evidence.md) | Performance evidence: what is measured, how, and what a number may claim | Accepted |
| [0012](0012-monorepo-branch-budget.md) | Monorepo branch budget and the ADR-0009 trigger | Accepted |
<!-- END GENERATED: adr-index -->


## Template

```markdown
# NNNN: Title

- Status: Proposed | Accepted | Superseded by NNNN
- Date: YYYY-MM-DD

## Context
## Decision
## Consequences
## Alternatives considered
```
