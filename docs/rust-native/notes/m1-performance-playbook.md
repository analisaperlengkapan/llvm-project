# M1 performance playbook and IR/bitcode format notes

> Moved verbatim from the Track B `AGENTS.md` (irhasar/llvm-project@071ae221,
> section "Performance playbook (M1 lessons)"). It is reference material for
> `rn-port` and `rn-perf-analyst`, not agent policy; the policy lives in
> `/AGENTS.md`. Version statements here describe the LLVM 19/23 oracles used
> before M0; the oracle is now the in-tree build (ADR-0003).

## Performance playbook (M1 lessons)

Track B must be faster than C++ on the migrated surface without a large LLVM
build. Optimize only after measuring the component, and keep every change
correctness-gated by `cargo test --workspace` and `tests/differential.sh`.

- Measure components separately: parse, print, bitcode read, bitcode write,
  assemble, and disassemble. `llvm-rust-bench` has modes for each; process
  startup and file I/O must be reported separately from in-process timings.
- Keep source text borrowed. Lexer tokens use `Cow<'a, str>` and consumed
  names are moved out of tokens instead of cloned. Quoted or escaped names may
  remain owned; do not add per-token `String` allocations back into the hot
  path.
- Avoid per-record and per-instruction heap allocation. Small bitcode records
  and instruction operands stay inline; tune inline capacity with
  measurements. Four inline operands beat two and eight on the M1 corpus
  because the larger inline forms hurt cache/RSS.
- Use dense IDs as vector-backed tables with a sentinel value, not `HashMap`,
  for type, global, function, constant, and local-value maps. Reserve hash
  maps for sparse or non-index keys.
- Use a fast non-cryptographic hasher (FNV-1a) for compiler-internal maps.
  This is a deliberate compiler trade-off; if a map is exposed to adversarial
  input, revisit hash-flooding risk and document the trust boundary.
- Share immutable abbreviation tables across blocks with `Arc` and
  copy-on-write. Do not clone an abbreviation vector for every block.
- Decode function bodies by iterating records by reference. Do not clone an
  entire body just to satisfy borrow checking.
- Move decoded instruction kinds into the instruction and compute any derived
  flags first. Borrow function parameter lists and local constant records
  instead of cloning them. Skip unnamed-slot assignment when every parameter,
  local, and block already has a name.
- Cache interned primitive types and named-type lookups in `TypeTable`; do not
  build an `Rc<str>` just to look up an existing named type. Keep the caches
  lazy and covered by the interning tests.
- Vector-aware type checks must inspect the element type, not just the top
  level: floating-point vector binops decode as FP ops, vector comparisons
  return a vector of `i1`, and vector `select` conditions are vector `i1`.
  Keep textual, verifier, reader, and writer paths in agreement.
- LLVM sync-scope IDs are `SingleThread = 0` and `System = 1`; a default
  `fence` uses `System` and prints without a `syncscope(...)` prefix. Do not
  write zero for the default, and reject unknown scope IDs instead of
  silently changing their meaning.
- Atomic load/store syntax places `syncscope(...)` after the pointer and
  before the ordering, unlike `fence`, where it precedes the ordering.
  Atomic loads reject `release`/`acq_rel`; atomic stores reject
  `acquire`/`acq_rel`; both require an explicit alignment. Encode them with
  bitcode codes 41/45 and keep the non-atomic 20/44 paths unchanged.
