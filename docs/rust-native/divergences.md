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
  still checked. The differential suite fails on a fixture that the oracle
  rejects, so a reproduction of an oracle crash cannot be one;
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
  has no argument 1, which its upgrade reads`. For the cluster intrinsic,
  which kept its name, the verifier reports that the type is no signature of
  it: `intrinsic has incorrect number of args`. The upgrades that C++ gates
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

## D-0004: NVVM intrinsic upgrade to an alignment that is not a power of two

- **Input:** `llvm-as` on
  ```llvm
  declare i24 @llvm.nvvm.atomic.add.gen.i.sys.i24(ptr, i24)
  define i24 @f(ptr %p) {
    %r = call i24 @llvm.nvvm.atomic.add.gen.i.sys.i24(ptr %p, i24 1)
    ret i24 %r
  }
  ```
  Also a value type whose store size is 0 (`{}`), and
  `llvm.nvvm.ldg.global.*` with an alignment argument of 3 or one that is
  not a constant.
- **C++** (oracle at upstream 4dd1446f1649, assertions on):
  - The atomics upgrade to `atomicrmw` and `cmpxchg` aligned to the store
    size of the value type. `Align` fails the assertion `Alignment is not a
    power of 2` for 3 bytes, and `Align::Align(uint64_t)` fails on 0.
  - `ldg.global` reads its second argument with
    `cast<ConstantInt>(...)->getAlignValue()`: a non-constant fails the
    `cast` assertion, and 3 fails the power-of-two assertion. An argument
    of 0 means `align 1`.
  - Without assertions, it builds an instruction with an invalid alignment.
- **Rust:** rejects the module: `call to @llvm.nvvm.atomic.add.gen.i.sys.i24
  upgrades to an alignment of 3, which is not a power of two`, or `call to
  @llvm.nvvm.ldg.global.i.i32.p0 takes a constant alignment`. Store sizes
  and alignments that C++ accepts (`i1` and `i8` give `align 1`; `ldg` with
  0 gives `align 1`) upgrade as in C++.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found by `cargo xtask fuzz assemble` (an
  `i1` operand, for which Rust computed an alignment of 0 and panicked).

## D-0005: NVVM intrinsic upgrade whose value type is not the call's type

- **Input:** `llvm-as` on
  ```llvm
  declare double @llvm.nvvm.atomic.load.add.f64.p0(ptr, i1)
  define double @f(ptr %p) {
    %r = call double @llvm.nvvm.atomic.load.add.f64.p0(ptr %p, i1 false)
    ret double %r
  }
  ```
  The upgrade builds an `atomicrmw` of the value operand's type, `i1`, for
  a call that returns `double`.
- **C++** (oracle at upstream 4dd1446f1649, assertions on):
  `UpgradeIntrinsicCall` passes the new value to `replaceAllUsesWith`, which
  fails the assertion `replaceAllUses of value with new value of different
  type!`. Without assertions, the uses see a value of the wrong type, and
  the verifier rejects them if there are any.
- **Rust:** rejects the module, whether or not the result has uses:
  `call to @llvm.nvvm.atomic.load.add.f64.p0 returns double, but its upgrade
  produces i1`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found by `cargo xtask fuzz assemble`.

## D-0006: metadata block that ends with an unresolved forward reference

- **Input:** `llvm-dis` on a metadata block in which a record refers to a
  metadata ID that no record of the block defines, as in `!0 = !{!1}` with
  nothing at `!1` (`rn_typed_bitcode.py metadata_fwd_ref_block`). Fuzz inputs
  of this kind also hid a type that is its own vtable holder behind the
  reference.
- **C++** (oracle at upstream 4dd1446f1649):
  - At the end of every metadata block, `parseMetadata` resolves the forward
    references left by lazy loading (`resolveForwardRefsAndPlaceholders`).
  - Without a lazy-loading index (always, for `llvm-dis`) it fails the
    assertion `ID < (MDStringRef.size()) + GlobalMetadataBitPosIndex.size()`
    in `lazyLoadOneMetadata`.
  - Without assertions, it reads past the index and crashes.
- **Rust:** rejects the module at the end of the block: `Invalid metadata:
  unresolved forward references at the end of the block`. References from
  instructions, which C++ does check, get its messages: `Invalid function
  metadata: outgoing forward refs` at the end of a function, and `Invalid
  metadata: fwd refs into function blocks` when a function's metadata block
  starts.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found by `cargo xtask fuzz disassemble`
  with AddressSanitizer: the printer then recursed through the cycle.

## D-0007: a 254th custom synchronization scope

- **Input:** `llvm-as` on a module that uses 254 distinct custom scopes,
  such as `fence syncscope("s0") seq_cst` up to `"s253"`; also an NVVM `.cta.`
  atomic or an AMDGPU atomic whose upgrade adds the 254th scope (`block` or
  `agent`).
- **C++** (oracle at upstream 4dd1446f1649, assertions on):
  `LLVMContextImpl::getOrInsertSyncScopeID` numbers scopes in a `uint8_t`
  after `singlethread` (0) and the system scope (1), and fails the assertion
  `Hit the maximum number of synchronization scopes allowed!` once 255 IDs
  are taken. Without assertions the IDs wrap: of 256 scopes, two fences
  print without theirs.
- **Rust:** rejects the module: `too many custom synchronization scopes`, or
  `call to @llvm.nvvm.atomic.add.gen.f.cta.f32 upgrades to a 254th custom
  synchronization scope, past LLVM's limit` (`the AMDGPU atomic upgrade
  needs ...`). The upgrades used to fall back to the system scope. The
  bitcode reader adds a scope when an instruction uses it, so a name table
  with more names than the module uses is accepted, where C++ adds every
  name and fails the assertion.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in review.

## D-0008: inline asm constraints that C++ reads out of bounds

- **Input:**
  - In text IR, a constraint whose `^` or `@N` code asks for more letters
    than are left, as in `"^R"`, or an `@` that no digit from 1 to 9
    follows, as in `"@0r"`.
  - In bitcode, an inline asm whose constraints do not fit its function
    type, such as `"r,r"` with one parameter.
  - In bitcode, a call that passes fewer arguments than its inline asm
    takes: the call and the inline asm each have a function type.
- **C++** (oracle at upstream 4dd1446f1649):
  - `InlineAsm::ConstraintInfo::Parse` steps past the end of the constraint
    for `^` and `@N`. The assertion build happens to report `failed to
    parse constraints`; the release build reports it and then crashes
    (`^R`: segmentation fault). For `@` it fails the assertion `Expected a
    digit!` or `Found a zero letter constraint!`, and without assertions
    it accepts `@0r`.
  - The `InlineAsm` constructor checks the constraints with
    `cantFail(InlineAsm::verify(...))` in assertion builds only, so
    `llvm-dis` stops at `UNREACHABLE` there. The release build prints
    `call void asm "", "r,r"(i32 0)`, which its parser rejects.
  - `Verifier::verifyInlineAsmCall` reads the missing argument: the
    assertion `Param index out of bounds!` in `paramHasAttr` (or `Out of
    bounds!` in `getArgOperand`). Without assertions it accepts the call.
- **Rust:**
  - The parser reports `failed to parse constraints` for both kinds of
    constraint.
  - The bitcode reader rejects the inline asm with `InlineAsm::verify`'s
    message, such as `number of input constraints does not match number of
    parameters`.
  - The verifier, and the reader's `elementtype` upgrade of old inline asm
    calls (`propagateAttributeTypes`, which reads `ArgTyIDs` past the end),
    check the arguments that exist, and accept the call as the release
    build does.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found while porting the constraint
  checks.

## D-0009: old callbr whose blockaddress arguments cannot become labels

- **Input:** `llvm-dis` on a callbr from before label constraints (its
  inline asm has none) that cannot be upgraded:
  - It passes fewer arguments than it has indirect destinations, as in
    `callbr void asm "", ""() to label %a [label %b]`.
  - Its blockaddress arguments become labels in front of an output, as in
    `callbr i32 asm "", "=*m,=r"(ptr blockaddress(@f, %b))`.
- **C++** (oracle at upstream 4dd1446f1649):
  - `parseFunctionBody` computes the first blockaddress argument as
    `Args.size() - IndirectDests.size()` in unsigned arithmetic and erases
    from there: the assertion in `SmallVectorImpl::erase` fails, and the
    release build crashes (segmentation fault).
  - The new inline asm fails `InlineAsm::verify` (`output constraint occurs
    after input, clobber or label constraint`). Builds with assertions stop
    at `cantFail`; the release build prints `"!=*m,=r"`, which its parser
    rejects.
- **Rust:** rejects the module with `callbr argument does not match
  indirect dest`, C++'s message for blockaddress arguments that are not
  the destinations, or with `InlineAsm::verify`'s message.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found while porting the upgrade.

## D-0010: fp16 conversion upgrade of a call without an argument or a valid cast

- **Input:** `llvm-as` on a call to a well-formed
  `llvm.convert.to.fp16` or `llvm.convert.from.fp16` declaration that
  passes no argument, or whose own argument and result types make one of
  the upgrade's casts invalid:
  ```llvm
  declare i16 @llvm.convert.to.fp16.f32(float)
  define i16 @f() {
    %r = call i16 @llvm.convert.to.fp16.f32()
    ret i16 %r
  }
  ```
  Also `call void @llvm.convert.to.fp16.f32(float %x)` (`half` to `void`)
  and `call i32 @llvm.convert.to.fp16.f32(float %x)` (`half` to `i32`).
  A variadic declaration such as `declare i16
  @llvm.convert.to.fp16.f32(float, ...)` counts too: `arg_size()` counts only
  the fixed parameter.
- **C++** (source read at upstream b20d3c89ef9d; the reproduction was not
  run against an oracle build):
  - `upgradeIntrinsicFunction1` checks the declaration only: one parameter,
    and valid casts in `convertIntrinsicValidType`.
  - `upgradeConvertIntrinsicCall` then reads `CI->getArgOperand(0)`, which
    fails the assertion `Out of bounds!` when the call has no argument.
  - It casts the call's argument to `half` and `half` to the call's type.
    IRBuilder skips a cast between equal types; any other invalid cast fails
    the assertion `Invalid cast!` in `CastInst::Create`, or
    `Invalid constantexpr cast!` when the argument is a constant.
- **Rust:** rejects the module with `call to @llvm.convert.to.fp16.f32 has
  no argument 0, which its upgrade reads` or `call to
  @llvm.convert.to.fp16.f32 upgrades to an invalid cast from 'half' to
  'void'`. Declarations that C++ does not upgrade keep their calls, and
  casts between equal types are skipped, as in C++.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found by `cargo xtask fuzz assemble`.

## D-0011: old alias-scope domains in a module with debug info

- **Input:** `llvm-as` on a module with the module flag `"Debug Info
  Version", i32 3` whose `!alias.scope`, `!noalias` or
  `llvm.experimental.noalias.scope.decl` reaches a domain without the `i1`
  disjoint flag, as rustc wrote them before LLVM 24:
  ```llvm
  define void @f(ptr %p) {
    %v = load i8, ptr %p, !alias.scope !0
    ret void
  }
  !llvm.module.flags = !{!3}
  !0 = !{!1}
  !1 = distinct !{!1, !2, !"scope"}
  !2 = distinct !{!2, !"domain"}
  !3 = !{i32 2, !"Debug Info Version", i32 3}
  ```
