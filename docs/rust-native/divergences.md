# Observable divergences from C++ LLVM

The only places where llvm-rs deliberately behaves differently from C++ LLVM
at the same revision. ADR-0010 allows such a divergence only on input where
C++ does one of these:

- crashes, fails an assertion, or has undefined behaviour;
- produces output its own verifier or reader rejects;
- uses unbounded resources.

Every other difference is a bug.

Each open entry is cited, as `divergence D-NNNN`, by at least one Rust test
in `llvm-rs/` that asserts what Rust does on the input. A Rust test is one of
these:
- a `.rs` file under a `tests/` directory;
- the body of the inline `#[cfg(test)] mod` of a Rust source.

Two kinds of citation do not count as evidence:
- citations in implementation code, and in `.ll` fixtures, whose ids are
  still checked. The differential suite runs Rust only on fixtures that the
  oracle accepts, so a reproduction of an oracle crash there would never
  test Rust;
- fuzz regressions, which only check that nothing panics.

`utils/rust-native/audit_tree.py` checks both directions: every cited id has
an entry, and every open entry has a Rust test citation.
At every upstream sync, `rn-upstream-sync` re-runs the reproductions against
the new oracle. Once C++ behaves correctly, llvm-rs follows it and the entry
moves to "Closed".

Entry format: a `## D-NNNN: title` heading, then input, C++ (with the oracle
revision), Rust, reason, and upstream report. A closed entry moves under
`## Closed` with a `### D-NNNN: title` heading. Its citations may stay, and it
needs no test.

## D-0001: bitcast pair folded through a byte into a pointer vector

- **Input:** `llvm-as` on
  ```llvm
  @g = global i32 0
  @x = global <2 x ptr> bitcast (b64 bitcast (ptr @g to b64) to <2 x ptr>)
  ```
- **C++** (oracle at upstream 4dd1446f1649, assertions on): case 18 of
  `CastInst::isEliminableCastPair` allows folding the pair into
  `bitcast (ptr @g to <2 x ptr>)`. `CastInst::castIsValid` rejects that
  cast, so `ConstantExpr::getCast` fails the assertion `Invalid constantexpr
  cast!`. Without assertions, it builds an invalid constant expression.
- **Rust:** keeps the pair (`Module::fold_const_expr` checks
  `cast_is_valid` before folding). The verifier then reports
  `Invalid bitcast` (64 bits to 128), which is what LLVM would report without
  the fold. A one-lane `<1 x ptr>` still folds, as in C++.
- **Reason:** ADR-0010 exceptions 1 and 2.
- **Upstream:** not reported yet.

## D-0002: NVVM intrinsic upgrade of a call with too few arguments

- **Input:** `llvm-as` on
  ```llvm
  declare float @llvm.nvvm.atomic.add.gen.f.sys.f32(ptr)
  define float @f(ptr %p) {
    %r = call float @llvm.nvvm.atomic.add.gen.f.sys.f32(ptr %p)
    ret float %r
  }
  ```
  Also `llvm.nvvm.atomic.cas.gen.*` with two arguments, and
  `llvm.nvvm.cp.async.bulk.global.to.shared.cluster` without arguments.
- **C++** (oracle at upstream 4dd1446f1649, assertions on):
  - `upgradeIntrinsicFunction1` picks these upgrades by name alone. The
    upgrade then reads the missing argument and fails the assertion
    `Out of bounds!` in `CallBase::getArgOperand`.
  - For the cluster intrinsic, the assertion `getParamType() out of range`
    fails in `FunctionType::getParamType`.
  - Without assertions, it reads past the operand list.
- **Rust:** rejects the module: `call to @llvm.nvvm.atomic.add.gen.f.sys.f32
  has no argument 1, which its upgrade reads`. The upgrades that C++ gates
  on arity (`brev32`, `brev64`, `clz.i`, `popc.i` with one parameter;
  `min.*` and `max.*` with two) leave other calls alone, as in C++.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found by `cargo xtask fuzz assemble`.

## Closed` with a `### D-NNNN: title` heading. Its citations may stay, and it
needs no test.

## D-0001: bitcast pair folded through a byte into a pointer vector

- **Input:** `llvm-as` on
  ```llvm
  @g = global i32 0
  @x = global <2 x ptr> bitcast (b64 bitcast (ptr @g to b64) to <2 x ptr>)
  ```
- **C++** (oracle at upstream 4dd1446f1649, assertions on): case 18 of
  `CastInst::isEliminableCastPair` allows folding the pair into
  `bitcast (ptr @g to <2 x ptr>)`. `CastInst::castIsValid` rejects that
  cast, so `ConstantExpr::getCast` fails the assertion `Invalid constantexpr
  cast!`. Without assertions, it builds an invalid constant expression.
- **Rust:** keeps the pair (`Module::fold_const_expr` checks
  `cast_is_valid` before folding). The verifier then reports
  `Invalid bitcast` (64 bits to 128), which is what LLVM would report without
  the fold. A one-lane `<1 x ptr>` still folds, as in C++.
- **Reason:** ADR-0010 exceptions 1 and 2.
- **Upstream:** not reported yet.

## D-0002: NVVM intrinsic upgrade of a call with too few arguments

- **Input:** `llvm-as` on
  ```llvm
  declare float @llvm.nvvm.atomic.add.gen.f.sys.f32(ptr)
  define float @f(ptr %p) {
    %r = call float @llvm.nvvm.atomic.add.gen.f.sys.f32(ptr %p)
    ret float %r
  }
  ```
  Also `llvm.nvvm.atomic.cas.gen.*` with two arguments, and
  `llvm.nvvm.cp.async.bulk.global.to.shared.cluster` without arguments.
- **C++** (oracle at upstream 4dd1446f1649, assertions on):
  - `upgradeIntrinsicFunction1` picks these upgrades by name alone. The
    upgrade then reads the missing argument and fails the assertion
    `Out of bounds!` in `CallBase::getArgOperand`.
  - For the cluster intrinsic, the assertion `getParamType() out of range`
    fails in `FunctionType::getParamType`.
  - Without assertions, it reads past the operand list.
- **Rust:** rejects the module: `call to @llvm.nvvm.atomic.add.gen.f.sys.f32
  has no argument 1, which its upgrade reads`. The upgrades that C++ gates
  on arity (`brev32`, `brev64`, `clz.i`, `popc.i` with one parameter;
  `min.*` and `max.*` with two) leave other calls alone, as in C++.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found by `cargo xtask fuzz assemble`.

## D-0003: bitcode function that declares more blocks than it has records

- **Input:** `llvm-dis` on a function block whose `DECLAREBLOCKS` count is
  above the number of records in the block. Every block needs a terminator,
  so one of the declared blocks stays empty. The writer emits such a count
  for a module built through the API with an empty block.
- **C++** (oracle at upstream 4dd1446f1649):
  - `parseFunctionBody` creates every declared block
    (`FunctionBBs.resize(Record[0])`).
  - With a small count, `llvm-dis` prints an empty `0:` block, and `llvm-as`
    rejects that output with `expected instruction opcode`.
  - With a count near 2^32 (fuzz input
    `oom-e9a52e47d9000ad488cb5a56ebd153b6c83b3aa8`), it stops with
    `LLVM ERROR: out of memory`.
- **Rust:** rejects the count with `Invalid declareblocks record`, the
  message C++ gives for a count of zero.
- **Reason:** ADR-0010 exceptions 2 and 3.
- **Upstream:** not reported yet. Found by `cargo xtask fuzz disassemble`.

## Closed

None yet.