- `atomicrmw` syntax is `atomicrmw [volatile] <op> <ptrty> <ptr>, <valty>
  <val> [syncscope(...)] <ordering>, align N`; it rejects `unordered` and
  `not_atomic`. When alignment is omitted, use the value type's store size,
  matching LLVM's assembler. Bitcode code 59 is `[ptr, val, op,
  volatile, ordering, syncscope, align]` with LLVM's variable `pushValueAndType`
  encoding; operation codes are LLVM 19 `RMW_*` values 0..16.
- `cmpxchg` syntax is `cmpxchg [weak] [volatile] <ptrty> <ptr>, <ty> <cmp>,
  <ty> <new> [syncscope(...)] <success> <failure>, align N`; success rejects
  `unordered`/`not_atomic`, failure allows only `monotonic`, `acquire`, or
  `seq_cst`. Its result is a literal `{ ty, i1 }` struct. Bitcode code 46 is
  `[ptr, cmp, new, volatile, success, syncscope, failure, weak, align]`.
  LLVM 19 accepts a failure ordering stronger than success, so do not add a
  strength comparison that the oracle does not enforce.
- Constant expressions use `CST_CODE_CE_GEP = 32` and
  `CST_CODE_CE_CAST = 11`. A GEP record is
  `[source_ty, flags, ptr_ty, ptr, index_ty, index, ...]`; flags bit 0 is
  `inbounds`, bit 1 is `nusw`, and bit 2 is `nuw`. LLVM 19 spells textual
  `inbounds` as flags 3, so write 3 and accept 0, 1, or 3. Cast opcodes use
  the bitcode `CAST_*` values, not the instruction enum values. Resolve
  nested forward global/function references inside constant expressions
  before verification and bitcode emission.
- `va_arg` uses `FUNC_CODE_INST_VAARG = 23` with the fixed record
  `[valistty, valist, instty]`. The value is a plain relative value, not a
  `pushValueAndType` pair, because its type is already in slot 0. The list
  operand must be a pointer; the result type is `instty`.
- `blockaddress` uses `CST_CODE_BLOCKADDRESS = 21` with
  `[function_ty, function_value, block_index]`. It can appear in the
  module-level constants block or a function-local constants block. Decode
  module-level constants in one pass: add the constant, then queue its ID for
  block resolution after all function bodies are read. Only function-local
  constants preallocate slots, because local aggregates may reference a later
  local constant. Preallocating every module constant just to support
  blockaddress cost about 5% on a 50k-global module. The function value must
  resolve to a `Function`, not a global wrapper.
- `indirectbr` uses `FUNC_CODE_INST_INDIRECTBR = 31` with
  `[opty, address, bb0, bb1, ...]`. The address is a relative value; the
  destinations are absolute basic-block indices, not value IDs. An empty
  destination list is valid in LLVM 19.
- `FUNC_CODE_BLOCKADDR_USERS = 60` is a lazy-loading hint emitted after the
  terminator of a function whose blocks are referenced by `blockaddress`.
  Ignore it in the function body reader; treating it as an instruction fails
  with "instruction after the last block".
- `callbr` uses `FUNC_CODE_INST_CALLBR = 57` with `[attr, flags, default_dest,
  num_indirect, dest..., fty, callee, args...]`. The destinations are absolute
  block indices, and flags bit 15 (`CALL_EXPLICIT_TYPE`) must be set. Its
  result type comes from `fty`. The verifier requires a non-empty indirect
  destination list, an inline-asm callee, and label operands that match the
  destinations.
- `invoke` uses `FUNC_CODE_INST_INVOKE = 13` with `[attr, flags, normal_dest,
  unwind_dest, fty, callee, args...]`. Both destinations are absolute block
  indices and flags bit 13 (`CALL_EXPLICIT_TYPE`) must be set. Unlike `call`,
  the destinations come before the function type.
- `resume` uses `FUNC_CODE_INST_RESUME = 39` with a single `getValueTypePair`
  operand. `landingpad` uses `FUNC_CODE_INST_LANDINGPAD = 47` with
  `[ty, cleanup, num_clauses, kind0, value0, ...]`; kind 0 is `catch`, 1 is
  `filter`. The legacy `LANDINGPAD_OLD = 40` record inserts a value before the
  cleanup flag and is accepted on read.
- Windows funclets use `CLEANUPRET = 48` (`[pad]` or `[pad, unwind_bb]`),
  `CATCHRET = 49` (`[pad, successor_bb]`), `CATCHPAD = 50` and
  `CLEANUPPAD = 51` (`[parent_pad, num_args, typed args...]`), and
  `CATCHSWITCH = 52` (`[parent_pad, num_handlers, handler_bb...,
  unwind_bb?]`). The parent pad is a relative value; handlers and unwind
  destinations are absolute basic-block indices. `catchswitch` requires at
  least one handler, and `catchret` has no unwind destination.
- A funclet parent of `none` is the `token` null constant. LLVM 19 always
  writes that constant into the module constants block, so the writer adds it
  when any pad has no parent and numbers it before the function body. Textual
  `catchret`/`cleanupret` print the pad without its `token` type, unlike the
  typed arguments of `catchpad` and `cleanuppad`.
- The function record personality operand is index 16, after prologue (12),
  DLL storage (13), comdat (14), and prefix data (15). Writing it at index 15
  makes C++ `llvm-dis` print `prefix ptr @personality` instead of
  `personality`. The operand is `value_id + 1`, with zero meaning absent.
- Textual `landingpad` clauses and the `to`/`unwind` labels of `invoke` and
  `callbr` may start on a new line in C++ pretty output. Skip EOL tokens before
  `cleanup`, each clause, and each label.
- Inline asm uses `CST_CODE_INLINEASM = 30` with `[fty, flags, asm_len,
  asm_bytes..., constraint_len, constraint_bytes...]`; flags are sideeffect
  (1), alignstack (2), inteldialect (4), and unwind (8). Textual inline asm
  spells only the return type before `asm`, so infer the function type after
  parsing the argument list and patch the constant. Keep the asm and
  constraint strings as bytes; they need not be UTF-8.
- LLVM abbreviations may contain a zero-width `Fixed(0)` field, for example
  `SimpleGVarAbbrev` when the module has no alignment. `BitReader::read_bits`
  must return zero for width 0 without consuming bits, not reject the field.
- Consume parser tokens with `take` when the current token is always advanced.
  Do not clone `TokenKind` in type or constant parsing; `CStr` payloads are
  heap vectors and cloning them is avoidable.
- In the printer, write names and quoted byte strings directly into the output
  buffer. Do not allocate a temporary `String` per global/function reference,
  a `Vec` per call attribute partition, or a `format!` per escaped byte.
  Format decimal constants with a small integer formatter.
- Ordered ID lists have unique keys: preallocate the result and use
  `sort_unstable_by_key` instead of a stable sort.
- Short-lived CLI tools may skip arena teardown with `process::exit(0)` after
  flushing output. Never do this in library code or tests.
- Do not keep unhelpful preallocation or cache tweaks. Measure both throughput
  and RSS; revert changes that only add memory or do not move the median.
- For M1 performance claims use `taskset -c 0`, 11 runs after 3 warmups, the
  same corpus for both sides, and the same C++-produced bitcode for both
  disassemblers. Report median, min-max, and peak RSS.
- For M1 parser/printer/bitcode, report throughput and memory only and label
  them as such. A full performance claim still needs generated-code quality
  once codegen exists; never turn M1 numbers into an LLVM parity claim.

### M1 performance baseline (2026-11-27)

Corpus: 1000 functions, 1,104,987 bytes, LLVM 19.1.7, `taskset -c 0`, 11 runs
after 3 warmups.

| Tool | Median | Min-max | Peak RSS |
| --- | ---: | ---: | ---: |
| `llvm-as` (C++) | 63.4 ms | 61.8-73.9 ms | 60.5 MiB |
| `llvm-as-rust` | 24.4 ms | 24.0-25.1 ms | 14.8 MiB |
| `llvm-dis` (C++) on C++ bitcode | 51.8 ms | 50.1-52.1 ms | 58.3 MiB |
| `llvm-dis-rust` on C++ bitcode | 25.2 ms | 24.9-26.0 ms | 19.2 MiB |

In-process component medians: parse 12.21 ms, print 3.59 ms, bitcode write
4.26 ms, bitcode read 8.57 ms, assemble 15.56 ms, disassemble 12.20 ms, verify
12.25 ms. The optimization audit reduced parse from 8.48 ms, read from 6.66 ms,
print from 2.35 ms, and disassemble from 8.98 ms on the earlier corpus; the
current corpus adds vector operations and atomic load/store, so its absolute
component times are larger. Regression target: do not regress these medians
beyond noise; investigate any consistent slowdown before adding features.

Post-`atomicrmw`/`cmpxchg` spot check: assembly was 63.8 ms C++ / 24.6 ms Rust
and disassembly 50.5 ms / 25.2 ms, with peak RSS 60.6/14.7 MiB and
58.1/19.2 MiB. Those are within noise of the baseline, so the new instruction
arms did not move throughput or memory.

Post-constant-expression spot check: assembly was 62.9 ms C++ / 25.1 ms Rust
and disassembly 51.1 ms / 25.1 ms, with peak RSS 60.6/14.8 MiB and
58.3/19.5 MiB. Also within noise.

Post-`va_arg` spot check on the 1,170,987-byte corpus with one `va_arg` per
function: assembly was 66.5 ms C++ / 26.7 ms Rust and disassembly 54.0 ms /
27.4 ms, with peak RSS 60.8/15.0 MiB and 58.5/21.2 MiB. The larger corpus
raises absolute times; the assembly ratio stayed at 2.5x and disassembly at
2.0x.

Post-`blockaddress`/`indirectbr` spot check on the 1,308,925-byte corpus with a
dispatch block and one blockaddress constant per function: assembly was 72.3 ms
C++ / 31.4 ms Rust and disassembly 59.9 ms / 34.0 ms, with peak RSS
62.0/16.4 MiB and 59.4/26.1 MiB. Rust stayed at 2.3x assembly and 1.8x
disassembly throughput with lower RSS.

Post-`callbr`/inline-asm check: on the same 1,308,925-byte corpus (11 runs, 3
warmups), assembly was 73.3 ms C++ / 32.6 ms Rust and disassembly 62.0 ms /
34.6 ms, with peak RSS 61.9/18.1 MiB and 59.6/27.9 MiB. A separate
178,890-byte corpus with 1000 `callbr` functions measured assembly 26.8 ms C++
/ 7.9 ms Rust and disassembly 23.9 ms / 8.2 ms, with peak RSS 54.3/14.1 MiB
and 53.5/14.1 MiB. The new terminator therefore keeps Rust at about 3x
throughput on a callbr-heavy input while using about 3.8x less memory.

Post-`invoke`/`landingpad`/`resume` check: on a 276,955-byte corpus with 1000
exception-handling functions (11 runs, 3 warmups), assembly was 28.6 ms C++ /
7.7 ms Rust and disassembly 25.7 ms / 7.4 ms, with peak RSS 54.5/14.9 MiB and
53.6/14.9 MiB. The same mixed 1,308,925-byte corpus stayed at 73.4/33.3 ms
assembly and 59.3/34.2 ms disassembly, so the new records did not regress the
existing path. Rust remains about 3.7x faster with 3.6x less memory on the
exception-heavy input.

Post-Windows-funclet check: on a 543,977-byte corpus with 1000 functions that
mix `invoke`, `catchswitch`, two `catchpad`/`catchret` handlers, and a
`cleanuppad`/`cleanupret` (7 runs, 2 warmups), assembly was 41.0 ms C++ /
13.1 ms Rust and disassembly 34.9 ms / 12.5 ms, with peak RSS 55.6/15.0 MiB
and 55.1/15.0 MiB. Rust is about 3x faster with 3.7x less memory on this input.
The mixed and legacy-EH corpora stayed at 77.9/36.4 ms and 64.4/37.8 ms for
assembly/disassembly and 29.2/7.8 ms and 26.4/7.7 ms respectively, so the new
records did not regress existing paths.

The absolute jump from the earlier 26.7/27.4 ms Rust numbers is corpus growth,
not a code regression: a 25-pair A/B on the identical 1,170,987-byte corpus
measured assembly 26.86 -> 26.95 ms (+0.3%) and disassembly stayed at about
28.2 ms. A constants-heavy 50k-global module did expose a real regression from
preallocating every module constant for blockaddress: read 23.8 -> 25.0 ms
(+5.0%) and disassemble 28.4 -> 30.0 ms (+5.8%). Restoring single-pass module
constants with deferred blockaddress IDs removed it; the 25-pair A/B then
measured read -0.7% and disassemble -1.5%. The slice also fixed a reader bug
that only appeared with unaligned globals: zero-width abbreviation fields must
decode as zero.

Performance lesson: a full-file `Vec<Token>` retained 354k tokens at 48 bytes
each (552k capacity) and dominated peak RSS and page-fault time. The parser now
lexes through a two-token streaming window. Internal parse CPU rose about 1 ms,
but process assembly fell from 33.5 ms to 24.4 ms and peak RSS from 26.0 MiB
to 14.8 MiB. Compare on the same corpus before calling a ratio change a
regression: adding atomic load/store made the corpus 13.8% larger, which moved
the ratio while per-byte work improved. A naive 64-bit load fast path in
`BitReader::read_bits` was measured slower than the byte loop; do not replace
the loop without a component-level win.

Alias and ifunc lesson: LLVM orders global values as variables, functions,
aliases, then ifuncs, and the printer groups them the same way. The ALIAS
record carries thirteen operands (including thread-local, unnamed-address, and
DSO fields); the IFUNC record carries only ten and puts DSO locality where an
alias has the DLL storage class, so sharing one decoder reads an ifunc as
thread-local. Hidden and protected visibility imply `dso_local` in bitcode, but
the printer suppresses the redundant keyword; the parser now sets the flag
implicitly so a Rust-written module matches the C++ record. Constant-expression
aliasees are self-typed in text, so the printer omits the pointer type and the
parser must accept that form.

Post-alias check: on a 261,725-byte mixed corpus with 200 functions (11 runs,
3 warmups, `taskset -c 0`), assembly was 26.5 ms C++ / 8.1 ms Rust and
disassembly 23.0 ms / 7.9 ms, with peak RSS 54.1/15.2 MiB and 53.5/15.2 MiB.
Rust is 3.3x faster at assembly and 2.9x at disassembly with 3.6x less memory;
alias support did not regress the existing path.

COMDAT lesson: `MODULE_CODE_COMDAT = 12` carries `[name_offset, name_len,
selection_kind]`, and the kind codes are `any=1`, `exactmatch=2`, `largest=3`,
`nodeduplicate=4`, `samesize=5`. LLVM drops declared-but-unreferenced comdats
from bitcode and from text output, so the writer numbers only referenced
comdats; global and function references are one-based and zero means none.
Global references use record operand 13 and functions operand 14, immediately
before the attribute-list and DSO slots. LLVM prints comdats in StringMap
order, not source or alphabetical order; the Rust core prints them in first-use
module order, which is deterministic and round-trips. A reference whose name
equals the global value's name prints as bare `comdat`; otherwise it prints
`comdat($name)`. The verifier rejects comdat references to declarations,
`common` globals, and undefined comdat names; the parser rejects comdat on
aliases and ifuncs, matching the C++ "unknown alias or ifunc property" error.
Global trailing properties print canonically as section, comdat, then align;
moving align after section fixed an existing divergence in the TLS global test.

Post-COMDAT check: same 1000-function mixed corpus, now 1,308,925 bytes, 11
runs after 3 warmups with `taskset -c 0`: assembly 75.0 ms C++ / 33.6 ms Rust,
disassembly 61.2 ms / 35.7 ms, peak RSS 60.9/18.2 MiB and 58.4/28.0 MiB. Rust
remains 2.2x faster at assembly and 1.7x at disassembly with 3.3x and 2.1x less
memory. Treat absolute times as machine-dependent; the ratio is the claim.

Track B optimization pass, LLVM 19.1.7 oracle, 3 warmups and 11-15 measured
runs with `taskset -c 0`, medians:

- Empty input floor: C++ `llvm-as` 13.6 ms / 50.1 MiB, `llvm-dis` 13.5 ms /
  49.9 MiB. Rust tools 1.0/0.9 ms and 16.0 MiB. Most C++ cost on small inputs
  is process startup, not parsing.
- 1.31 MB text corpus: assembly 71.5 -> 31.7 ms, disassembly 60.2 -> 24.6 ms;
  peak RSS 60.2 -> 15.9 MiB and 57.8 -> 17.2 MiB.
- 6.6 MB text corpus: assembly 544.7 -> 246.2 ms, disassembly 417.2 -> 216.2 ms;
  peak RSS 151.8 -> 95.2 MiB and 126.0 -> 131.4 MiB.
- Post-layout and streaming pass on the same 6.6 MB corpus, pinned to one CPU:
  assembly 607.8 -> 239.2 ms, disassembly 451.2 -> 180.3 ms; peak RSS 151.4 ->
  81.9 MiB and 126.1 -> 76.1 MiB. Rust is now ahead on wall time, user CPU,
  page faults, and peak RSS for both directions at every tested size.

Lessons from this pass:

1. Do not keep the decoded bitstream alive while building the module. The
   `ModuleStream` API scans only the top-level prelude, records the module
   position, and replays the module block one item at a time; the full block
   tree is never built. Child function blocks are dropped after each read.
   Consuming the block tree first cut 1.3 MB disassembly peak RSS from 26.4 to
   16.6 MiB; full streaming then cut the 6.6 MB case from 131.4 to 76.1 MiB.
2. A no-free bump allocator is a loss for these one-shot tools. It removes
   `free` cost but also removes reuse of parser and bitstream temporaries:
   measured 41.5 MiB / 41 ms versus 26.4 MiB / 33 ms. Keep the system allocator.
3. Print directly. `write_type` and `push_str` avoid `core::fmt` for scalar
   types, opcodes, predicates, alignments, and indices; this saved about 1.5 ms
   of disassembly. Keep `Display` implementations for diagnostics only.
4. Function-local constants need raw, non-uniqued slots. Reserving them with
   `add_constant(Constant::new(ty, Null))` uniques every slot to one `ConstId`,
   so all local integers collapse to the last value. Large modules then print
   wrong constants without any error. Use `add_constant_slot`; the regression
   test is `function_local_constants_reserve_distinct_slots`.
5. Blockaddress constants must stay un-uniqued until their function and block
   are resolved. Their placeholder payload is identical for every record.
6. Increasing `INLINE_OPERANDS` from 4 to 8 or 12 trades heap allocations for
   larger records. It helps parser instructions slightly but raises RSS and page
   faults at process level; no net win.
7. `Vec` versus `VecDeque` for the two-token lookahead is noise. Keep the
   simpler deque implementation.
8. CPU and memory advantages scale differently. At 6.6 MB Rust uses 2.4-2.5x
   less user CPU, but peak RSS is only 1.6x lower for assembly and about equal
   for disassembly. Report both, and do not claim a fixed multiplier.
9. Keep `InstKind` small. `Instruction` was 128 bytes because `CallBr` alone
   was 120 bytes. Boxing the shared call payload (`CallData`), `CmpXchgData`,
   and `InsertValueData` reduced `InstKind` from 120 to 48 bytes and
   `Instruction` from 128 to 56 bytes. The 6.6 MB assembly peak RSS fell from
   95.2 to 81.9 MiB. `instruction_layout_stays_compact` guards the layout.
10. Streaming the bitstream is the decisive disassembly win. It removed the
    retained `Block`/`Item`/`Record` tree, cut 6.6 MB disassembly wall time
    from 216.2 to 180.3 ms and peak RSS from 131.4 to 76.1 MiB, and reduced
    minor faults from 35k to 21k. The reader still pre-scans the module records
    for the target triple and parses the `BLOCKINFO` child once, then skips it
    during replay so abbreviations are not duplicated.
11. Keep what few instructions have out of `Instruction`. The `!dbg` node,
    the other attachments and the debug records live in
    `Function::inst_metadata`, by `InstId`, and a function without metadata
    allocates none of it, so `Instruction` is its `InstKind` alone. A pass
    that only reads or strips metadata iterates `InstMetadata::ids`; a hot
    loop reads an instruction's metadata once, with `InstMetadata::get`,
    since each lookup costs a bounds check or two. The commit that made the
    change records the measurements.
12. Store the most common metadata node inline. `DILocation` is about half
    of the nodes in a module with debug info, and as a boxed `DebugNode`,
    which is sized for `DISubprogram`, each one cost a 128-byte allocation.
    `Metadata::Location` keeps it in the 32-byte entry every metadata node
    already takes, and `metadata_layout_stays_compact` guards both sizes.
    Code that walks debug nodes must handle `Metadata::Location` next to
    `Metadata::Debug`: the compiler flags an exhaustive `match`, but not
    `matches!` or a `_` arm. The commit that made the change records the
    measurements.

Before merging a performance change: capture the component baseline, make the
change, run `cargo test --workspace` and `tests/differential.sh`, rerun the
11-run/3-warmup benchmark, compare median and peak RSS, and keep the change
only when correctness passes and the hot component improves.