- **C++** (oracle at upstream b20d3c89ef9d, assertions on):
  - `LLParser::validateEndOfModule` calls `UpgradeDebugInfo` before
    `UpgradeInstructionMetadata`, which adds the flag.
  - `UpgradeDebugInfo` runs the verifier, which reports `second domain
    operand must be an i1 constant`, and calls `report_fatal_error("Broken
    module found, compilation aborted!")`, which aborts.
  - Without the module flag, the same module is upgraded and accepted. The
    bitcode reader upgrades while it reads each function, before
    `UpgradeDebugInfo`, and accepts the module too.
- **Rust:** upgrades the domains (`!{!2, i1 false, !"domain"}`) as for a
  module without debug info, and accepts the module.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found by the differential corpus
  (`real_rust_*.ll`).

## D-0012: ppc_fp128 signaling NaN with a payload

- **Input:** `llvm-as` on `@g = global ppc_fp128 +snan(0x1)`, which is how
  C++ `llvm-dis` prints `f0x00000000000000007FF0000000000001`.
- **C++** (oracle at upstream b20d3c89ef9d, assertions on):
  `writeAPFloatInternal` prints a ppc_fp128 NaN as `+snan(...)` or
  `+nan(...)` when its second double is zero. Reading `+snan(0x1)` back,
  `IEEEFloat::convertIEEEFloatToAPInt` fails the assertion `fs == opOK &&
  !losesInfo`.
- **Rust:** reads the literal as `+qnan`: PPCDoubleDouble keeps no
  signaling NaN or payload. It prints a ppc_fp128 NaN with a payload as its
  bits (`f0x...`), which read back as the same value.
- **Reason:** ADR-0010 exceptions 1 and 2.
- **Upstream:** not reported yet. Found by the differential corpus
  (`f0x_literals.ll`).

## D-0013: composite type whose specification is a forward reference

- **Input:** `llvm-as` on
  ```llvm
  @g = global i32 0, !type !0
  !0 = !DICompositeType(tag: DW_TAG_array_type, specification: !1)
  !1 = !DICompositeType(tag: DW_TAG_structure_type, name: "S")
  ```
  C++ `llvm-dis` numbers a specification after the type that names it, so
  it prints every such type this way unless something else numbers the
  specification first.
- **C++** (oracle at upstream b20d3c89ef9d, assertions on): uniquing `!0`
  builds `MDNodeKeyImpl<DICompositeType>`, which calls `getSpecification()`,
  a `cast_or_null<DIType>`, while `!1` is still a temporary node. It fails
  the assertion `cast_if_present<Ty>() argument of incompatible type!`
  (`Casting.h:700`).
- **Rust:** accepts the module and prints it as above.
- **Reason:** ADR-0010 exceptions 1 and 2.
- **Upstream:** not reported yet. Found by the differential corpus
  (`debug_composite_fields.ll`).

## D-0014: composite type elements that are not debug-info nodes

- **Input:** `llvm-as` on
  ```llvm
  !named = !{!0}
  !0 = !DICompositeType(tag: DW_TAG_structure_type, name: "C", elements: !1)
  !1 = !{!2}
  !2 = !{i32 1}
  ```
- **C++** (oracle at upstream b20d3c89ef9d, assertions on):
  `Verifier::visitDICompositeType` checks that `elements` is a tuple, then
  iterates `getElements()`, a `DINodeArray` whose iterator casts each
  element to `DINode`, to look for null entries. The cast of `!{i32 1}`
  fails the assertion `cast_if_present<Ty>() argument of incompatible
  type!` (`Casting.h:686`).
- **Rust:** accepts the module: the verifier checks that `elements` is a
  tuple, as C++ does, and nothing about the kind of each element.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. The M0 re-baseline found it in
  `debug_composite.ll` (`status/m0-rebaseline.md`).

## D-0015: label with an empty name

- **Input:** `llvm-dis` of a module with `!DILabel(scope: !1, name: "",
  file: !2, line: 1)`, from text or from bitcode.
- **C++** (oracle at upstream b20d3c89ef9d, assertions on; reproduced again at
  0170ef86aae8):
  - `LLParser::parseDILabel` requires `name` and reads an empty string as
    no string (`MDStringField`, `EmptyIs::Null`).
  - `writeDILabel` skips an empty name, so `llvm-dis` prints
    `!DILabel(scope: !1, file: !2, line: 1)`.
  - `llvm-as` rejects that output: `missing required field 'name'`.
- **Rust:** stores the empty name as no string, as C++ does. It prints
  `name: ""`, which both tool chains read back.
- **Reason:** ADR-0010 exception 2.
- **Upstream:** not reported yet. Found in review of the empty-string
  canonicalization (PR 20).

## D-0016: legacy ctlz/cttz call whose types the upgrade cannot keep

- **Input:** `llvm-as` on a one-argument call to a `llvm.ctlz` or
  `llvm.cttz` declaration that `UpgradeIntrinsicFunction` upgrades (one
  parameter, or a `T (T, i1)` declaration whose name is remangled), when the call's own return or
  argument type differs from the upgraded declaration's:
  ```llvm
  declare i32 @llvm.ctlz.i32(i32)
  define i32 @f(i32 %x) {
    call void @llvm.ctlz.i32(i32 %x)
    ret i32 %x
  }
  ```
  Also a call returning `i64`, or passing `i64`, to that declaration.
- **C++** (oracle at upstream b20d3c89ef9d, assertions on; reproduced again at
  0170ef86aae8):
  - `UpgradeIntrinsicCall` creates the new call from the old call's
    argument and the new declaration. A different argument type fails the
    assertion `Calling a function with a bad signature!` in
    `CallInst::init`.
  - It then replaces the old call's uses with the new call. A different
    return type, `void` included, fails the assertion `replaceAllUses of
    value with new value of different type!` in `Value::doRAUW`.
- **Rust:** rejects the module with `call to @llvm.ctlz.i32 returns 'void'
  where its upgrade returns 'i32'` or `call to @llvm.ctlz.i32 passes 'i64'
  where its upgrade takes 'i32'`. Before this, the upgrade gave the call the
  new function type but kept its result slot, and the bitcode writer and
  reader then numbered later operands differently.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in review of the ctlz call upgrade
  (PR 23).

## D-0017: upgraded ctlz/cttz declaration with a reference other than a call

- **Input:** `llvm-as` on a `llvm.ctlz` or `llvm.cttz` declaration that
  `UpgradeIntrinsicFunction` replaces (one parameter, or a `T (T, i1)`
  declaration whose name is remangled), when something other than a call
  refers to it:
  ```llvm
  @p = global ptr @llvm.ctlz.i64
  declare i32 @llvm.ctlz.i64(i32, i1)
  ```
- **C++** (oracle at upstream 0170ef86aae8, assertions on):
  `UpgradeCallsToIntrinsic` rewrites only the declaration's call users, then
  erases it while the global still refers to it. That fails `Uses remain
  when a value is destroyed!` (`UNREACHABLE` in `Value::~Value`); without
  assertions the global keeps a dangling reference.
- **Rust:** points every reference at the replacement declaration
  (`@p = global ptr @llvm.ctlz.i32`). The verifier then rejects the module
  with `Invalid user of intrinsic instruction!`, the message C++ gives for
  that global when no upgrade is involved.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in review of the type-derived
  ctlz/cttz remangling (PR 26).

## D-0018: legacy debug intrinsic call without a location, with -disable-verify

- **Input:** `llvm-as -disable-verify` on a module whose function calls a
  legacy debug intrinsic without a `!dbg` attachment:
  ```llvm
  call void @llvm.dbg.value(metadata i32 %a, metadata !12, metadata !DIExpression())
  ```
- **C++** (oracle at upstream 3aefa99cccd5, assertions on):
  - The intrinsic upgrade makes a `#dbg_value` record without a location.
  - `-disable-verify` skips `UpgradeDebugInfo`, which would strip it.
  - The bitcode writer then fails the assertion `Metadata not in
    slotcalculator!` in `ValueEnumerator::getMetadataID`.
- **Rust:** makes the same record without a location. The bitcode writer
  rejects the module with `debug record is missing its location`. Without
  `-disable-verify`, both tools strip the debug info, as `UpgradeDebugInfo`
  does.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in review of the debug-info
  verifier (PR 41).

## D-0019: a cycle of inlinedAt locations

- **Input:** `llvm-as` on a module with "Debug Info Version" 3 in which the
  inlinedAt chain of an instruction's location returns to itself:
  ```llvm
  !13 = distinct !DILocation(line: 2, scope: !12, inlinedAt: !15)
  !15 = distinct !DILocation(line: 2, scope: !10, inlinedAt: !13)
  ```
- **C++** (oracle at upstream 3aefa99cccd5, assertions on): the location
  walk of `Verifier::visitFunction` calls
  `DILocation::getInlinedAtScope`, which follows the chain without end.
  `llvm-as` does not finish.
- **Rust:** treats a chain that does not end as broken and skips that
  location in the walk. The other checks still run. In the case found, they
  report the scope cycle of the location's scope, and the debug info is
  stripped.
- **Reason:** ADR-0010 exception 3.
- **Upstream:** not reported yet. Found in review of the debug-info
  verifier (PR 41).

## D-0020: inalloca on a variadic argument of a function without parameters

- **Input:** `llvm-as` on a call that passes `inalloca` through `...` to a
  function type with no fixed parameter:
  ```llvm
  declare void @v(...)
  define void @f(ptr %p) {
    call void (...) @v(i32 1, ptr inalloca(i32) %p)
    ret void
  }
  ```
- **C++** (oracle at upstream d049f49a2665): `Verifier::visitCallBase` sees
  an `inalloca` argument and reads the operand of the last fixed parameter,
  `FTy->getNumParams() - 1`. With no parameter that index wraps: the
  assertion `i < arg_size() && "Out of bounds!"` in
  `CallBase::getArgOperand` fails, and without assertions `llvm-as` crashes.
- **Rust:** accepts the call. `inalloca` is on the last argument, which is
  all `visitCallBase` asks of a variadic one.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in review of the parameter attribute
  checks (PR 37).

## D-0021: debug-info field values that only an assertion rejects

- **Input:** `llvm-as` on a specialized node with a value that LLParser
  accepts and the node's class does not:
  ```llvm
  !0 = !DIBasicType(name: "a", flags: 2147483648)
  !1 = !DIStringType(name: "a", stringLength: !{})
  !2 = !DIFile(filename: "a", directory: "b", checksumkind: CSK_MD5, checksum: "")
  ```
- **C++** (oracle at upstream d049f49a2665):
  - With assertions, `!0` fails `Enum value too large (or largest val too
    small?)` in `BitmaskEnumDetail::Underlying`, and `!1` fails
    `cast_if_present<Ty>() argument of incompatible type!` in the verifier.
    Without assertions both are accepted and written back as they are.
  - `!2` crashes with and without assertions: the empty checksum is a null
    string, which `DIFile`'s checksum may not be.
- **Rust:** accepts all three. The first two are kept as C++ without
  assertions keeps them. The file of the last has no checksum.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in review of the debug-info field
  parser (PR 42).

## D-0022: `jumptable` on a call

- **Input:** `llvm-as` on
  ```llvm
  declare void @g()
  define void @f() {
    call void @g() jumptable
    ret void
  }
  ```
- **C++** (oracle at upstream d049f49a2665): `Verifier::verifyFunctionAttrs`
  casts the value it checks to a `GlobalValue` to ask for `unnamed_addr`.
  The value is the call: with assertions `cast<Ty>() argument of
  incompatible type!` fails, and without them the check reads a field the
  call does not have.
- **Rust:** accepts the call. There is no `unnamed_addr` to ask a call for.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found by comparing every attribute on a
  call with C++.

## D-0023: attribute numbers that only an assertion rejects

- **Input:** `llvm-as` on
  ```llvm
  declare void @f(ptr initializes((0, 340282366920938463463374607431768211456)))
  declare void @g() #0
  attributes #0 = { align=3 }
  attributes #1 = { alignstack=3 }
  ```
- **C++** (oracle at upstream d049f49a2665): `LLParser` extends the bounds of
  `initializes` to 64 bits, and gives the numbers in an attribute group to
  `Align` and `MaybeAlign`, without a check. An integer wider than 64 bits
  fails `Invalid APInt ZeroExtend request`, and a number that is no power of
  two fails `Alignment is not a power of 2` (`align=0`: `Value must not be
  0`). Without assertions the bounds are cut off and the alignment is that of
  another number.
- **Rust:** rejects them: `attribute integer does not fit in 64 bits` and
  `alignment is not a power of two`, at the number.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in review of the attribute checks.

## D-0024: old switch with a case range that is huge or ends at the maximum

- **Input:** `llvm-dis` on a function whose `SWITCH` record has the 2012
  format with case ranges (magic `0x4B5`) and one case for a range of either
  kind:
  - 2^21 or more values. The file takes 88 bytes.
  - Any number of values, the last one the largest of the type, such as 255
    to 255 for an i8.
- **C++** (oracle at upstream b20d3c89ef9d): `parseFunctionBody` adds one case
  for each value of a range.
  - For 2^21 values `llvm-dis` needs 469 MiB.
  - Its loop is `for (; Low.ule(High); ++Low)`. If `High` is the largest value
    of the type, `++Low` starts again at 0 and the loop does not end: the i8
    range still ran after 5 s, and the i1 range 0 to 1 stops with
    `LLVM ERROR: out of memory`.
- **Rust:** ends a range at its last value, and reads up to 2^20 values in all
  ranges of a module together. It rejects a module with more: `switch case
  ranges are too large`. The changes that wrote this format were reverted, as
  a comment in `parseFunctionBody` says.
- **Reason:** ADR-0010 exception 3.
- **Upstream:** not reported yet. Found in the audit of the reader's running
  time.

## D-0025: null in a list of a compile unit

- **Input:** `llvm-dis` on a module whose compile unit has a null element in
  its list of globals, imports or enums, such as
  `llvm-rs/crates/bitcode/tests/fixtures/typed_pointer_old_global_variables_null.bc`.
- **C++** (oracle at upstream b20d3c89ef9d): `upgradeOneCULocalsList` casts
  each element, which fails the assertion `isa<> used on a null pointer`.
  Without assertions it reads through the null pointer.
- **Rust:** reads the module without its debug info, as for all debug info
  that the verifier rejects.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the audit of the reader's running
  time.

## D-0026: a variable with the name of an undeclared intrinsic

- **Input:** `llvm-as` on a call of an intrinsic without a declaration, in a
  module whose variable or alias has the name of the declaration:
  `@llvm.smax.i32 = global i32 0` and `call i32 @llvm.smax(i32 1, i32 2)`.
- **C++** (oracle at upstream 9b8fbbe26435):
  `getOrInsertIntrinsicDeclarationImpl` casts the variable to a function, which
  fails the assertion `isa<To>(Val)`. The same happens when an upgrade gives
  a declared intrinsic the name of a variable. Without assertions the variable
  gets the name `@llvm.smax.i32.invalid` and the output is right.
- **Rust:** does what C++ does without assertions.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the port.

## D-0027: two calls of one undeclared intrinsic that return a named struct

- **Input:** `llvm-as` on two calls of an intrinsic that is not overloaded, has
  no declaration and is called with a named struct as its result:
  `call %S @llvm.x86.addcarry.64(i8 1, i64 1, i64 2)`. For an NVPTX triple also
  one that is overloaded: `call %S @llvm.usub.with.overflow(i32 1, i32 2)`.
- **C++** (oracle at upstream 9b8fbbe26435): `UpgradeIntrinsicFunction` makes a
  new declaration for each call. The second gets the name
  `@llvm.x86.addcarry.64.1` (`@llvm.usub.with.overflow1` for NVPTX), which is
  no intrinsic, so nothing later can generate code for it.
- **Rust:** gives both calls the declaration `@llvm.x86.addcarry.64`.
- **Reason:** ADR-0010 exception 2.
- **Upstream:** not reported yet. Found in the review of the port.

## D-0028: a literal struct from an intrinsic declared with a named one

- **Input:** `llvm-as` on `declare %S @llvm.sadd.with.overflow.i32(i32, i32)`
  with `%S = type { i32, i1 }`, and a call of it that returns `{ i32, i1 }`.
- **C++** (oracle at upstream 9b8fbbe26435): `UpgradeIntrinsicCall` expects each
  call to return the struct of the declaration, and crashes.
- **Rust:** keeps the call. It has the type of the new declaration already.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the port.

## D-0029: old annotations with strings in another address space

- **Input:** `llvm-as` on a call of `llvm.var.annotation` or
  `llvm.ptr.annotation` with four arguments, whose strings are in an address
  space other than 0:
  `declare void @llvm.var.annotation(ptr, ptr addrspace(4), ptr addrspace(4), i32)`.
- **C++** (oracle at upstream 9b8fbbe26435): `UpgradeIntrinsicCall` adds a null
  pointer of address space 0 as the fifth argument, where the new declaration
  has a pointer like the strings. `CallInst::init` fails the assertion
  `Calling a function with a bad signature!`.
- **Rust:** adds a null pointer of the right address space.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the port.

## D-0030: a NUL character in a string attribute

- **Input:** `llvm-as` on `define void @f() "a\00b"="c" { ret void }`, or a NUL
  in the value.
- **C++** (oracle at upstream b2a02fa0943d): writes the bytes and a NUL that
  ends them, so the record ends at the first NUL. `llvm-dis` cannot read the
  file: `Invalid attribute group entry`, or an assertion when the NUL is the
  last character.
- **Rust:** writes no file: `a string attribute with a NUL character has no
  bitcode form: "a\00b"="c"`. The textual form works.
- **Reason:** ADR-0010 exception 2.
- **Upstream:** not reported yet. Found by the `roundtrip` fuzz target.

## D-0031: `dso_local_equivalent` of a later function in another address space

- **Input:** `llvm-as` on
  ```llvm
  @g = global ptr dso_local_equivalent @f
  define void @f() addrspace(1) { ret void }
  ```
- **C++** (oracle at upstream b2a02fa0943d): `validateEndOfModule` replaces the
  placeholder, which is in address space 0, and fails the assertion
  `replaceAllUses of value with new value of different type!`.
- **Rust:** reports at the name what C++ reports when the function comes first:
  `constant expression type mismatch: got type 'ptr addrspace(1)' but expected
  'ptr'`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found while fixing the `roundtrip` findings.

## D-0032: old memory intrinsic whose alignment is no alignment

- **Input:** `llvm-as` on
  ```llvm
  declare void @llvm.memset.p0.i64(ptr, i8, i64, i32, i1)
  define void @f(ptr %p, i32 %align) {
    call void @llvm.memset.p0.i64(ptr %p, i8 0, i64 8, i32 %align, i1 false)
    ret void
  }
  ```
  Also an alignment of 3 or of more than 2^32, and the same for `memcpy` and
  `memmove`.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): the upgrade reads
  the argument with `cast<ConstantInt>(...)->getMaybeAlignValue()`. A value
  that is not a constant fails the `cast` assertion, 3 fails `Alignment is
  neither 0 nor a power of 2`, and 2^33 `Alignment too large.`
- **Rust:** rejects the module: `memory intrinsic call has no alignment to
  upgrade`. Alignments that C++ accepts upgrade as in C++.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found while fixing the `roundtrip` findings.

## D-0033: a NUL character in the name of an intrinsic

- **Input:** `llvm-as` on
  `declare ptr @llvm.dx.resource.getbasepointer.p0.x(target("a\00b", i32))`.
  The name of a target type is a string and can have a NUL; a name cannot.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): makes the name of
  the intrinsic from its types and fails the assertion `Null bytes are not
  allowed in names`.
- **Rust:** rejects the module: `a target type gives the intrinsic '...' a name
  with a NUL character`. The type is accepted everywhere else, as in C++.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found by the `roundtrip` fuzz target.

## D-0034: a string attribute whose key needs escapes

- **Input:** `llvm-as | llvm-dis` on `define void @f() "a\\bc" { ret void }`,
  or a key with a quote, a control character or a byte over 127.
- **C++** (oracle at upstream b2a02fa0943d): `Attribute::getAsString` escapes
  the value and prints the key as it is: `"a\bc"`. `llvm-as` reads that as the
  two bytes `a` and 0xBC, and does not read a key with a quote at all.
- **Rust:** escapes the key like the value: `"a\\bc"`. The bitcode is the same.
- **Reason:** ADR-0010 exception 2.
- **Upstream:** not reported yet. Found in the review of the `roundtrip` fixes.

## D-0035: a constant `getelementptr` with scalable lanes

- **Input:** `llvm-as` on
  `@g = global <vscale x 2 x ptr> getelementptr (i8, <vscale x 2 x ptr>
  zeroinitializer, i64 1)`, or a scalable vector as an index.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): LLParser casts the
  type to `FixedVectorType`, and the assertion fails.
- **Rust:** rejects the module: `constant getelementptr cannot make a scalable
  vector`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the `roundtrip` fixes.

## D-0036: a missing operand in the metadata of a function

- **Input:** `llvm-as` on
  ```llvm
  declare !reqd_work_group_size !0 void @f()
  !0 = !{null, i32 1, i32 1}
  ```
  or on a function definition with `!prof` and `!{!"unknown", null}`.
- **C++** (oracle at upstream b2a02fa0943d, assertions on):
  `Verifier::verifyFunctionMetadata` calls `mdconst::dyn_extract` and
  `dyn_cast<MDString>` on the operand and fails the assertion `dyn_cast on a
  non-existent value`.
- **Rust:** rejects the module with the message of the check that C++ is in:
  `reqd_work_group_size operands must be integer constants` and `'unknown'
  !prof should have an additional operand of type string`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0037: `invoke` of a constrained floating-point intrinsic

- **Input:** `llvm-as` on `invoke float
  @llvm.experimental.constrained.fadd.f32(...)`.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): reports that the
  intrinsic cannot be invoked, goes on, and fails the assertion of
  `cast<ConstrainedFPIntrinsic>`, which only a `call` is.
- **Rust:** rejects the module: `Cannot invoke an intrinsic other than ...`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0038: a floating-point literal without the digits that it needs

- **Input:** `llvm-as` on `@g = global double 0x1.8p` or
  `@g = global float -nan(0x)`.
- **C++** (oracle at upstream b2a02fa0943d): the lexer takes both and gives them
  to `APFloat`, whose error is `Invalid float strings should be caught by the
  lexer`, an `llvm_unreachable`.
- **Rust:** rejects the module at the literal: `invalid floating-point literal`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0039: `!DIArgList` in a node

- **Input:** `llvm-as` on `!0 = !{!DIArgList()}`.
- **C++** (oracle at upstream b2a02fa0943d, assertions on):
  `LLParser::parseDIArgList` fails the assertion `Expected valid function
  state`.
- **Rust:** rejects the module: `DIArgList is only valid in function-local
  metadata`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0040: a string constant whose type is no array

- **Input:** `llvm-as` on `@g = global i32 c "ab"`.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): LLParser casts the
  type to `ArrayType`, and the assertion fails.
- **Rust:** reports what C++ reports for an array of another type: `constant
  expression type mismatch: got type '[2 x i8]' but expected 'i32'`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0041: `#dbg_label` whose label is another node

- **Input:** `llvm-as` on `#dbg_label(!{}, !0)` in a function.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): the constructor of
  `DbgLabelRecord` fails the assertion `Label type must be or resolve to a
  DILabel`.
- **Rust:** rejects the module: `invalid debug location`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0042: a type of over 64 KiB in a message

- **Input:** `llvm-as` on
  ```llvm
  %t0 = type i32
  %t1 = type target("t", %t0, %t0)
  ; and so on: the text of %tN has over 2^N bytes
  define void @f() {
    %p = freeze %t60 undef
    call void %p()
    ret void
  }
  ```
- **C++** (oracle at upstream b2a02fa0943d): `getTypeString` spells all of the
  type, in time and memory that double with each line.
- **Rust:** the same message, but the type ends after 64 KiB. So do the types of
  the values that the verifier prints after its messages.
- **Reason:** ADR-0010 exception 3.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0043: module summaries that LLParser or the writer asserts on

- **Input:** `llvm-as` on a summary in which
  - two `typeidCompatibleVTable` entries have one name, and the globals of the
    first have their entries later;
  - an entry is `gv: (guid: 0)`;
  - two lists of a `typeIdInfo` use a type that is defined later;
  - `flags` has bits above `0xfff`;
  - a variable that is defined has no summary, while another global has one;
  - the references of a variable or a `typeidCompatibleVTable` lead to an entry
    with only a GUID;
  - an alias has no summary, or its `aliasee` is an entry without one;
  - two globals of different kinds share a GUID, as `@f` and `@"\01f"` do.

  And `llvm-dis` on a summary that names an ifunc.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): the second entry
  makes the vector of the type grow, which leaves the pointers to its forward
  references dangling, and `addGlobalValueToIndex` fails the assertion
  `Forward referenced ValueInfo expected to be empty`; the lists do the same to
  `Forward referenced type id GUID expected to be 0`. It takes the GUID 0 for
  none, and fails `!Name.empty()`. `setFlags` fails `Flags <= 0xfff`. The writer
  fails `V.isDeclaration()` for the variable, and asks for the number of a null
  value for the references. An alias without a summary fails `GlobalValue not
  found in index`, an aliasee without one `Aliasee must be a definition`. For a
  shared GUID, the writer casts the summary of one global to the kind of the
  other. The index of `llvm-dis` has no entry for an ifunc, and
  `getValueInfoFromValueId` asserts that it finds one.
- **Rust:** reads and writes them. The second entry adds to the first, as it
  does in C++ when the globals have their entries before. A GUID that no name
  goes with gets a `FS_VALUE_GUID` record, as it does for the references of a
  function. An ifunc that a summary names gets an entry.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the reviews of the `roundtrip` fixes.

## D-0044: a label as metadata

- **Input:** `llvm-as` on `call void @g(metadata !DIArgList(label %a))`, on
  `call void @g(metadata label %a)` and on `#dbg_value(label %a, ...)`.
- **C++** (oracle at upstream b2a02fa0943d, assertions on):
  `ValueAsMetadata::get` fails the assertion `Expected constant or
  function-local value`.
- **Rust:** rejects the module: `a label cannot be metadata`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0045: the order of more than 16 references of a function summary

- **Input:** `llvm-as` on a function summary with more than 16 `refs`.
- **C++:** `parseOptionalRefs` sorts them by kind (plain, `readonly`,
  `writeonly`) with `llvm::sort`. That is `std::sort`, which may move equal
  elements: what comes out depends on the C++ library that LLVM was built with.
  libstdc++, which the oracle uses, moves them when there are more than 16.
- **Rust:** keeps the order of the text within each kind, as libstdc++ does for
  up to 16.
- **Reason:** the order has no meaning, and C++ LLVM does not define it, so there
  is no output to match. None of the exceptions of ADR-0010 names this case.
- **Upstream:** nothing to report.

## D-0046: the address of a numbered block after its function

- **Input:** `llvm-as` on
  ```llvm
  define void @f() {
    br label %1
  1:
    ret void
  }
  define ptr @g() {
    ret ptr blockaddress(@f, %1)
  }
  ```
- **C++** (oracle at upstream b2a02fa0943d): llvm-as rejects the module: `cannot
  take address of numeric label after the function is defined`. It is what C++
  llvm-dis prints for the bitcode of the same module, so C++ cannot read its own
  output.
- **Rust:** accepts the module.
- **Reason:** ADR-0010 exception 2.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0047: a label where an instruction takes any value

- **Input:** `llvm-as` on `%y = freeze label %b8`, where `%b8` is the ninth
  block of the function, and on the same operand of `select`, `phi`, `va_arg` and
  `resume` and in the brackets of `cleanuppad` and `catchpad`.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): accepts these, and
  writes the number of the block where that of a value belongs. C++
  llvm-dis rejects that bitcode, `Never resolved value found in function`,
  `Invalid phi record` or `Invalid va_arg record`. If a value has the number, it
  reads that one instead: `%y = freeze i32 %x`, `resume ptr null`, or
  `cleanuppad within none [ptr @f]`. Where the verifier walks the predecessors of
  the block, as for one with a `phi` or for that of the pad, it takes the
  instruction for the end of a block and fails an assertion in `PredIterator`. It
  rejects a label in `catchpad`, `Argument operand must be alloca or constant.`,
  and one of the entry block, as in `freeze label %0`: `Entry block to function
  must not have predecessors!`.
- **Rust:** rejects the module: `basic block used as a value`.
- **Reason:** ADR-0010 exception 2, and exception 1 where C++ fails an assertion.
  None of the exceptions names the last two cases, which both reject with
  different messages.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0048: aliases and constants that others share

- **Input:** `llvm-as` on aliases of which each has the one before it twice:
  ```llvm
  @a0 = global i8 0
  @a1 = alias i8, getelementptr (i8, ptr @a0, i64 ptrtoint (ptr @a0 to i64))
  @a2 = alias i8, getelementptr (i8, ptr @a1, i64 ptrtoint (ptr @a1 to i64))
  ```
  and so on, or an alias of a constant built in this way.
- **C++** (oracle at upstream b2a02fa0943d): `Verifier::visitAliaseeSubExpr`
  visits a constant again for each of its uses, which takes 2^n steps for n
  levels: 13 s for 28 of them. It reports `Aliases cannot form a cycle` where two
  aliases of one alias meet in a constant, too, although there is no cycle.
- **Rust:** visits what C++ visits, in its order and with its errors, for up to
  2^20 steps and 64 more for each alias. For the aliases after that, it looks at
  each value once. It then reports the first error of an alias only, and accepts
  two aliases of one alias in a constant.
- **Reason:** ADR-0010 exception 3. C++ needs well under a second for 2^20 steps,
  so this also concerns modules between that and what C++ cannot finish: 3,000
  aliases above a chain of 1,500 are enough.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0049: `cmpxchg` of a type without an alignment

- **Input:** `llvm-as` on `cmpxchg ptr %p, i24 %c, i24 %n seq_cst seq_cst`, whose
  size is no power of two, or on the same with `[0 x i8]` or
  `<vscale x 1 x i8>`.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): `parseCmpXchg` makes an
  `Align` of the size, even if the instruction has an alignment. It fails an
  assertion, `Alignment is not a power of 2` or `Value must not be 0`, or ends
  with `LLVM ERROR: cannot implicitly convert a scalable size to a fixed-width
  size`.
- **Rust:** rejects the module: `atomic alignment cannot be inferred for this
  operand type`. With an alignment or a scalable type, the verifier rejects the
  type: `atomic memory access' operand must have a power-of-two size` or `cmpxchg
  operand must have integer or pointer type`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0050: a member of a type that becomes another one

- **Input:** `llvm-as` on
  ```llvm
  !n = !{!0, !1, !2}
  !0 = !DICompositeType(tag: DW_TAG_structure_type, elements: !3, identifier: "S")
  !1 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !2, baseType: !5)
  !2 = !DICompositeType(tag: DW_TAG_structure_type, elements: !4, identifier: "S")
  !3 = !{}
  !4 = !{}
  !5 = !DIBasicType(name: "i", size: 32)
  ```
  where `!2` turns out to be `!0` only once `!4` is read.
- **C++** (oracle at upstream b2a02fa0943d): writes the bitcode and crashes in
  `MetadataTracking::untrack` when it deletes the context, or does so while it
  reads the module.
- **Rust:** writes the same bitcode and ends.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the metadata merges.

## D-0051: an alias of itself with an offset

- **Input:** `llvm-as` on `@a = alias i8, getelementptr (i8, ptr @a, i64 1)`.
- **C++** (oracle at upstream b2a02fa0943d): `Verifier::visitAliaseeSubExpr` calls
  itself for the same alias until the stack overflows, and `llvm-as` crashes.
- **Rust:** rejects the module: `Aliases cannot form a cycle`, as both do for
  `@a = alias i8, ptr @a`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0052: an argument with an empty name

- **Input:** `llvm-as` on `define void @f(i32 %"", i32 %"")`, or on `ret i32 %0` in
  `define i32 @f(i32 %"")`.
- **C++** (oracle at upstream b2a02fa0943d, assertions on): `parseArgumentList`
  notes no number for such an argument, and `PerFunctionState` reads one behind
  the end of `UnnamedArgNums`. What follows depends on the memory there: the first
  function fails the assertion `Invalid value ID`, and in the second one `%0` is
  undefined.
- **Rust:** gives the argument the next number, as if it had no name.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in the review of the older differences.

## D-0053: a module whose text is much larger than its bitcode

- **Input:** `llvm-dis` on a module whose types or constants name others twice.
  Bitcode refers to them by number:
  ```llvm
  { i32, i32 }                                          ; type 1
  { { i32, i32 }, { i32, i32 } }                        ; type 2: twice type 1
  ```
  and so on. A file of 344 bytes can have 60 of these types, and one of 364 bytes
  as many constant expressions. `llvm-as -d` on such a chain of target types does
  the same.
- **C++** (oracle at upstream b2a02fa0943d): `AssemblyWriter` spells out each use,
  and writes over 2^60 bytes unless the disk is full before that.
- **Rust:** writes up to 1024 bytes of text for each byte that the module was read
  from, and up to 256 for each in one line or function header, but 256 MiB of
  both in any case. A longer text is an error, `the text of the module is too
  large`, and leaves no output file. The named types, the attribute groups and
  the summary count as one line each. The values and types after the messages of
  the verifier have up to 256 MiB in all, and the rest of them is left out.
- **Reason:** ADR-0010 exception 3. C++ can write 256 MiB in a few seconds, so
  this also concerns modules between that and what C++ cannot finish: a constant
  of 1 MiB that 300 variables share is enough, if the file has less than 300 KiB.
- **Upstream:** not reported yet. Found in the audit for growth that is not linear.

## D-0054: constant vectors with very many lanes in all

- **Input:** `llvm-as` on `@v = global <4294967295 x i8> splat (i8 1)`, or bitcode
  that applies n constant operations to one vector of n lanes.
- **C++** (oracle at upstream b2a02fa0943d): makes every lane of every result. It
  keeps equal results once, but takes about 10 bytes for each lane of the splat,
  40 GB in all, and time that grows with the square of the bitcode for the
  operations.
- **Rust:** the folds of one module make up to 2^26 lanes, not counting the first
  256 of each vector, nor a splat that exists. After that a `splat` in text is an
  error, `the vectors of this module are too large`, and another expression stays
  as it is.
- **Reason:** ADR-0010 exception 3.
- **Upstream:** not reported yet. Found while porting `ConstantFold.cpp`.

## D-0055: old constants that have no value

- **Input:** bitcode, such as `rn_typed_bitcode.py OUT old_constant_cycle`, with a
  function that uses a constant which holds itself: `xor` of itself and 1. Or
  one, such as `old_constant_in_no_cfi`, that uses `no_cfi`,
  `dso_local_equivalent` or `ptrauth` of a constant expression that LLVM reads as
  an instruction, or an aggregate of such a one whose elements do not fit its
  type.
- **C++** (oracle at upstream d049f49a2665): `materializeValue` puts the first one
  on its work list again and again until there is no memory left. It comes to an
  `llvm_unreachable` for the wrappers, and to an assertion in `insertvalue` or
  `insertelement` for the aggregates.
- **Rust:** errors: `cyclic constant reference`, `a constant expression has an
  operand that is an instruction now` and `Incorrect element in an aggregate
  constant`. As in C++, a constant that nothing uses is no error.
- **Reason:** ADR-0010 exceptions 1 and 3.
- **Upstream:** not reported yet. Found while porting `materializeValue`.

## D-0056: a phi next to one that needs a block on the edge

- **Input:** bitcode, such as `rn_typed_bitcode.py OUT old_constant_repeated_edge`,
  in which both edges of a branch go to the same block. A phi there has the same
  constant for both, and a later phi has a constant expression that LLVM reads as
  an instruction.
- **C++** (oracle at upstream d049f49a2665): puts the instruction into a new block
  between the two and leaves out the second entry of the later phi, but not that
  of the phi before it: `phi i32 [ 1, %phi.constexpr ], [ 1, %phi.constexpr ]` in a
  block with one predecessor. `llvm-as` rejects it: `PHINode should have one entry
  for each predecessor of its parent basic block!`.
- **Rust:** one entry for the new block in every phi.
- **Reason:** ADR-0010 exception 2.
- **Upstream:** not reported yet. Found while porting `materializeValue`.

## D-0057: a debug record whose value needs instructions, before a phi

- **Input:** bitcode, such as `rn_typed_bitcode.py OUT
  old_constant_debug_value_and_phi`, in which a branch has a `#dbg_value` record
  of a constant expression that LLVM reads as an instruction, and the next block
  starts with a phi.
- **C++** (oracle at upstream d049f49a2665): reads the records of a terminator when
  the next block is the current one, so the instruction comes before the phi.
  `llvm-dis` then aborts, as it verifies a module with debug info: `PHI nodes not
  grouped at top of basic block!`.
- **Rust:** the instruction comes after the phis.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in a review of the port.

## D-0058: a "CG Profile" module flag whose value is not a node

- **Input:** `llvm-as` on
  ```llvm
  !llvm.module.flags = !{!0}
  !0 = !{i32 1, !"CG Profile", !""}
  ```
- **C++** (oracle at upstream 5fcf0e1e3fd1): the `Error` merge behavior accepts
  any value in `visitModuleFlag`'s switch, and the `"CG Profile"` branch then
  does `cast<MDNode>(Op->getOperand(2))`, which fails an assertion for a string,
  an integer and `null`. Without assertions, it reads the value as a node: the
  string and `null` crash `llvm-as`, and `i32 7` is accepted.
- **Rust:** leaves the entries alone when the value is not a node, so the
  module verifies. The `Append` and `AppendUnique` behaviors still reject a
  non-node value before the name is looked at, as in C++.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found while porting `visitModuleFlag`.

## D-0059: metadata operands that the verifier casts without a check

- **Input:** `llvm-as` on
  ```llvm
  define void @f(ptr %p) {
    %v = load i8, ptr %p, !range !0
    ret void
  }
  !0 = !{null, null}
  ```
  The same holds for a null operand in `!align`, `!dereferenceable`,
  `!nofpclass`, `!llvm.access.group`, `!annotation`, `!tbaa`,
  `!mem.cache_hint`, `!callee_type` and `!memprof`, in `llvm.errno.tbaa`, in an
  `append` or `require` module flag, and in the name of the flag that a
  `require` asks for; for a `!memprof` whose MemInfoBlock is no node; and for a
  `require-logical-pointer` flag that is no integer in a module with a
  `getelementptr` or an `alloca`.
- **C++** (oracle at upstream 5fcf0e1e3fd1): uses `dyn_cast`, `isa`, `cast` or
  `mdconst::extract` on the operand, which fail an assertion for null or a
  value of another kind. Without assertions, `llvm-as` crashes, apart from the
  `require-logical-pointer` flag, where a string counts as no flag.
- **Rust:** the operand is not what the check wants, so its error is the one for
  an operand of the wrong kind. A `require-logical-pointer` flag that is no
  integer asks for nothing.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in a review of the port.

## D-0060: metadata integers that do not fit in 64 bits

- **Input:** `llvm-as` on
  ```llvm
  !llvm.raw.sections = !{!0}
  !0 = !{!"s", i32 8, i128 18446744073709551616, !"d"}
  ```
  The same holds for the alignment of a raw section, the module flags
  `ptrauth-init-fini` and `amdgpu.xnack`, and the operand numbers of
  `!mem.cache_hint`.
- **C++** (oracle at upstream 5fcf0e1e3fd1): calls `getZExtValue`, which fails an
  assertion for a value with more than 64 bits. Without assertions, it takes
  the low 64 bits, which are 0 for 2^64: valid flags, and an alignment that is no
  power of two.
- **Rust:** checks the value itself: 2^64 is no valid flag, and an alignment that
  is a power of two.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in a review of the port.

## D-0061: verifier checks of operands that a call does not have

- **Input:** `llvm-as` on
  ```llvm
  declare void @llvm.donothing()
  define void @f(i32 %a, i32 inreg %b) {
    musttail call void @llvm.donothing()
    ret void
  }
  ```
  The same holds for a `gc.statepoint` with fewer arguments than it says, for a
  `gc.relocate` of a statepoint with no `gc-live` bundle and an index past its
  arguments, and for a `gc.relocate` whose token is from a funclet pad.
- **C++** (oracle at upstream 5fcf0e1e3fd1): reads the operand with the number of
  the parameter, past the operands of the call, or casts the token to a
  statepoint. Each fails an assertion. Without assertions, the `musttail` call
  and the relocation crash `llvm-as`; for the others it prints the errors
  below.
- **Rust:** the operand is not what the check wants. The errors are `cannot
  guarantee tail call due to mismatched ABI impacting function attributes` with
  only the call, `gc.statepoint call argument does not match wrapped function
  type`, `gc.statepoint number of transition arguments must be constant
  integer`, `gc.relocate: statepoint base index out of bounds`, and `gc relocate
  is incorrectly tied to the statepoint`.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in a review of the port.

## D-0062: a relocation in a function with an unknown collector

- **Input:** `llvm-as` on a `gc.relocate` in a function with `gc "other"`, where
  no collector of that name is registered.
- **C++** (oracle at upstream 5fcf0e1e3fd1): `getGCStrategy` looks the name up to
  ask whether the pointers are managed, and stops with `LLVM ERROR: unsupported
  GC: other`.
- **Rust:** nothing is known about the pointers of that collector, so this check
  does not fail, as for a collector whose strategy has no opinion.
- **Reason:** ADR-0010 exception 1.
- **Upstream:** not reported yet. Found in a review of the port.

## Closed

None yet.
