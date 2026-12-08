# llvm-rust

Track B workspace for a Rust-native LLVM core. This directory is not built by
the default LLVM CMake build and is not wired into `LLVM_ENABLE_RUST_*`.

Read `../RUST_LLVM_TRACK_B.md` and `../AGENTS.md` before adding code.

## M1 scope

The M1 slice is implemented; it is not an empty workspace proposal. It
contains a Cargo workspace, the `support`, `ir`, `bitcode`, and `tools`
crates, and runnable `llvm-as-rust`/`llvm-dis-rust` binaries. The M1
feasibility review is still open because generated-code evidence and the
upstream test suite are not available yet.

The remaining M1 steps are:

1. Keep the textual IR parser/printer and bitcode reader/writer in
   differential agreement with the C++ oracle.
2. Expand the corpus until the unsupported-feature list is the only gap.
3. Record build and runtime metrics, then hold the M1 feasibility review.

Do not start with MC, CodeGen, or the target backends.

## Executable slice

The workspace is not an empty proposal. `crates/tools` builds three runnable
binaries over the same parser, verifier, printer, and bitcode crates:

- `llvm-as-rust` reads textual IR, verifies it, and writes bitcode.
- `llvm-dis-rust` reads bitcode and writes textual IR.
- `llvm-rust-bench` drives lex, parse, print, assemble, and bitcode modes for
  local measurements.

Both file tools accept an input path or stdin and `-o PATH` (or `-o -`/no `-o`
for stdout). `llvm-as-rust` runs the verifier before writing, so the executable
compatibility surface is part of the M1 slice rather than a later add-on.

## Planned layout

```text
crates/
  support/
  ir/
  bitcode/
  mc/
  object/
  x86/
  tools/
tests/
```

## Status: M1 vertical slice

The M1 spike is implemented and differential-tested against LLVM 23.1.8.

- `support`: arena, error, diagnostics.
- `ir`: textual parser, printer, verifier; module/globals/functions; integer,
  floating-point, pointer, array, vector, struct, function, and opaque types;
  TLS models, sections, function alignment, wide integers, per-kind
  floating-point hex and width-checked `f0x` bit-pattern literals, and
  IEEE/x86/PPC special literals (`inf`, `qnan`, `snan(payload)`,
  `nan(payload)`); binary/unary, vector arithmetic and vector
  comparisons, `icmp`/`fcmp`, `alloca`, `load`, `store`, `getelementptr`,
  `call`, `phi`, vector `select`, `shufflevector` including scalable operands
  and masks, `splat` constants with C++ canonicalization, LLVM 23 `bN` byte
  types with nonzero-width validation, atomic byte and byte-vector loads and
  stores with power-of-two access sizes, `icmp samesign`, `atomicrmw
  elementwise`, `captures` and
  `denormal_fpenv` attributes, C-style comments, signed hexadecimal
  floating-point literals, `freeze`, `fence` with
  system and single-thread sync scopes, atomic `load`/`store` with orderings
  and sync scopes, `atomicrmw`, `cmpxchg`, `va_arg`, `indirectbr`, inline asm
  constants, the `callbr` asm-goto terminator, `invoke`, `landingpad`,
  `resume`, `catchswitch`, `catchpad`, `cleanuppad`, `catchret`, and
  `cleanupret` with the `personality` function attribute, casts including
  `ptrtoaddr` and fast-math flags on floating-point casts, `ret`, `br`,
  `condbr`, `switch`, `unreachable`, plus `blockaddress` constants that target
  named or numbered blocks in the same or another function. Function,
  declaration, call, and invoke signatures accept `riscv_vls_cc(N)` for the
  twelve RISC-V vector-length calling conventions and print them back.
  Unnamed values and blocks share one
  numbering sequence, and `phi` accepts forward and self references.
  `local_unnamed_addr` and `unnamed_addr` are distinct on globals and
  functions. Forward global/function constants and instruction operands are
  resolved after parsing. Globals, aliases, ifuncs, and functions are emitted
  in definition order within their group; the module printer and bitcode
  writer use LLVM's variable, alias, ifunc, then function ordering. Aliases
  and ifuncs accept weak/hidden/protected linkage and visibility, and
  constant-expression aliasees print without a redundant pointer type.
  Empty and unquoted numeric symbol names are canonicalized to LLVM
  unnamed slots (`@0`, `@1`, ...); quoted numeric names such as `@"0"` stay
  named, and slots are renumbered in the printer's global-then-function
  emission order. Global variables and aliases preserve `partition` strings;
  variables also preserve `code_model` and the LLVM 19 global sanitizer flags
  (`no_sanitize_address`, `no_sanitize_hwaddress`, `sanitize_memtag`, and
  `sanitize_address_dyninit`). These properties print in LLVM's canonical
  section, partition, code model, sanitizer, comdat, then align order. Nonzero
  global and pointer address spaces are rejected explicitly instead of being
  dropped. C-style block comments may touch a preceding numeric literal.
  Half and bfloat literals round directly from binary64 without narrowing
  through `f32`; tiny half inputs return signed zero instead of shifting by
  more than 63 bits. Hexadecimal floats round once at the destination width,
  decimal wide literals convert into the target format instead of storing
  binary64 bits, and signaling payloads clear the quiet bit. Float, half,
  bfloat, and exactly representable wide constants print in LLVM's canonical
  six-significant-digit decimal form; other bit patterns print as `f0x` hex.
  Special values use LLVM's `+inf`, `-qnan`, `+snan(0x...)`, and
  `+nan(0x...)` spellings only when reparsing the spelling reproduces the
  original bits; lossy PPC spellings fall back to `f0x`.
- `bitcode`: LLVM bitstream writer and reader covering the module, type,
  constants, function, value-symbol-table, string-table, metadata, and
  `PARAMATTR`/`PARAMATTR_GROUP` blocks, including `ALIAS` and `IFUNC` records.
  The reader handles abbreviations and block-info abbreviations emitted by
  LLVM 19. The writer emits per-block fixed-width abbreviations for repeated
  record shapes and Char6 value-symbol names, falling back to raw records when
  a field is wider than 32 bits or a name is outside the Char6 alphabet. The
  writer deduplicates attribute groups and lists. The reader interns a default
  pointer type when the on-disk type table has none, so direct calls do not
  require a pointer type record.
- `bitcode` attributes: return, parameter, function, call-site, and
  argument-indexed call-site attributes; `#N` group references; common enum
  attributes (`noundef`, `signext`, `zeroext`, `nonnull`, `noalias`, `inreg`,
  `nounwind`, `noreturn`, `willreturn`, `nofree`, `nosync`, `norecurse`,
  `cold`, `hot`, `optnone`, `alwaysinline`, `noinline`, `inlinehint`, and the
  rest of the legacy enum table); integer attributes (`align`, `alignstack`,
  `allocsize`, `allockind`, `allocalign`, `allocptr`, `vscale_range`,
  `dereferenceable`, `dereferenceable_or_null`); type attributes (`byval`,
  `byref`, `sret`, `inalloca`, `preallocated`, `elementtype`); LLVM 19
  `writable`, constant-range `range(iN lo, hi)` up to 128 bits, and
  constant-range-list `initializes((lo, hi), ...)` parameter attributes;
  string
  attributes such as `"frame-pointer"="all"` with raw non-UTF-8 bytes; and
  `memory(none|read|write)` plus the legacy
  `readnone`/`readonly`/`writeonly` spellings. Type attributes are parsed as
  real types, so quoted names such as `byval(%"a b")` and type-only arguments
  such as `byval([8 x i8])` resolve correctly. Group-only spellings such as
  `align=16` and `alignstack=16` are preserved in printed groups and expanded
  for bitcode encoding. The reader canonicalizes the legacy memory enum values
  to `memory(none|read|write)` only at function scope; parameter and return
  attributes keep `readnone`/`readonly`/`writeonly`, which LLVM accepts there.
  Multiple function alignment groups are merged in order, with the last value
  winning and no `align` left in the function attribute list. Attribute
  groups and lists are shared through `Arc`, so declarations that reference
  the same list do not copy it; the memory budget is charged once for the
  stored group, not once per referencing declaration. Lists that repeat a
  slot are merged once with LLVM's last-wins rule for the same attribute kind
  or string key, and call-site attribute lists use the same shared
  representation. Repeated numbered groups merge by key in the target-aware
  path; legacy memory spellings are resolved to one modern `memory(...)` key
  per group definition before the later definition replaces it, so a later
  `memory(read)` cannot leave an earlier `readnone` in place. The `memory(...)`
  grammar is parsed and validated by the shared IR attribute module before
  legacy precedence runs, so a malformed clause such as `memory(raed)` is
  rejected even when a legacy flag would otherwise mask it. The bitcode layer
  reuses the same syntax parser and applies only format-specific checks.
  Numbered groups apply after inline attributes, so a scoped group can
  override an inline flag. Modern memory uses LLVM 23's version-2
  six-location encoding: argument, inaccessible, errno, other, and both
  target-memory locations. Explicit `errnomem:` and `target_mem*:` clauses
  survive text, bitcode, and disassembly on every target, and a default
  access kind fills errno and target memory as LLVM does. The reader still
  accepts unversioned and version-1 records, upgrading their errno and
  AArch64 target fields the same way LLVM 23 does. Parameter and return
  `readnone`/`readonly`/`writeonly` remain distinct flags. `allocsize` and
  `vscale_range` are parsed as canonical integer attributes and encoded in
  LLVM 19's packed 32-bit pair form; arguments that do not fit in 32 bits are
  rejected instead of truncated. Single-argument `allocsize` uses LLVM's
  all-ones count sentinel and prints without the omitted index, while a
  single `vscale_range` bound expands to an exact range. Hexadecimal integer
  arguments are accepted inside attributes only, so identifiers such as
  `u0xA` remain valid block labels. Wrapped attributes, function and call-site
  allocsize parameter bounds, duplicate allocsize indices, and invalid vscale
  bounds are rejected or normalized like LLVM. Attribute groups are merged
  with inline-first, last-group-wins precedence before verification. A zero
  `vscale_range` is treated as absent by the same predicate in the parser,
  verifier, and bitcode merger, and an absent range never replaces a real one
  inside a repeated group.
- `metadata`: module-level `!"..."` byte strings, typed values, uniqued and
  distinct nodes, and named metadata round-trip through text and bitcode.
  Escaped metadata identifiers are decoded before interning and re-encoded
  with LLVM's `\XX` rules, so `!llvm\2Emodule.flags` and names containing
  spaces keep their identity. Metadata strings preserve arbitrary bytes,
  including non-UTF-8 and NUL, and multiline tuples are accepted. Trailing
  commas are rejected, unrooted definitions keep record order, inline tuples
  are numbered, and quoted metadata call arguments are preserved through text
  and bitcode. Call operands and named-metadata root lists use LLVM's
  zero-based metadata value IDs, while numbered node references inside
  metadata records are one-based. Function metadata IDs are reset to the
  module prefix for each function body, so two functions cannot share a
  local metadata slot. Numbered strings, equivalent inline and numbered
  children, one-operand self-references, cyclic tuples, and identical
  aggregate metadata values are canonicalized without collapsing distinct
  identities. Equivalent tuples that reference the same forward node share
  before substitution; if the result is self-referential it becomes one
  distinct node, matching LLVM. After forward references resolve, non-distinct
  acyclic tuples are uniqued by their resolved operands even when one operand
  was written before and another after its definition, so two named roots that
  surround the same shared child point at one node. This pass starts from every
  candidate node and requeues only parents whose canonical child changes, so
  parent-first chains do not rescan the whole metadata arena once per layer.
  Rekeying a tuple removes its previous key from the lookup index, and merging
  a child moves its parent dependencies to the surviving representative so a
  later redirect still requeues them. Both maps therefore keep one key per live
  representative, even when a wide tuple is rekeyed once per chain layer.
  Named struct definitions referenced only by metadata are printed. The reader accepts LLVM 19 bulk
  `METADATA_STRINGS`, `METADATA_VALUE`,
  `METADATA_NODE`, `METADATA_DISTINCT_NODE`, `METADATA_NAME`, and
  `METADATA_NAMED_NODE` records, resolves forward node references, rejects
  corrupt string-count tables, and numbers nodes depth-first from named
  roots like `CreateMetadataSlot`. Instruction metadata attachments parse,
  print, and round-trip through text and bitcode. Attachment records use
  LLVM's zero-based metadata IDs even though numbered operands inside metadata
  nodes are one-based, and attachment nodes are numbered before unrooted
  definitions so Rust and C++ disassembly agree. Function definitions and
  global variables also carry metadata attachments through text and bitcode;
  declaration attachments use LLVM's `METADATA_GLOBAL_DECL_ATTACHMENT`
  records. Debug-info records are covered separately below.
- `constants`: `getelementptr` and cast constant expressions, including
  `inbounds` GEPs, pointer-to-integer, integer-to-pointer, and
  pointer-to-address (`ptrtoaddr`) casts, nested
  expressions, and forward global references. `no_cfi` and
  `dso_local_equivalent` are represented and carried through the LLVM 19
  `NO_CFI` and `DSO_LOCAL_EQUIVALENT` records. The bitcode reader and writer
  use LLVM 19 `CE_GEP` and `CE_CAST` records and preserve the GEP `inbounds`
  flag. `extractelement`, `insertelement`, and `shufflevector` constants fold
  during parsing exactly as LLVM 19 folds them: literal lanes select or replace
  elements, `zeroinitializer` produces the scalar zero for integer,
  floating-point, and pointer elements, `undef` and `poison` propagate lane by
  lane, and an out-of-range or undefined insertion/extraction index produces
  poison. An extraction that LLVM cannot fold, such as an out-of-range lane of
  a scalable `zeroinitializer`, is preserved as an `extractelement` constant
  expression through text and the LLVM 19 `CE_EXTRACTELT` record. A
  `shufflevector` mask that selects outside the concatenated input
  is rejected, matching LLVM's verifier. Wide floating-point constants
  (`fp128`, `x86_fp80`, and `ppc_fp128`) parse from their `0xL`, `0xK`, and
  `0xM` hexadecimal forms plus `f0x` bit patterns, preserve special values and
  NaN payloads, and round-trip through text and bitcode with LLVM's word order
  for each kind.
- `tools`: `llvm-as-rust`, `llvm-dis-rust`, and `llvm-rust-bench`.

Half and bfloat conversion handles subnormals, infinities, quiet NaNs, and
signaling NaNs with round-to-nearest-even; float printing preserves signaling
NaN payloads. `CST_DATA` records use float constants when their element type
is floating-point, and function addresses in operands and constants use
pointer type rather than the function signature. Section, source filename,
triple, data layout, and symbol names must be valid UTF-8 in bitcode and are
rejected otherwise instead of being lossily rewritten.

Debug-info records and function-local metadata are covered for the node kinds
listed above, including `DIArgList` value lists, `DICompositeType` class,
structure, union, and enumeration nodes, `DISubrange` array bounds,
`DIEnumerator` values, `DIDerivedType` pointer, typedef, qualifier, and member
nodes, `DIGlobalVariable`/`DIGlobalVariableExpression` global records, and
`DINamespace`/`DIImportedEntity` scope records, `DIMacro`/`DIMacroFile`
preprocessor records, and `DITemplateTypeParameter`/`DITemplateValueParameter`
template nodes. Legacy
`llvm.dbg.declare/value/addr/assign/label` intrinsics are upgraded to debug
records and their declarations are dropped, matching LLVM 19. The remaining
specialized debug nodes (for example Objective-C property, common-block,
module, and string-type nodes) are still gaps. LLVM 19 removed `select`, `icmp`, and `fcmp` constant expressions;
the parser rejects them instead of silently accepting a legacy form. MC,
object, X86, and codegen are still out of scope.

## Commands

```sh
cargo fmt --check
cargo test --workspace
cargo build --release --workspace
cargo build --profile dist --workspace   # release-candidate measurements
```

Use a separate target directory when comparing build profiles:

```sh
CARGO_TARGET_DIR=/tmp/llvm-rust-target cargo build --release
```

Differential check against the C++ oracle (uses an installed LLVM 23+, never
builds LLVM):

```sh
# Auto-detect a complete LLVM 23+ oracle.
./tests/differential.sh

# Force a specific oracle:
LLVM_BIN=/usr/lib/llvm-23/bin ./tests/differential.sh

# Explicit version-2 oracle (must also be LLVM 23+):
LLVM_BIN=/usr/lib/llvm-23/bin \
LLVM_V2_BIN=/usr/lib/llvm-23/bin \
./tests/differential.sh
```

Install a prebuilt LLVM 23 oracle from `apt.llvm.org`; do not build LLVM for
this harness. On Debian/Ubuntu:

```sh
curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key |
  sudo gpg --dearmor -o /etc/apt/keyrings/llvm.gpg
echo 'deb [signed-by=/etc/apt/keyrings/llvm.gpg] https://apt.llvm.org/trixie/ llvm-toolchain-trixie-23 main' |
  sudo tee /etc/apt/sources.list.d/llvm-23.list
sudo apt-get update
sudo apt-get install -y --no-install-recommends llvm-23
```

When `LLVM_V2_BIN` is set explicitly, the directory must contain `llvm-as`,
`llvm-dis`, and `llvm-bcanalyzer`; an incomplete oracle fails the harness
instead of being skipped. Auto-discovery only accepts a complete oracle, so
an incomplete LLVM 24 install does not mask a usable LLVM 23.

The harness requires LLVM 23 or newer and exits if `LLVM_BIN` points at an
older release. There is no LLVM 19 fallback. `LLVM_V2_BIN` defaults to the
preferred oracle and must also be LLVM 23+. Every fixture under
`tests/corpus/` and `tests/corpus/v2/` is accepted by LLVM 23, so a rejected
fixture fails the run instead of selecting an older oracle. Relative oracle
paths are resolved from this `llvm-rust/` directory. Auto-discovery only
accepts a complete oracle, so an incomplete install does not mask a usable
one.

Reproducible benchmark (11 runs, 3 warmups, `taskset -c 0`, median and
min/max):

```sh
CARGO_TARGET_DIR=/tmp/llvm-rust-target cargo build --release \
  -p llvm-rust-tools --bin llvm-as-rust --bin llvm-dis-rust
python3 tests/bench.py --runs 11 --warmup 3
```

Add `--eh` to replace the mixed corpus with 1000 `invoke`/`landingpad`/`resume`
functions, `--wineh` for 1000 functions using
`catchswitch`/`catchpad`/`cleanuppad`, `--metadata` for 1000 named
metadata entries and 1000 metadata nodes, `--metadata-call` for 1000
functions with two identical metadata call arguments each, `--attachments`
for 1000 functions with `!range` plus custom attachments on a load, call, and
return, or `--object-attachments` for 1000 globals and functions with
object-level attachments.

## M1 results

Differential harness: all corpus inputs in `tests/corpus/` match the LLVM
23.1.8 oracle in both directions after normalizing `source_filename` and
`ModuleID`, reporting 161 PASS, 0 FAIL, and 0 SKIP. The added
`ptrtoaddr.ll`, `memory_locations.ll`, `riscv_vls_cc.ll`, and
`fastmath_casts.ll` fixtures cover the latest LLVM 23 syntax.

On the 1.31 MB, 1000-function mixed corpus, with `taskset -c 0`, one warmup,
and five timed runs, the current release binaries measure:

- assembly: Rust median 23.9 ms versus C++ 79.0 ms, peak RSS 16.4 MiB versus
  63.6 MiB.
- disassembly of C++ bitcode: Rust median 16.5 ms versus C++ 55.7 ms, peak RSS
  16.4 MiB versus 61.1 MiB.

These are parser and bitcode throughput measurements. They are not a
generated-code-quality claim.

The metadata writer and reader paths in `metadata`, `metadata_call`, `metadata_edge`,
`metadata_attachments`, `metadata_attachments_more`,
`object_metadata_attachments`, and `duplicate_attrs` are covered. The
`tests/corpus/aarch64_memory.ll` fixture covers implicit version-2 target
memory. A separate `tests/corpus/v2/aarch64_memory.ll` fixture covers explicit
version-2 target memory and the AArch64 downgrade path. LLVM 23 additions are
covered by `byte.ll`, `captures.ll`, `denormal_fpenv.ll`, and
`c-style-comment.ll`. The corpus covers TLS models,
sections, opaque types, `i128` constants, hexadecimal floats and
subnormal/signaling-NaN cases, float and double `CST_DATA` arrays, function
and multiple-group alignment, type attributes with quoted names, packed
optional-form `allocsize`/`vscale_range` attributes, raw non-UTF-8 attribute
strings, parameter
memory attributes, argument-indexed call-site attributes,
`local_unnamed_addr`, forward references in constants and instructions,
UTF-8 section names, aliases with weak/hidden visibility and
constant-expression aliasees, ifuncs with DSO locality, mixed alias/ifunc
ordering, unnamed globals/functions, explicit quoted numeric
global/function names, unnamed/global slot ordering, unnamed/name collisions,
forward numbered references that must not consume definition slots, direct
calls without pointer type records, repeated function memory effects,
modern/legacy memory equivalence, inline legacy flags overridden by numbered
scoped-memory groups, modern `memory(argmem: ...)`/
`memory(inaccessiblemem: ...)`/`memory(errnomem: ...)` forms, target-memory
clauses, version-2 encoding and decoding, fast-math flags on casts,
`ptrtoaddr` instructions and constants, `riscv_vls_cc(N)` signatures, and
disassemble/reassemble preservation of conflicting default and target access,
repeated group memory replacement, shared acyclic
metadata around a forward child, duplicate attribute groups and an empty VST
name in checked-in bitcode fixtures that are read and reassembled with both
Rust tools, unnamed
value/block numbering, exact shift/divide flags, `phi` self references, and
aggregate/vector element extraction and insertion (`extractvalue`,
`insertvalue`, `extractelement`, and `insertelement`), vector integer and
floating-point arithmetic, vector comparisons and `select`, `shufflevector`
including shrinking masks, scalable operands and masks, mask-length changes,
and `undef` masks canonicalized to `poison`, `splat` constants in fixed and
scalable vectors with C++ canonicalization (zero to `zeroinitializer`,
`poison`/`undef` folding, and the scalable shuffle expression for non-zero
values),
`freeze` on scalar, vector, and floating-point values, `fence` orderings and
`syncscope("singlethread")`, atomic `load`/`store` with all valid orderings,
volatile forms, and single-thread scope, `atomicrmw` integer and floating-point
operations, `cmpxchg` success/failure orderings, weak/volatile forms,
`va_arg` with scalar, pointer, vector, and struct result types, `blockaddress`
constants at module and function scope, including cross-function targets and
unnamed/numbered blocks, `indirectbr` with named, numbered, duplicate, and empty
destination lists, inline asm constants with sideeffect/alignstack/inteldialect/
unwind flags, `callbr` asm-goto with result and argument forms,
`invoke`/`landingpad`/`resume` with `personality`, Windows funclets
(`catchswitch` with multiple handlers, `catchpad`/`catchret`, and
`cleanuppad`/`cleanupret`), and function-local aggregate constants and forward
local element operands.

- Rust writer output is accepted by C++ `llvm-dis`.
- Rust reader output is accepted by C++ `llvm-as`, and C++ `llvm-dis` of that
  result matches the oracle byte-for-byte (after the same normalization).
- `tests/corpus/duplicate_attrs.bc` is a checked-in bitcode fixture with two
  groups for one parameter slot and a repeated group reference for a
  declaration. It is produced by the round-trip test when
  `LLVM_RUST_DUPLICATE_FIXTURE` is set; the differential harness reads it with
  both disassemblers and canonicalizes the Rust output through C++ `llvm-as`.

Benchmark on a synthetic corpus of 1000 functions, 10 arithmetic instructions,
four aggregate/vector element operations, vector arithmetic, comparison,
select, shufflevector, one atomic load, one atomic store, one `va_arg`, one
`blockaddress`/`indirectbr` dispatch block, and one attributed call each
(1,308,925 bytes), LLVM 23.1.8, `taskset -c 0`, 11 runs after 3 warmups:

| Tool | Median | Min-max | Peak RSS |
| --- | ---: | ---: | ---: |
| `llvm-as` (C++) | 75.5 ms | 72.1-106.1 ms | 64.3 MiB |
| `llvm-as-rust` | 24.4 ms | 23.2-28.3 ms | 16.3 MiB |
| `llvm-dis` (C++) on C++ bitcode | 52.5 ms | 49.6-74.7 ms | 61.1 MiB |
| `llvm-dis-rust` on C++ bitcode | 16.9 ms | 16.4-17.9 ms | 16.3 MiB |

Both disassemblers read the same C++-produced bitcode, so the comparison
isolates decoder work from writer record layout. On this parser/printer/bitcode
corpus, Rust throughput was about 3.1x the C++ assembler and 3.1x the C++
disassembler, and peak RSS was about 3.9x and 3.7x lower respectively. The
`blockaddress`/`indirectbr` arm adds a dispatch block per function, so absolute
times rose with the larger corpus while Rust kept a clear lead. A fresh 7-run
re-measure after the float-reassembly review fixes kept the same corpus:
assembly was 21.8 ms versus 78.0 ms (3.58x) and disassembly was 15.4 ms
versus 55.0 ms (3.57x), with 16.4 MiB peak RSS versus 64.7 MiB and 60.8 MiB.
A 5000-short-local single-function corpus (162,824 bytes) exercises the
local-name hash path; `tests/bench.py --locals --functions 5000` regenerates
it. On the same machine with 7 runs after 3 warmups:

| Tool | Median | Min-max | Peak RSS |
| --- | ---: | ---: | ---: |
| `llvm-as` (C++) | 21.2 ms | 20.7-22.0 ms | 54.9 MiB |
| `llvm-as-rust` | 5.2 ms | 5.1-5.3 ms | 16.6 MiB |
| `llvm-dis` (C++) on C++ bitcode | 19.7 ms | 19.3-20.4 ms | 54.2 MiB |
| `llvm-dis-rust` on C++ bitcode | 5.2 ms | 5.1-5.3 ms | 16.6 MiB |

Packed short-local keys now mix suffix bits before map bucket selection, so
repeated prefixes no longer collapse into one probe chain. A same-corpus
A/B against the pre-blockaddress commit (1,170,987 bytes) measured assembly
26.86 -> 26.95 ms (+0.3%) and disassembly stayed at about 28.2 ms, so the
higher absolute numbers above come from corpus growth, not a code regression.
A constants-heavy 50k-global module exposed a real +5% read regression from a
first two-pass module-constant decoder; restoring single-pass module constants
with deferred blockaddress IDs removed it (25-pair A/B: read -0.7%,
disassemble -1.5%). A later decoder pass keeps up to eight record operands
inline instead of reserving a heap vector from the abbreviation field count;
a same-machine A/B on the C++ mixed bitcode measured 23.9 -> 23.0 ms for
`llvm-dis-rust` (about 4%). The parser also tracks block termination instead of
rescanning the previous instruction and skips cloning shuffle masks that
contain no `undef`. These are throughput and memory measurements, not a
generated-code performance claim. The Rust binaries are 8.3 MiB
(`llvm-as-rust`) and 6.3 MiB (`llvm-dis-rust`); the C++ tools need the 124 MiB
`libLLVM.so.23.1`.

The `callbr`/inline-asm slice keeps the same corpus at 73.3 ms C++ / 32.6 ms
Rust assembly and 62.0 ms / 34.6 ms disassembly (11 runs, 3 warmups). On a
separate 178,890-byte corpus with 1000 `callbr` functions, Rust measured 7.9 ms
assembly and 8.2 ms disassembly against 26.8 ms and 23.9 ms for C++, with peak
RSS 14.1 MiB versus 54.3 MiB and 53.5 MiB.

The `invoke`/`landingpad`/`resume` slice adds a 276,955-byte corpus with 1000
exception-handling functions. Rust measured 7.7 ms assembly and 7.4 ms
disassembly against 28.6 ms and 25.7 ms for C++, with peak RSS 14.9 MiB versus
54.5 MiB and 53.6 MiB (11 runs, 3 warmups). The mixed corpus stayed at 73.4 ms
C++ / 33.3 ms Rust assembly and 59.3 ms / 34.2 ms disassembly, so the new
records did not regress the existing path.

The `allocsize`/`vscale_range` slice adds a 180,959-byte corpus with 1000
three-parameter functions and one attributed call each. Rust measured 10.2 ms
assembly (10.1-10.5 ms) and 6.4 ms disassembly (6.3-6.5 ms) against 25.5 ms
(24.9-27.5 ms) and 22.3 ms (21.8-23.7 ms) for C++, with peak RSS 15.1 MiB
versus 53.9 MiB and 52.9 MiB (11 runs, 3 warmups). That is about 2.5x and 3.5x
faster with 3.5x lower peak RSS. The mixed corpus measured 72.7/31.5 ms
assembly (C++ 72.0-75.2 ms, Rust 31.3-33.8 ms) and 60.5/24.2 ms disassembly
(C++ 59.4-70.1 ms, Rust 23.9-26.2 ms) on the same machine, so the new
attribute path did not regress the existing corpus.

The module-metadata slice adds a 65,351-byte corpus with 1000 named metadata
entries and 1000 nodes, of which 100 are distinct. Rust measured 4.7 ms
assembly (4.7-5.6 ms) and 4.3 ms disassembly (4.2-4.5 ms) against 18.5 ms
(18.4-18.9 ms) and 17.8 ms (17.3-19.0 ms) for C++, with peak RSS 15.2 MiB
versus 53.4 MiB and 52.4 MiB (11 runs, 3 warmups). That is about 3.9x and
4.1x faster with 3.5x lower peak RSS. The mixed corpus stayed at
73.5/32.3 ms assembly and 59.3/25.2 ms disassembly (7 runs, 2 warmups), so
the new metadata records did not regress the existing path.

Inline metadata strings are uniqued like LLVM's `MDString`, so repeated
`metadata !"..."` call arguments share one value. On a 374,933-byte corpus with
2000 functions and 4000 identical metadata call arguments, in-process A/B
(50 iterations, 7 runs) cut assembly from 10.30 ms to 9.74 ms and disassembly
from 6.26 ms to 5.69 ms, and reduced written bitcode from 280,600 to 234,664
bytes. `tests/bench.py --metadata-call` generates the same shape of corpus.

A parser/print optimization pass then targeted the remaining allocations and
hash lookups. It shares one empty attribute list, borrows local names instead of
interning every local reference, checks primitive-type caches before hashing,
caches the most recent function type, uniques metadata strings at parse time,
switches the printer's maps to the FNV hashers, and writes decimal integers
without `core::fmt`. A/B medians against the previous commit's binary
(100 iterations, 21 runs, `taskset -c 0`) on the synthetic corpora:

| Corpus | Parse | Print | Parse+print | Assemble | Bitcode read |
| --- | ---: | ---: | ---: | ---: | ---: |
| mixed (1.31 MB) | -5.6% | -3.7% | -4.2% | -5.0% | -3.2% |
| strings (248 KB) | -26.3% | -8.7% | -22.7% | -15.4% | -2.4% |
| metadata repeat (375 KB) | -33.4% | -5.9% | -29.5% | -28.8% | -6.7% |
| duplicate nodes (318 KB) | -5.2% | -40.9% | -7.8% | -5.6% | -27.3% |

A second pass removed the remaining per-function allocation churn and writer
lookups. It reuses the previous function's arena capacities for the next
definition, keeps numbered metadata slots in a dense vector with a sparse
overflow map, caches metadata nodes by their operands and redirects duplicates
before uniquing, interns section names as `Rc<str>`, caches expanded attribute
group lists, and emits section names without a temporary operand vector. A/B
medians against the previous commit's binary (100 iterations, 21 runs,
`taskset -c 0`):

| Corpus | Parse | Print | Parse+print | Assemble | Bitcode read |
| --- | ---: | ---: | ---: | ---: | ---: |
| mixed (1.31 MB) | -8.8% | -4.8% | -10.7% | -7.5% | -1.0% |
| strings (248 KB) | -1.5% | -3.9% | -1.3% | -34.9% | -1.9% |
| metadata repeat (375 KB) | -3.7% | -2.6% | -2.5% | -1.9% | -0.7% |
| duplicate nodes (318 KB) | -5.6% | -36.5% | -7.6% | -7.0% | +0.3% |

The strings assemble drop comes from section-name interning and the cached
attribute-group expansion: that corpus repeats one section per global and one
attribute group per function, so the writer no longer rebuilds both for every
record. The duplicate-node drop comes from resolving identical metadata nodes
while parsing instead of revisiting the whole metadata arena afterwards.

A third pass targets repeated metadata definition lines. The parser now
recognizes a non-distinct, single-line numeric metadata definition, caches its
right-hand side by the raw source slice, and redirects later identical
definitions to the first node. When the duplicates are consecutive, one scan
consumes the whole run without tokenizing each body. The same path reuses one
operand scratch vector and bypasses the generic node parser for non-distinct
`!{...}` definitions. A/B medians against the previous commit's binary
(100 iterations, 21 runs, `taskset -c 0`):

| Corpus | Parse | Parse+print | Assemble | Bitcode read |
| --- | ---: | ---: | ---: | ---: |
| mixed (1.31 MB) | -0.6% | -0.3% | -1.5% | -3.4% |
| strings (248 KB) | +0.9% | +0.7% | +0.5% | -1.4% |
| metadata repeat (375 KB) | -0.3% | -0.9% | -0.9% | -2.3% |
| duplicate nodes (318 KB) | -62.4% | -59.5% | -59.4% | -1.0% |

The strings deltas are sub-1% binary-layout noise; the other corpora either
improve or stay neutral. The duplicate-node corpus drops because its 10,000
definitions repeat one line, so the run scan replaces 10,000 tokenize-and-parse
cycles with one raw-line pass. Printed text and written bitcode for that corpus
are byte-identical to the previous binary.

The A/B tables in this section are median-only optimization screens. They are
not gate measurements: the M1 results below use 11 timed runs after 3 warmups
and report min/max plus peak RSS. The raw-line metadata cache is exercised with
the `--metadata` corpus, whose definitions are mostly unique and therefore
produce cache misses without hiding a memory regression; run
`python3 tests/bench.py --metadata --runs 11 --warmup 3` for that check.

A fourth pass removes per-token branching and repeated writer scans. The lexer
constructs name tokens with their flags directly instead of testing the token
kind for every token, and metadata tokens derive the numeric flag while the
name is already in hand. The writer precomputes ordered global, function, alias,
and ifunc lists once, reuses the shared `Rc<str>` behind each interned symbol
instead of copying it into the string table, and skips metadata enumeration for
modules with no metadata. A/B medians against the previous commit's binary
(200 iterations, 21 runs, `taskset -c 0`):

| Corpus | Lex | Parse | Print | Parse+print | Assemble | Bitcode read | Bitcode write |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| mixed (1.31 MB) | -6.5% | -4.9% | -0.3% | -2.0% | -3.0% | -2.0% | -1.4% |
| strings (248 KB) | -13.3% | -2.2% | +0.3% | -1.3% | -6.1% | -1.5% | -6.7% |
| metadata repeat (375 KB) | -12.4% | -4.5% | 0.0% | -4.0% | -6.5% | -0.6% | -6.1% |
| duplicate nodes (318 KB) | -26.2% | -4.9% | +0.9% | -4.2% | -4.8% | +0.5% | +0.5% |

The lexer drops are largest on metadata-heavy inputs because each `!N` token
used to test the token kind twice and then re-read the source byte; the new
path derives both flags while the name is built. The duplicate-node corpus is
already collapsed to one redirected node, so its read and write paths are
unchanged and the positive deltas are sub-0.1 ms layout noise. Printed text and
written bitcode remain byte-identical to the previous binary on all corpora.

A follow-up stores global and function section names as shared `Rc<str>`
instead of `String`, so the parser, reader, and writer share one allocation
instead of copying each name, and emits function records from a fixed array
instead of a per-record `Vec`. On the strings corpus this cuts bitcode write
another 2.4% and assembly 0.5%; the mixed and metadata-repeat paths stay within
+-0.3%. All outputs remain byte-identical.

Against the C++ oracle on the same inputs, the Rust paths remain ahead on
every measured mode. Rust values are 200-iteration, 21-run medians; C++ values
are the earlier 80-iteration, 7-run oracle sweep (llvmlite `libLLVM` 19.1.7,
`taskset -c 0`) on the same inputs:

| Corpus | Path | Rust | C++ | Speedup |
| --- | --- | ---: | ---: | ---: |
| mixed | parse+print | 18.23 ms | 68.01 ms | 3.73x |
| mixed | assemble | 19.40 ms | 60.12 ms | 3.10x |
| mixed | read bitcode+print | 12.13 ms | 51.40 ms | 4.24x |
| strings | parse+print | 5.32 ms | 13.92 ms | 2.62x |
| strings | assemble | 6.50 ms | 15.22 ms | 2.34x |
| strings | read bitcode+print | 5.06 ms | 13.08 ms | 2.59x |
| metadata repeat | parse+print | 5.73 ms | 21.71 ms | 3.79x |
| metadata repeat | assemble | 6.61 ms | 20.55 ms | 3.11x |
| metadata repeat | read bitcode+print | 5.28 ms | 17.66 ms | 3.35x |
| duplicate nodes | parse+print | 1.93 ms | 7.79 ms | 4.04x |
| duplicate nodes | assemble | 1.90 ms | 7.43 ms | 3.91x |
| duplicate nodes | read bitcode+print | 0.27 ms | 0.92 ms | 3.36x |

Peak RSS was 10.9-20.5 MiB for the Rust benchmark process versus 45.2-59.1 MiB
for the C++ oracle. The C++ harness reads its input inside the timed loop while
the Rust benchmark preloads it, but these page-cached reads are below 0.1 ms on
these inputs. These are parser/printer/bitcode throughput and memory numbers,
not generated-code quality.

On a separate 408,275-byte corpus with 2000 functions, one `!range` plus three
custom attachments per function, and 2000 metadata nodes, the same setup
measured:

| Tool | Median | Min-max | Peak RSS |
| --- | ---: | ---: | ---: |
| `llvm-as` (C++) | 48.7 ms | 46.9-65.8 ms | 59.2 MiB |
| `llvm-as-rust` | 20.2 ms | 19.8-20.9 ms | 15.4 MiB |
| `llvm-dis` (C++) on C++ bitcode | 37.1 ms | 35.1-50.7 ms | 55.3 MiB |
| `llvm-dis-rust` on C++ bitcode | 11.4 ms | 11.2-12.1 ms | 15.4 MiB |

Rust assembly was 2.4x faster and disassembly 3.3x faster, with 3.8x and 3.6x
lower peak RSS. `tests/bench.py --attachments` regenerates this corpus.

On a 452,705-byte corpus with 2000 globals and 2000 functions, each carrying
one object-level attachment plus attachments on a load, call, and return, the
same setup measured:

| Tool | Median | Min-max | Peak RSS |
| --- | ---: | ---: | ---: |
| `llvm-as` (C++) | 51.4 ms | 49.4-57.6 ms | 59.5 MiB |
| `llvm-as-rust` | 21.7 ms | 21.3-24.4 ms | 15.4 MiB |
| `llvm-dis` (C++) on C++ bitcode | 38.9 ms | 37.9-45.1 ms | 54.9 MiB |
| `llvm-dis-rust` on C++ bitcode | 13.8 ms | 13.5-14.2 ms | 15.4 MiB |

Rust assembly was 2.3x faster and disassembly 2.8x faster, with 3.8x and 3.5x
lower peak RSS. A 5000-function version of the same corpus (1.15 MB) measured
166.1 ms versus 53.5 ms for assembly (3.1x) and 78.5 ms versus 33.5 ms for
disassembly (2.3x), with 3.7x lower peak RSS on both sides.
`tests/bench.py --object-attachments` regenerates this corpus.

Debug records (`#dbg_declare`, `#dbg_value`, `#dbg_assign`, `#dbg_label`) are
modeled as per-instruction metadata, printed before their instruction, and
written after it in bitcode, matching LLVM 19. The reader, writer, parser, and
printer cover `DILabel`, `DIAssignID`, and `DIArgList` as well. `DIArgList`
values are function-local metadata, are printed inline, and use LLVM's
zero-based `ARG_LIST` operand encoding. The C++ and Rust tools produce
equivalent instruction and metadata text (modulo `source_filename` and
renumbered metadata IDs) on `tests/corpus/v2/debug_records.ll`,
`tests/corpus/debug_records.bc`, `tests/corpus/debug_arglist.ll`, and
`tests/corpus/debug_arglist.bc` in both directions. On a 164,029-byte corpus
with 200 functions and all four record kinds:

| Tool | Median | Min-max | Peak RSS |
| --- | ---: | ---: | ---: |
| `llvm-as` (C++) | 21.6 ms | 21.4-27.7 ms | 54.0 MiB |
| `llvm-as-rust` | 6.4 ms | 6.3-7.0 ms | 15.5 MiB |
| `llvm-dis` (C++) on C++ bitcode | 19.2 ms | 19.0-19.5 ms | 53.1 MiB |
| `llvm-dis-rust` on C++ bitcode | 4.0 ms | 3.8-4.4 ms | 15.5 MiB |

Rust assembly was 3.4x faster and disassembly 4.8x faster, with 3.5x lower
peak RSS. `tests/bench.py --debug-records` regenerates this corpus. A
500-function mixed corpus stayed at 12.8 ms versus 43.2 ms assembly and 9.3 ms
versus 38.5 ms disassembly (7 runs, 3 warmups), so the new record path did not
regress the existing corpus.

A 127,894-byte corpus with 200 functions and two `DIArgList` value records per
function measured 26.7 ms versus 6.0 ms assembly (4.5x faster), 18.4 ms versus
3.3 ms disassembly (5.6x faster), and 53.6 MiB versus 15.8 MiB peak RSS (3.4x
lower). `tests/bench.py --debug-arglist` regenerates it.

A 221,463-byte corpus with 200 functions and five legacy `llvm.dbg.*`
intrinsics per function measured 25.4 ms versus 7.4 ms assembly (3.4x faster),
19.5 ms versus 3.9 ms disassembly (5.0x faster), and 54.0 MiB versus 16.1 MiB
peak RSS (3.4x lower). `tests/bench.py --debug-intrinsics` regenerates it.

A 56,177-byte corpus with 200 `DICompositeType` nodes measured 17.2 ms versus
3.6 ms assembly (4.8x faster), 15.8 ms versus 2.5 ms disassembly (6.3x faster),
and 52.6 MiB versus 16.3 MiB peak RSS (3.2x lower).
`tests/bench.py --debug-composite` regenerates it.

`DISubrange`, `DIEnumerator`, `DIDerivedType`, `DIGlobalVariable`,
`DIGlobalVariableExpression`, `DINamespace`, `DIImportedEntity`, `DIMacro`,
`DIMacroFile`, `DITemplateTypeParameter`, `DITemplateValueParameter`,
`DICommonBlock`, `DIModule`, `DIObjCProperty`, and `GenericDINode` have
dedicated C++/Rust differential corpora under `tests/corpus/`. Each corpus
round-trips through text and bitcode, and the C++ tools read the Rust bitcode
and the Rust tools read the C++ bitcode with equivalent output.

The verifier rejects missing required debug fields, invalid tags and flags,
duplicate debug fields, out-of-range line, column, argument, tag, language, and
emission-kind values, non-distinct compile units and definitions, and local
linkage with hidden or protected visibility. Null `DISubroutineType` `types`
and `DIDerivedType` `baseType` operands stay valid, matching LLVM.

Cast verification checks operand and result shapes for integer, floating-point,
pointer, `bitcast`, and `addrspacecast` operations, including total bit width
for scalar-to-vector bitcasts. GEP verification checks vector index lengths,
i32 constant struct indices, scalable vector struct indices, aggregate field
bounds, and the result pointer shape.

Address spaces are limited to 24 bits in types, globals, functions, allocas,
and data layouts. Empty quoted names are still treated as unnamed slots, but NUL
bytes in names are rejected. Pointer-to-pointer spellings such as `ptr*` are
rejected while legacy typed pointers such as `i32*` are accepted. Function
parameters may not be `void` or `label`, and phi results must have first-class
type. A `musttail` call must match the caller's varargs form, and `select`
fast-math flags require a floating-point result. Duplicate global or alias
definitions are rejected, and global variables must have a first-class type.
`immarg` is accepted only on parameters, may combine only with `range`, and is
rejected on functions and return values. Its `range` bounds are enforced for
direct call arguments. Type attributes such as `byval`, `byref`, and `inalloca`
require a parenthesized type, and `byval` rejects `void` and function types.
`safestack` is function-only, while `builtin` is callsite-only. Target extension
types validate parameter order and the documented AArch64, RISC-V, and AMDGPU
parameter counts. Instruction alignments above `2^32` are rejected.
`mustprogress` is function-only, callsite `align` is rejected, alloca options
must follow the accepted order with metadata after the final comma, and half or
bfloat hex literals above 16 bits are rejected. A function may be defined once:
duplicate declarations or a declaration followed by a definition are rejected,
while definitions of call-created forward references still work. Identified
struct cycles and initialized globals of unsized types are rejected; external
declarations of opaque globals remain valid. `ptrauth` constants validate the
base pointer, i32 key, i64 integer discriminator, address discriminator, and
deactivation symbol types. DIExpression elements must fit in 64 bits, and
DISubrange count and lowerBound values must fit in signed 64 bits. Debug
records require metadata operands in their metadata slots, and a module may not
mix `#dbg_*` records with legacy `llvm.dbg.*` intrinsics. Forward references to
globals and functions must use the pointer address space of their eventual
definition. ThinLTO summary entries validate their type label, parentheses, and
`gv` names, including value info for defined functions, and vtable summaries
must reference defined `gv` entries. Known intrinsic declarations are checked
for arity and type consistency: unary math, integer min/max, floating-point
vector reduction, and vector deinterleave. Call sites must pass the declared
number of arguments, and `llvm.read_register`/`write_register` variants must
match their declaration exactly. An undeclared `llvm.*` callee is rejected as
an unknown intrinsic unless a declaration for that name appears later; legacy
`ctlz`/`cttz` calls without the `is_zero_poison` flag are accepted. Instruction
`!dbg` attachments and debug record locations must point to `!DILocation`
nodes. `!DIExpression` operands are checked against LLVM's opcode and
operand-size rules. Debug metadata fields may use `!"string"` metadata values.
The legacy four-argument `llvm.dbg.value` form with a zero offset is upgraded
to a debug record. `callbr` accepts inline asm and `llvm.amdgcn.kill`.

`uselistorder` directives are parsed instead of skipped. Value directives check
the referenced type, use count, index range, duplicate indexes, and no-op
orders. Directives must follow every instruction in a function. Constant
expression targets are accepted without a count check because they are not
uniqued.

The `--allockind` corpus puts `allockind("alloc,zeroed,aligned")` on 2000
declarations and `allockind("realloc,aligned")` plus `allocsize(0)` on every
call. At 402,671 bytes:

| Tool | Median | Min-max | Peak RSS |
| --- | ---: | ---: | ---: |
| `llvm-as` (C++) | 37.5 ms | 36.7-38.8 ms | 55.5 MiB |
| `llvm-as-rust` | 17.1 ms | 16.9-17.7 ms | 15.8 MiB |
| `llvm-dis` (C++) on C++ bitcode | 31.3 ms | 30.8-32.3 ms | 52.9 MiB |
| `llvm-dis-rust` on C++ bitcode | 9.7 ms | 9.5-9.9 ms | 15.8 MiB |

Rust is 2.2x faster at assembly and 3.2x faster at disassembly with 3.5x lower
peak RSS. `tests/bench.py --allockind` regenerates this corpus.

The `--global-props` corpus emits 5000 globals with a unique partition, a
section, `code_model "large"`, `no_sanitize_address`, `sanitize_memtag`, and
`align 16`. At 651,670 bytes:

| Tool | Median | Min-max | Peak RSS |
| --- | ---: | ---: | ---: |
| `llvm-as` (C++) | 29.7 ms | 29.4-30.6 ms | 53.7 MiB |
| `llvm-as-rust` | 11.9 ms | 11.8-13.0 ms | 15.8 MiB |
| `llvm-dis` (C++) on C++ bitcode | 29.4 ms | 28.6-30.6 ms | 52.9 MiB |
| `llvm-dis-rust` on C++ bitcode | 7.9 ms | 7.7-11.6 ms | 15.8 MiB |

Rust is 2.5x faster at assembly and 3.7x faster at disassembly with 3.4x lower
peak RSS. `tests/bench.py --global-props` regenerates this corpus.

The `--legacy-attrs` corpus emits 5000 declarations with `dead_on_unwind
writable sret`, `range(i32 ...)`, `initializes(...)`, and `range(i128 ...)`
parameter attributes. At 779,543 bytes:

| Tool | Median | Min-max | Peak RSS |
| --- | ---: | ---: | ---: |
| `llvm-as` (C++) | 55.8 ms | 54.6-58.0 ms | 58.5 MiB |
| `llvm-as-rust` | 28.6 ms | 27.9-32.8 ms | 15.6 MiB |
| `llvm-dis` (C++) on C++ bitcode | 53.8 ms | 52.8-61.8 ms | 57.7 MiB |
| `llvm-dis-rust` on C++ bitcode | 19.6 ms | 19.4-20.3 ms | 15.6 MiB |

Rust is 1.95x faster at assembly and 2.7x faster at disassembly with 3.7x lower
peak RSS. Attribute parsing writes directly into the destination string, the
writer reuses its record and attribute-list scratch buffers, short repeated
spellings share one encoded operand cache, and duplicate lists deduplicate
through `Arc` keys. `tests/bench.py --legacy-attrs` regenerates this corpus.

A later hot-path pass replaced the parser's `VecDeque` token buffer with a
fixed two-slot ring, stored parameter attributes in a dense vector instead of
a hash map, wrote integer and type attributes directly into their destination
strings in both the printer and the bitcode decoder, added an `i64` fast path
to `i128` decimal formatting, and skipped the acyclic metadata pass when no
node has a node child. On the 2000-function corpora with 7 timed runs and 3
warmups (`taskset -c 0`):

| Corpus | Tool | C++ | Rust | Speedup | C++ RSS | Rust RSS |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Mixed, 2.62 MB | `llvm-as` | 133.6 ms | 44.5 ms | 3.00x | 73.7 MiB | 15.6 MiB |
| Mixed, 2.62 MB | `llvm-dis` | 104.5 ms | 30.8 ms | 3.39x | 68.0 MiB | 15.6 MiB |
| `--legacy-attrs`, 309 KB | `llvm-as` | 31.1 ms | 13.7 ms | 2.27x | 54.9 MiB | 15.8 MiB |
| `--legacy-attrs`, 309 KB | `llvm-dis` | 29.8 ms | 9.3 ms | 3.20x | 54.4 MiB | 15.8 MiB |
| `--attachments`, 408 KB | `llvm-as` | 45.9 ms | 18.9 ms | 2.43x | 59.0 MiB | 15.6 MiB |
| `--attachments`, 408 KB | `llvm-dis` | 34.5 ms | 12.2 ms | 2.83x | 55.1 MiB | 15.6 MiB |

In-process core timings (50 iterations, no process startup) on the same two
synthetic corpora show Rust ahead on every path: parse 1.73x, bitcode write
2.80x, bitcode read 1.69x, and print 24.8x on `--legacy-attrs`; parse 1.73x,
bitcode write 3.58x, bitcode read 1.92x, and print 17.3x on `--attachments`.
The C++ side used `tests/cpp-core-bench.c` with LLVM 19.1.7. Peak RSS is
3.5-4.7x lower at process level.

A scaling check with the `release` profile confirms that the lead holds
beyond the 1.31 MB corpus. On the same machine and LLVM 19.1.7 oracle,
`taskset -c 0 python3 tests/bench.py --rust-bin=<release-bin> --functions N`
measured 11 timed runs after 3 warmups at each size; values are medians with
min-max ranges in brackets:

| Functions | Tool | C++ | Rust (`release`) | Speedup | C++ RSS | Rust RSS |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 1000 | `llvm-as` | 71.2 [69.6-84.0] ms | 23.2 [23.0-24.5] ms | 3.07x | 62.0 MiB | 15.5 MiB |
| 1000 | `llvm-dis` | 59.0 [57.4-66.5] ms | 15.7 [15.7-16.8] ms | 3.76x | 59.4 MiB | 15.5 MiB |
| 5000 | `llvm-as` | 336.6 [330.3-355.5] ms | 105.6 [104.2-112.0] ms | 3.19x | 104.8 MiB | 22.9 MiB |
| 5000 | `llvm-dis` | 253.0 [249.7-267.0] ms | 69.9 [68.8-72.5] ms | 3.62x | 94.2 MiB | 17.5 MiB |
| 10000 | `llvm-as` | 683.8 [673.1-735.1] ms | 211.7 [208.6-226.5] ms | 3.23x | 159.1 MiB | 43.0 MiB |
| 10000 | `llvm-dis` | 510.8 [506.6-540.7] ms | 138.7 [137.0-154.8] ms | 3.68x | 138.8 MiB | 32.9 MiB |

The 5000-function assembler still keeps the whole module live, but the chunked
disassembler holds only one function of output at a time. Rust's memory
advantage is about 3.7-5.4x across these cases, with throughput 3.1-3.8x higher.
At 10000 functions the doubling function and constant arenas raise Rust's
disassembler peak to 32.9 MiB, still 4.2x below C++ and with 3.68x the
throughput. The assembler peaks at 43.0 MiB, 3.7x below C++ and 3.23x faster.
Fat LTO with one codegen unit (`--profile dist`) is 3-8% faster than this
`release` profile on assembly and neutral on disassembly, so the table does not
depend on the more expensive build settings.

The bitstream reader now caches the stream end offset, drops a dead 64-bit mask
branch, precomputes the VBR continuation masks, and inlines the hot read paths.
After each function body it also shrinks the speculative local, instruction,
block, and block-instruction arenas instead of retaining power-of-two growth
slack. A matched-build A/B with randomized process order measured 3.5% lower
in-process bitcode read time, 2.0% lower in-process disassembly, and
1.5%/2.4% lower end-to-end `llvm-dis-rust` time at 1000/5000 functions for the
read-path change alone. Adding the function shrink lowered end-to-end
`llvm-dis-rust` by another 7.4%/10.8% and peak RSS from 57.2 to 44.7 MiB at
5000 functions. Boxing the `getelementptr` and inline-assembly constant payloads
then reduced a `Constant` from 112 to 64 bytes: a randomized A/B measured 1.3%
faster end-to-end disassembly and peak RSS of 42.0 MiB at 5000 functions.
Function-local scalar constants now resolve through the module constant cache
instead of reserving permanent arena slots; on the 5000-function corpus the
pool falls from 60,012 to 10,012 constants, end-to-end disassembly is another
0.6% faster, and peak RSS reaches 38.8 MiB. The disassembler then writes the
text in per-function chunks instead of building one 7 MiB string: a randomized
A/B measured 4.5% faster end-to-end disassembly and peak RSS of 27.6 MiB.
Aggregate constants are now uniqued too, taking the pool from 10,012 to 5,013
entries and cutting another 2.7% from end-to-end disassembly time at 5000
functions. Each `Local` slot then dropped from 24 to 16 bytes by packing the
name and definition into niches and a sentinel; disassembly RSS fell from 27.4
to 26.0 MiB and in-process assembly improved 3.5%. Locals then dropped from 12
to 8 bytes by packing a 20-bit name and a 12-bit type, instructions dropped from
40 to 32 bytes by boxing the rare slice payloads, and the per-function block-name
vector was removed in favor of scanning the block arena. Parameters then stopped
duplicating their names, types, and attributes in a separate `Param` vector:
they now use their existing local slots, with parameter attributes kept in the
lazy extras map only when non-empty. `Function` dropped from 208 to 192 bytes,
and on the 10000-function corpus disassembly peak RSS fell to 34.5 MiB and
assembly to 44.5 MiB. Block definition order then moved into each block, with
the name and unnamed-slot bit sharing one word; `Function` dropped from 192 to
168 bytes and the common non-reordered case allocates no order vector at all.
Disassembly peak RSS fell to 34.0 MiB and assembly to 44.0 MiB. Instruction
result slots then shrank from 32 to 16 bits: normal functions fit their local
IDs directly, and larger functions use a cold overflow map. Disassembly peak RSS
fell to 33.4 MiB and assembly to 43.2 MiB, with end-to-end disassembly 0.6%
faster and assembly within 0.2% of the previous build. `Function` then dropped
from 168 to 160 bytes by packing the entry block and block-instruction capacity,
and the module definition-order maps became dense vectors. Disassembly peak RSS
fell to 33.2 MiB and assembly to 43.1 MiB, with in-process bitcode reads and
disassembly about 1.9% faster. The symbol interner then moved name offsets and
lengths to 32-bit fields and made its shared-string cache lazy. Disassembly peak
RSS fell to 33.0 MiB and assembly to 43.0 MiB, with in-process bitcode reads and
writes about 0.9% faster. Assembly then memory-mapped its input and released
source pages behind the lexer, and the bitstream writer started filling its
output byte buffer directly instead of copying a word buffer. Assembly peak RSS
fell to 38.2 MiB, end-to-end assembly improved by 0.7-2.2%, and in-process
assembly improved by 3.4%. Disassembly then memory-mapped its bitcode input and
released pages behind the reader. Its peak RSS fell from 33.0 to 29.2 MiB at
10000 functions and from 17.5 to 15.6 MiB at 5000, with end-to-end disassembly
about 0.6% faster. Large assembly outputs then streamed directly to the output
file in 256 KiB chunks, patching block sizes with seeks; small outputs stay in
memory. Assembly peak RSS fell from 38.3 to 35.6 MiB at 10000 functions and from
20.6 to 19.1 MiB at 5000, with assembly time within about 1% of the memory
writer. The differential suite still reports byte-identical output for every
corpus (68 pass, 0 fail).


### Writer layout and abbreviations

The writer originally emitted every record in unabbreviated form. On the
1.31 MB mixed corpus that produced 550,456 bytes of bitcode, larger than the
C++ oracle's 417,368 bytes. The writer now buffers contiguous record runs,
groups records by `(code, operand count)`, and defines up to the block's
abbreviation capacity for the shapes with the largest net bit savings. Each
chosen abbreviation uses a literal record code plus fixed-width fields sized
from the actual operand maxima. The value symbol table uses a separate
`Char6` array abbreviation, with a raw fallback for names outside the Char6
alphabet. Module global/function runs, constants, metadata, and function bodies
use the deferred path; wide fields and unsupported shapes stay raw. A cached
plan is reused per section and code length while its shapes and field widths
still fit, so repeated function bodies skip the grouping and ranking pass; a
wider operand or a new record shape rebuilds the plan. A blockinfo block now
holds the VST abbreviations and, after the first body, the first body's plan;
later bodies reference those abbreviations instead of redefining them. LLVM
replaces blockinfo wholesale, so the later block repeats the VST entries.

The same mixed corpus now writes 376,548 bytes, 31.6% below the original Rust
output and 9.8% below C++ LLVM. Both the C++ `llvm-dis` oracle and
`llvm-dis-rust` decode the abbreviated file to the same text as before.

Planning still has a CPU cost: in-process `--bitcode-write` rose from 4.01 ms
before abbreviations to 5.22 ms with the cached and shared plans (50
iterations, `taskset -c 0`). End-to-end process medians with 11 timed runs
after 3 warmups are still well ahead of C++: `llvm-as-rust` 27.2 ms versus
62.7 ms, and `llvm-dis-rust` 24.9 ms versus 61.9 ms on C++-produced bitcode.
Peak RSS is 9.2/13.5 MiB versus 59.4/57.8 MiB. Min-max ranges for the final
optimization pass are in the table below. The smaller output is a layout
improvement, not a claim about generated code.

The Windows-funclet slice adds a 543,977-byte corpus with 1000 functions that
mix `invoke`, `catchswitch`, two `catchpad`/`catchret` handlers, and a
`cleanuppad`/`cleanupret`. Rust measured 13.1 ms assembly and 12.5 ms
disassembly against 41.0 ms and 34.9 ms for C++, with peak RSS 15.0 MiB versus
55.6 MiB and 55.1 MiB (7 runs, 2 warmups). The mixed and legacy-EH corpora
stayed at 77.9/36.4 ms and 64.4/37.8 ms assembly and 29.2/7.8 ms and 26.4/7.7 ms
disassembly, so the new records did not regress existing paths.

A same-corpus A/B check against the pre-atomic commit showed no atomic
regression: assembly was 30.81 ms before and 30.28 ms after on the vector
corpus, and disassembly stayed within noise. The earlier ratio dip came from
adding atomic load/store to a larger corpus, not from slower code. The larger
gain here is the streaming lexer: the old design held all 354k tokens for this
corpus, while the parser now keeps a two-token window and lexes on demand.
That cut `llvm-as-rust` from 33.5 ms to 24.4 ms and peak RSS from 26.0 MiB to
14.8 MiB on the same input.

In-process component timings on the same corpus (50 iterations, no process
startup or file I/O) are 14.29 ms parse, 4.48 ms print, 4.60 ms bitcode write,
10.21 ms bitcode read, 19.06 ms assemble (parse plus write), and 14.26 ms
disassemble (read plus print). The performance pass keeps token text borrowed
from the source, streams tokens through a two-token window instead of retaining
the whole file, caches primitive and named types, uses FNV maps and
vector-backed ID tables for IR and bitcode
lookups, keeps small bitcode records and instruction operands inline, shares
abbreviation tables across blocks, moves decoded instruction kinds instead of
cloning them, and streams printer names and escaped bytes directly. The CLI
tools also exit without walking their arenas at process teardown.

### In-process C++ vs Rust core

Process-level timings include dynamic-loader and startup costs. To isolate the
core work, `tests/cpp-core-bench.c` links the installed LLVM 23 C API and
reuses one context, preloads the input, and parses, prints, or writes bitcode
to memory inside the timed loop. It needs no LLVM development headers and does
not build LLVM:

```sh
cc -O2 -o /tmp/llvm-c-api-bench tests/cpp-core-bench.c \
   -L/usr/lib/x86_64-linux-gnu -lLLVM-23 \
   -Wl,-rpath,/usr/lib/x86_64-linux-gnu
/tmp/llvm-c-api-bench /tmp/mixed.ll 50 parse
/tmp/llvm-rust-fix-target/release/llvm-rust-bench -n 50 --parse-only /tmp/mixed.ll
```

The measurements below are a historical LLVM 19.1.7 baseline; current runs
default to LLVM 23. Medians of five runs on the 1.31 MB mixed corpus, 50
iterations per run, `taskset -c 0`:

| Path | C++ | Rust | Ratio | C++ RSS | Rust RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Parse | 26.95 ms | 14.48 ms | 1.86x | 59.8 MiB | 9.2 MiB |
| Parse + print | 52.58 ms | 17.54 ms | 3.00x | 62.5 MiB | 10.4 MiB |
| Parse + write bitcode | 38.53 ms | 19.63 ms | 1.96x | 62.4 MiB | 10.2 MiB |
| Read bitcode | 21.86 ms | 9.73 ms | 2.25x | 80.6 MiB | 16.9 MiB |

The C++ side still pays for its much larger type system, attribute machinery,
and module representation, but the gap is smaller than the process-level
numbers because loader startup is gone. Rust remains faster on every core
path and uses 4.7-6.5x less peak RSS. These are parser/printer/bitcode
throughput and memory measurements, not generated-code quality.

A 256-entry cache for i32 literals 0..255 avoids rehashing repeated small
constants. Against the previous commit it cut parse by 4.2% and assemble by
2.3% on the mixed corpus (15 runs of 100 iterations, `taskset -c 0`). The
bitcode reader does not use `const_int`, so its 1.7% change was noise.

A final CLI rerun after `splat` canonicalization and the result-local fast path
(12 interleaved runs plus one warmup, `taskset -c 0`, 1,308,925-byte mixed
corpus, output to `/dev/null`) measured `llvm-as` at 70.71 ms / 60.07 MiB versus
`llvm-as-rust` at 25.05 ms / 14.12 MiB, and `llvm-dis` on C++ bitcode at
59.08 ms / 57.61 MiB versus `llvm-dis-rust` at 21.61 ms / 14.12 MiB. That is
2.82x and 2.73x faster with 4.25x and 4.08x lower peak RSS; normalizing the
C++ and Rust bitcode through C++ `llvm-dis` produced identical text.

The new `dist` profile (fat LTO, one codegen unit) adds about 1.5% on the
in-process paths. It keeps debug info for benchmark artifacts; strip packaged
binaries separately. On a
regenerated 770,555-byte corpus (1200 functions with scalar and vector
arithmetic, vector select, alloca/load/store, GEP, and an attributed call),
15 interleaved runs plus one warmup on `taskset -c 0` measured C++ `llvm-as` at
49.91 ms / 57.46 MiB versus `llvm-as-rust` at 15.92 ms / 14.38 MiB, and C++
`llvm-dis` at 41.50 ms / 54.99 MiB versus `llvm-dis-rust` at 14.89 ms /
14.38 MiB. The `dist` build is 3.13x and 2.79x faster with 4.00x and 3.83x
lower peak RSS; the daily thin-LTO release build was 17.01 ms and 15.12 ms.
Rust bitcode was 223,792 bytes versus 284,908 bytes for C++ (21.5% smaller),
and both disassembled to identical text.

### Profile-guided `dist` build

Track B allows PGO for release measurements. The profile is produced by the
Rust tools themselves, so this still builds no LLVM:

```sh
rustup component add llvm-tools-preview
tests/pgo-build.sh /tmp/mixed.ll
tests/pgo-build.sh /tmp/mixed.ll /tmp/numeric.ll   # merged profile
# tools are in target/pgo-use/<host>/dist
```

Relative training paths are resolved before the script changes directory. The
script uses encoded compiler flags and an explicit host target, so profile
paths containing spaces and an inherited `build.target` do not break training.
It removes inherited PGO options in joined and split `-C`/`--codegen` forms
before adding exactly one mode for each build.

`tests/bench.py --numeric --emit /tmp/numeric.ll --emit-only` writes the
numbered-slot training corpus. Training the profile on the mixed corpus and
measuring on the same corpus: C++ `llvm-as` 49.59 ms / 57.33 MiB, `dist`
16.11 ms, PGO 13.31 ms; C++ `llvm-dis` 40.84 ms / 55.02 MiB, `dist` 15.09 ms,
PGO 12.99 ms. That is 3.73x/3.14x over C++ with 4.06x/3.90x lower RSS. On a
1,200-function numbered-slot corpus the same builds measured C++ `llvm-as`
39.22 ms / 55.96 MiB, `dist` 12.86 ms, PGO 10.88 ms, and C++ `llvm-dis`
33.98 ms / 52.38 MiB, `dist` 13.11 ms, PGO 10.94 ms: 3.60x/3.11x faster with
3.93x/3.68x lower RSS. On an independent 343,114-byte branch-and-phi corpus
that was not used for training: C++ 32.37/29.25 ms versus PGO 6.84/6.63 ms
(4.73x/4.41x), with the `dist` build at 7.81/7.64 ms. The benchmark `dist`
binaries keep debug info; strip a package copy separately. RSS stays at
14.2 MiB. Min-max ranges for the final pass are in the table below. These are
parser/printer/bitcode throughput measurements, not a generated-code claim.

### Final performance pass

The last parser and bitcode optimization pass used PGO `dist` tools from
`tests/pgo-build.sh`, `taskset -c 0`, eleven timed runs after three warmups, and
the same C++ LLVM 19.1.7 oracle. Values are median [min-max]; peak RSS is the
maximum observed. Disassembly reads C++-produced bitcode. This image ships the
LLVM 19 runtime library without the command-line tools, so the C++ figures come
from the small C API oracle in `tests/cpp-core-bench.c`, wrapped as
`llvm-as`/`llvm-dis`; the Rust figures use the PGO CLI tools.

| Corpus | Bytes | Tool | C++ LLVM 19 | Rust PGO | Speedup | C++ RSS | Rust RSS |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| mixed | 1,571,125 | `llvm-as` | 79.0 [76.8-85.1] ms | 23.4 [23.1-25.1] ms | 3.4x | 63.7 MiB | 15.1 MiB |
| mixed | 1,571,125 | `llvm-dis` | 83.5 [82.0-91.4] ms | 22.0 [21.8-22.9] ms | 3.8x | 64.0 MiB | 15.8 MiB |
| numeric | 759,690 | `llvm-as` | 39.4 [38.3-43.9] ms | 11.7 [11.6-12.2] ms | 3.4x | 56.4 MiB | 15.2 MiB |
| numeric | 759,690 | `llvm-dis` | 41.7 [41.3-42.7] ms | 11.4 [11.2-11.5] ms | 3.7x | 54.6 MiB | 15.2 MiB |

Rust is 3.4-3.8x faster with 3.6-4.2x lower peak RSS on this pass. The ranges
include C++ startup and page-cache variance; one C++ mixed disassembly run hit
a 91.4 ms outlier, while the Rust maxima stayed within 1.7 ms of their
medians.

The process-level C++ numbers use the file wrappers in `tests/cpp-cli.c`; the
wrappers verify the module before writing bitcode, matching the Rust
assembler. The in-process harness in `tests/cpp-core-bench.c` does not write
bitcode or text files. Build the wrappers and run the same corpus:

```sh
tests/cpp-cli-wrappers.sh /tmp/llvm-cpp-cli
python3 tests/bench.py --functions 1200 --runs 11 --warmup 3 \
  --llvm-bin /tmp/llvm-cpp-cli/bin \
  --rust-bin target/pgo-use/<host>/dist
python3 tests/bench.py --functions 1200 --numeric --runs 11 --warmup 3 \
  --llvm-bin /tmp/llvm-cpp-cli/bin \
  --rust-bin target/pgo-use/<host>/dist
```

Set `LLVM_LIBDIR` if `libLLVM-19.so` is not under
`/usr/lib/x86_64-linux-gnu`. The wrapper supplies the `llvm-as INPUT -o FILE`
and `llvm-dis INPUT -o FILE` interface that `tests/bench.py` expects.

### Unique attribute groups

Attribute groups used to be resolved by scanning `module.attr_groups` for every
function, call site, and group reference. A module with one unique group per
function therefore did quadratic string and id work: the reader compared the
new group text against every existing group, the printer searched by id, and
the writer and verifier expanded `#N` references by scanning the whole vector.
At 10,000 unique inline groups the old `llvm-dis-rust` took 183.9 ms against
75.2 ms for C++ LLVM 19, so Rust lost this shape despite winning the mixed
corpus.

The reader now keeps a text-to-id map while it builds the module. `Module`
keeps a private id-to-index map that `push_attr_group` maintains and
`update_attr_groups` refreshes after in-place edits, so callers cannot leave
the index stale. The printer uses id-to-index and text-to-index maps, and the
writer and verifier call `Module::attr_group_text` instead of scanning. The
group text and numbering are unchanged; 10,000-group outputs are byte-identical
to the previous binary.

Group ids and bodies come from untrusted textual IR or bitcode, so those maps
use the standard library's randomized hasher. The hot compiler-internal maps
keep the fixed-seed `FastHash` types; the untrusted attribute maps must not let
an input pick colliding keys. Repeated `attributes #N` definitions keep the
first position and the last body, matching LLVM 19 and LLVM 23. Attributes
inside one body are canonicalized: legacy memory flags become `memory(...)`,
absent `vscale_range(0)` entries are dropped, and duplicate keys keep the last
value.

Measurements use the release tools, `taskset -c 0`, eleven timed runs after
three warmups, and the installed LLVM 19.1.7 `llvm-as`/`llvm-dis`. Inline
groups are function string attributes; referenced groups are
`attributes #N = { ... }` definitions used by `define ... #N`. Peak RSS is the
maximum observed. Disassembly reads C++-produced bitcode.

| Corpus | N | Tool | C++ LLVM 19 | Rust | Speedup | C++ RSS | Rust RSS |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| inline groups | 1,000 | `llvm-as` | 26.8 [21.5-31.3] ms | 6.0 [5.9-6.1] ms | 4.5x | 55.0 MiB | 15.4 MiB |
| inline groups | 1,000 | `llvm-dis` | 21.1 [20.2-23.0] ms | 5.3 [5.2-5.9] ms | 4.0x | 54.4 MiB | 15.4 MiB |
| inline groups | 5,000 | `llvm-as` | 52.0 [50.0-73.2] ms | 19.5 [19.0-19.8] ms | 2.7x | 64.7 MiB | 15.5 MiB |
| inline groups | 5,000 | `llvm-dis` | 44.7 [44.0-47.7] ms | 16.5 [16.3-19.2] ms | 2.7x | 63.9 MiB | 15.5 MiB |
| inline groups | 10,000 | `llvm-as` | 88.7 [87.6-97.6] ms | 36.8 [36.5-39.5] ms | 2.4x | 78.7 MiB | 17.5 MiB |
| inline groups | 10,000 | `llvm-dis` | 75.2 [74.4-76.9] ms | 31.9 [31.7-32.3] ms | 2.4x | 75.8 MiB | 17.0 MiB |
| referenced groups | 1,000 | `llvm-as` | 21.3 [21.2-23.3] ms | 6.7 [6.6-7.4] ms | 3.2x | 54.8 MiB | 15.4 MiB |
| referenced groups | 1,000 | `llvm-dis` | 20.2 [19.8-20.7] ms | 5.3 [5.2-5.5] ms | 3.8x | 54.0 MiB | 15.4 MiB |
| referenced groups | 5,000 | `llvm-as` | 50.1 [48.8-51.9] ms | 22.8 [22.7-24.8] ms | 2.2x | 65.4 MiB | 15.5 MiB |
| referenced groups | 5,000 | `llvm-dis` | 43.8 [43.4-45.4] ms | 16.6 [16.3-24.7] ms | 2.6x | 63.7 MiB | 15.5 MiB |
| referenced groups | 10,000 | `llvm-as` | 86.7 [86.0-105.1] ms | 46.0 [45.1-53.2] ms | 1.9x | 80.4 MiB | 19.4 MiB |
| referenced groups | 10,000 | `llvm-dis` | 76.4 [75.2-98.6] ms | 32.4 [31.7-36.9] ms | 2.4x | 75.8 MiB | 17.0 MiB |

The old and new Rust binaries were also compared directly (nine timed runs
after three warmups). The referenced-group assembly drop is the `Module` index
removing writer and verifier scans; the disassembly drop is the reader and
printer maps.

| Corpus | N | Tool | Before | After | Change |
| --- | ---: | --- | ---: | ---: | ---: |
| inline groups | 5,000 | `llvm-dis` | 48.9 ms | 18.6 ms | 2.6x faster |
| inline groups | 10,000 | `llvm-dis` | 183.9 ms | 35.8 ms | 5.1x faster |
| referenced groups | 5,000 | `llvm-as` | 35.6 ms | 23.5 ms | 1.5x faster |
| referenced groups | 10,000 | `llvm-as` | 95.3 ms | 45.4 ms | 2.1x faster |
| referenced groups | 10,000 | `llvm-dis` | 184.3 ms | 35.8 ms | 5.1x faster |

The mixed corpus stayed at 3.1x assembly and 3.7x disassembly at 1,000
functions, and 3.2x/3.7x at 10,000 functions, with peak RSS at 15.4/32.9 MiB
against 62.1/138.7 MiB for C++. `tests/bench.py --attr-groups` and
`tests/bench.py --attr-refs` generate the two shapes, and
`tests/corpus/unique_attr_groups.ll` covers inline groups in the differential
suite, `tests/corpus/duplicate_attr_groups.ll` covers last-body semantics, and
`tests/corpus/v2/duplicate_attr_groups_last_wins.ll` covers the version-2
encoding. The differential suite reports 137 PASS against LLVM 23, with 0
failures; `cargo test --workspace` reports 447 passing tests.

### Numbered local slots

LLVM treats `%0` as a numbered slot and `%"0"` as a quoted name; they are
distinct values. The lexer marks numbered tokens, and the parser keeps a
slot-indexed table separate from the quoted-name map, so both spellings
resolve distinctly. Each `Local` also carries a separate slot flag, and the
printer and bitcode value symbol table use that flag instead of inferring from
the text. A quoted name that begins with byte `0x01` therefore keeps its name
even though its bytes can match the internal numbered-slot spelling. Empty
local names are normalized to unnamed slots in the parser, reader, and writer,
so `%""` does not consume a named value slot or produce an empty VST record.
The slot flag shares the packed definition word with the parameter flag and
instruction index, so `Local` stays 8 bytes and numbered locals do not allocate
a per-function side set. On the 1,000-function numeric corpus, that moved
assembly from 12.7 ms to 12.0 ms and disassembly from 9.5 ms to 8.5 ms, with
peak RSS at 15.4 MiB (11 runs, 3 warmups, CPU 0). At 10,000 functions the same
corpus measured 95.0 ms Rust against 253.0 ms C++ for assembly and 65.0 ms
against 187.5 ms for disassembly, with 19.9 MiB against 95.7 MiB peak RSS
(11 runs, 3 warmups, CPU 0).

Forward numeric references do not advance the implicit result counter. A phi
may reference a later call result that has no explicit assignment, and that
call still receives the next number. `tests/corpus/numeric_slots.ll` covers
numbered parameters, a phi, and a forward reference.
`tests/corpus/forward_phi_slot.ll` covers the implicit call result case.
`tests/corpus/quoted_numeric_slots.ll` and
`tests/corpus/quoted_control_slot.ll` cover quoted spellings in the same
function as a numbered slot, and `tests/corpus/quoted_numeric_params.ll`
checks names such as `%"+0"` and `%"+00"`. All five are part of the 75-input
differential suite.

The slot table is primarily a namespace-correctness fix. Against a build that
sent both spellings through one string map, `dist` assembly measured 12.95 ms
to 12.75 ms on the 1,200-function numeric corpus and 15.81 ms to 15.88 ms on
the mixed corpus (31 interleaved runs, CPU 0), so the throughput change is
within code-layout noise. A fixed two-token parser window cut lexing by 14%
but made end-to-end assembly 4-6% slower, so it was reverted.

A clean release build of the two Rust tools, using a separate target
directory, took 9.6 s wall, 31.4 s user, and 2.0 s system time. This is a
Rust-only observation, not a cross-toolchain build-time result. A C++ compile
baseline is not available in this workspace: only the installed LLVM 19.1.7
tools and `libLLVM.so` are present, without LLVM development headers or a
prebuilt C++ build tree, and building LLVM is deliberately avoided. The M1
gate therefore remains open on compile-time comparison as well as on
generated-code quality, which is not measured because M1 has no codegen.

These numbers are a slice result, not an LLVM parity claim. The upstream
`llvm/test` suite is still required before any parity gate, and the synthetic
corpus does not exercise the unsupported features listed above.

A final writer-buffer pass reuses the deferred record vector across blocks and
sizes each deferred record's operand storage exactly. The 22-operand function
record no longer grows a 32-slot heap, and the per-body record vector is cleared
in place instead of being reallocated for every function. Randomized A/B medians
(80 iterations per process, 11 process pairs, `taskset -c 0`) cut in-process
`--bitcode-write` from 3.77 to 3.68 ms on the mixed 1000-function corpus.
End-to-end `llvm-as-rust` improved 0.5% at 1000 functions and 2.0% at 10000
(13 pairs), and peak RSS fell from 35.6 to 35.0 MiB at 10000 functions. The
differential suite still reports 68 pass, 0 fail.

A process-level CPU accounting pass adds `user+sys` time to the same
comparison. Both tools were pinned with `taskset -c 0`; values are medians of
11 timed runs after 3 warmups with min-max ranges in brackets, and peak RSS is
the maximum over those runs. `llvm-dis` reads the same C++-produced bitcode on
both sides.

| Functions | Tool | C++ CPU | Rust CPU | CPU advantage | C++ RSS | Rust RSS |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 1000 | `llvm-as` | 70.8 [69.2-83.6] ms | 22.9 [22.7-24.2] ms | 3.09x | 62.0 MiB | 15.5 MiB |
| 10000 | `llvm-as` | 683.2 [672.6-734.6] ms | 211.2 [208.2-226.1] ms | 3.23x | 159.1 MiB | 43.0 MiB |
| 1000 | `llvm-dis` | 58.6 [57.0-66.1] ms | 15.5 [15.4-16.5] ms | 3.78x | 59.4 MiB | 15.5 MiB |
| 10000 | `llvm-dis` | 510.3 [506.2-540.2] ms | 138.3 [136.7-154.4] ms | 3.69x | 138.8 MiB | 32.9 MiB |

An earlier CPU accounting pass also measured roughly 4-6x fewer minor page
faults for Rust (about 0.9k-1.1k versus 5.1k-6.3k at 1000 functions and
7.0k-9.0k versus 26.8k-39.6k at 10000), with no major faults on either side.
This confirms the lead is not only lower wall time but lower CPU time and lower
memory pressure on identical inputs.

### Reader buffer reuse, parser name caches, and compact blobs

The module stream now recycles decoded block item vectors. A function block no
longer allocates and frees an item vector for every function; nested blocks draw
from a small pool, the visitor borrows the item, and the vectors return to the
pool after the reader finishes the function. The function-body pre-scan also
computes the value limit and instruction reserve in one pass instead of two.
Records store blobs as boxed slices rather than `Vec`, shrinking each transient
record.

The parser keeps a 256-entry direct-mapped cache for short local names, keyed
exactly by length and up to seven bytes and invalidated by a per-function
generation. The symbol interner has the same short-name cache, so repeated
local names, block labels, and globals skip hashing and probing after the first
occurrence. Type suffix checks now peek once instead of testing three token
kinds, the binary-flag loop uses one match, and a forward local reads its type
once instead of twice.

Randomized A/B on the 10000-function mixed corpus (`taskset -c 0`) measured
in-process parse 123.7 ms versus 126.4 ms (-2.1%), assembly 176.4 ms versus
177.9 ms (-0.8%), and bitcode read 77.6 ms versus 79.3 ms (-2.1%). End-to-end
against the previous commit, `llvm-dis-rust` fell from 169.0 ms to 159.2 ms
(-5.8%) and `llvm-as-rust` from 193.8 ms to 190.8 ms (-1.5%). Against the C++
oracle on the same input, Rust assembly is 190.8 ms versus 691.4 ms (3.63x) and
disassembly is 159.2 ms versus 538.7 ms (3.38x), with peak RSS 35.0 MiB versus
159.2 MiB and 29.1 MiB versus 138.7 MiB. The differential suite still reports
137 pass and 0 fail.

Two experiments were measured and reverted. A single-byte fast path in the bit
reader slowed stream decoding by 11.8% because the extra branch cost more than
the narrower load. Raising inline record operands from eight to sixteen slowed
stream decoding by 32% from the larger transient records. A later sweep of four
through eight put seven slightly ahead of eight on both reads and writes, so
seven is the current cache-local size.

### Forced inlining on token and bitstream hot paths

The parser token-window accessors, `ensure`, lexer byte/name/number helpers, and
punctuation/line helpers are now `#[inline(always)]`, and `read_while` keeps its
cursor in a local. On the bitstream side, `read_bits`, `read_vbr`,
`Operands::push`, `decode_field`, and `write_bits` are forced inline. Callgrind
showed these primitives dominated record decode and encode but were being
emitted as separate calls.

On the 1,000-function mixed corpus (`taskset -c 0`, 30 iterations per process,
15 process runs, medians in microseconds):

| Mode | Before | After | Change |
| --- | ---: | ---: | ---: |
| lex-only | 4,821.2 | 4,703.1 | -2.4% |
| parse-only | 12,971.8 | 11,671.6 | -10.0% |
| bitcode-write | 4,287.1 | 4,303.6 | +0.4% (noise) |
| bitcode-read | 7,964.5 | 7,269.2 | -8.7% |
| disassemble | 11,239.0 | 10,657.0 | -5.2% |

Process-level medians after the change (11 runs, 3 warmups, CPU 0) are 71.2 ms
C++ versus 23.3 ms Rust for assembly (3.06x) and 50.5 ms versus 15.9 ms for
disassembly (3.18x), with peak RSS 64.3/61.2 MiB versus 17.6 MiB. The
release-candidate `dist` profile with PGO trained on `tests/corpus/*.ll` reaches
18.2 ms assembly and 13.4 ms disassembly against 70.4/49.3 ms C++, or 3.87x and
3.68x, at the same 17.6 MiB peak RSS.

Several alternatives measured slower and were reverted: a two-slot token array
without `Option`, an eight-slot token ring, a chunked token vector, forced
inlining of `write_vbr` without specialization and of `emit_record`, and forced
inlining of `parse_type`. `write_vbr` is now inlined together with the six-bit
specialization below, where it measured faster.
`cargo test --workspace` reports 447 passing tests, and the LLVM 23 differential
suite reports 137 PASS, 0 FAIL, 0 SKIP.

### Direct printing and six-bit VBR writes

`print_module` now writes into the final result string instead of printing into
a chunk buffer and appending, and `write_type` serves `i0` through `i128` from a
static table. The bitcode writer specializes six-bit VBR chunks, which carry
value-symbol entries and instruction operands, so masks and shifts stay
constant. `INLINE_OPERANDS` is seven after a sweep of four through eight.

In-process A/B on the 1,000-function mixed corpus (`taskset -c 0`, 30
iterations per process, 31 interleaved process runs, medians in microseconds):

| Mode | Before | After | Change |
| --- | ---: | ---: | ---: |
| print-only | 3,241.5 | 2,959.4 | -8.7% |
| bitcode-write | 4,307.4 | 3,854.3 | -10.5% |
| bitcode-read | 7,280.3 | 7,172.7 | -1.5% |
| disassemble | 10,525.0 | 10,115.4 | -3.9% |
| assemble | 16,305.2 | 15,939.6 | -2.2% |

Process-level medians moved from 23.17 to 22.54 ms for `llvm-as-rust` and from
18.82 to 18.35 ms for `llvm-dis-rust` (41 interleaved runs). Against the LLVM 23
command-line tools on the same corpus:

| Build | Tool | Rust | C++ LLVM 23 | Speedup | Rust RSS | C++ RSS |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| release | `llvm-as` | 23.03 ms | 71.70 ms | 3.12x | 7.5 MiB | 64.5 MiB |
| release | `llvm-dis` | 18.27 ms | 54.75 ms | 3.01x | 6.2 MiB | 60.6 MiB |
| PGO `dist` | `llvm-as` | 17.73 ms | 71.70 ms | 4.05x | 7.9 MiB | 64.5 MiB |
| PGO `dist` | `llvm-dis` | 15.60 ms | 54.75 ms | 3.47x | 6.2 MiB | 60.6 MiB |

The PGO build came from `tests/pgo-build.sh /tmp/mixed.ll tests/corpus/*.ll`.
These remain parser/printer/bitcode throughput measurements, not a
generated-code claim. `cargo test --workspace` passes, and the LLVM 23
differential suite reports 137 PASS, 0 FAIL, 0 SKIP.

### Numeric token fusion and VST Char6 caching

`read_number` now scans delimiters once and accumulates decimal values during
that scan, so plain integer literals skip the separate `is_float_literal` and
`parse_int_literal` passes. Floats, hex, signed literals, and values that
overflow `u64` fall back to the existing parser. The bitcode writer caches
Char6 codes for value-symbol names up to 64 bytes instead of looking up every
byte twice.

In-process A/B against `f13e743` on the 1,000-function mixed corpus
(`taskset -c 0`, 30 iterations per process, 41 interleaved process runs,
medians in microseconds):

| Mode | Before | After | Change |
| --- | ---: | ---: | ---: |
| lex-only | 4,441.1 | 4,279.4 | -3.6% |
| parse-only | 11,920.4 | 11,465.1 | -3.6% |
| assemble | 16,050.9 | 15,650.3 | -3.0% |
| bitcode-write | 3,847.6 | 3,834.2 | -1.0% |
| disassemble | 10,099.6 | 10,040.9 | -0.6% |

Process-level medians moved from 23.26 to 22.76 ms for `llvm-as-rust` and from
18.59 to 18.57 ms for `llvm-dis-rust` (61 interleaved runs). The PGO `dist`
build from `tests/pgo-build.sh /tmp/mixed.ll tests/corpus/*.ll` measured 18.89 ms
for `llvm-as-rust` against 82.34 ms for LLVM 23 `llvm-as` (4.26x), and 16.43 ms
for `llvm-dis-rust` against 63.02 ms for `llvm-dis` (3.82x), on the same corpus.
Peak RSS was 7.6/6.2 MiB for Rust versus 63.3/60.2 MiB for C++ (8.3x/9.7x
lower). The ranges include C++ startup outliers, so the paired per-run ratios
are the stable figure. `cargo test --workspace` passes (447 tests), and the
LLVM 23 differential suite reports 137 PASS, 0 FAIL, 0 SKIP.

### Short local-name map and parser inlining

Function-local names of up to seven bytes now go into a `u64`-keyed map using
the packed key that already backs the direct-mapped lookup cache. Longer names
keep the string-keyed map. This avoids hashing and storing a `Cow` for the
common `%x`, `%tmp`, and similar locals. The hot `at_ident`, `eat_ident`,
`expect_ident_is`, `expect_int`, and `expect_u64` accessors are inlined.

Against `de74ec0` in-process (`taskset -c 0`, 41 interleaved runs): parse-only
11,556.4 -> 11,232.4 us (-2.8%), assemble 15,686.5 -> 15,233.3 us (-2.9%).
Cumulative process medians against `f13e743` are 22.30 -> 21.52 ms for
`llvm-as-rust` (-3.5%); `llvm-dis-rust` is unchanged. Tests and the LLVM 23
differential suite still pass.

The PGO `dist` build from `d570226` measured by child CPU time (median of 61
interleaved runs) is 17.22 ms for `llvm-as-rust` versus 73.60 ms for LLVM 23
`llvm-as` (4.27x), and 14.81 ms for `llvm-dis-rust` versus 53.89 ms for
`llvm-dis` (3.64x). Peak RSS is 7.6/6.1 MiB versus 63.6/60.5 MiB (8.4x/9.9x
lower). CPU time removes most of the scheduler noise that affected the wall
clock figures above.

### No per-function shrink in the bitcode reader

The reader no longer calls `Function::shrink_to_fit` after each body. On the
mixed corpus every function paid four reallocations (locals 64->34, blocks
4->3, two block instruction vectors 16->1/2) to release about 0.2 MiB in total.
Removing the call keeps that slack but cuts the work.

A/B against `d570226` in-process (`taskset -c 0`, 41 interleaved runs):
bitcode-read 7,138.5 -> 6,983.8 us (-2.1%), disassemble 10,131.2 -> 9,927.3 us
(-1.6%). Peak RSS measured with a small `wait4` harness is 6.4 -> 6.6 MiB.
The parser still calls `shrink_to_fit`; removing it there made parse-only 8.8%
slower, so it stays.

PGO `dist` child CPU time (61 interleaved runs): `llvm-as-rust` 16.21 ms vs
LLVM 23 69.26 ms (4.27x), `llvm-dis-rust` 14.00 ms vs 51.55 ms (3.68x). Peak
RSS 7.8/6.6 MiB vs 63.6/60.5 MiB (8.2x/9.2x lower).

### Inline operand slice access

`Operands::deref` is now `#[inline(always)]`. It is called for every operand
lookup and decides between the inline array and the heap vector; leaving it
out of line cost a call per access.

Against `8a212d4` in-process (`taskset -c 0`, 41 interleaved runs):
bitcode-read 7,015.3 -> 6,839.8 us (-2.2%), disassemble 9,900.0 -> 9,773.0 us
(-1.1%).

PGO `dist` from `ee274a5` (61 interleaved runs, child CPU time): `llvm-as-rust`
16.61 ms vs LLVM 23 71.22 ms (4.29x), `llvm-dis-rust` 14.18 ms vs 52.43 ms
(3.70x). Peak RSS 7.8/6.6 MiB vs 63.3/60.5 MiB (8.1x/9.2x lower).

### Build large unabbreviated operand lists directly on the heap

`read_unabbreviated` used to create an empty `Operands` and call `push` for
every operand. For records above the seven-operand inline limit this rechecked
the heap branch on every push. It now fills a `Vec` directly and installs it
with `Operands::from_heap`.

Against `ee274a5` in-process (`taskset -c 0`, 41 interleaved runs):
bitcode-read 6,947.5 -> 6,834.8 us (-2.5%); disassemble was neutral.

### Specialize six-bit VBR reads

Bitcode record codes, operand counts, and most operands use six-bit VBR
chunks. `read_vbr` computed the data mask, continuation bit, and shift from a
runtime chunk width on every call. It now dispatches six-bit reads to
`read_vbr6`, which folds those constants.

Against `43cc065` in-process (`taskset -c 0`, 41 interleaved runs):
bitcode-read 6,779.6 -> 6,705.1 us (-1.1%); disassemble -1.0%; assemble was
flat.

### Cache identifier quoting and slot names

The printer re-scanned every local, block, global, and function name to decide
whether LLVM syntax requires quotes. Interning now records that decision lazily
on the first print, and the printer writes unquoted names directly. Slot locals
skip the check entirely because their interned form is the internal prefix plus
decimal digits.

Against `4724b49` in-process (`taskset -c 0`, 61 interleaved runs): print-only
2,955 -> 2,703 us (-8.5%); disassemble -2.8%; assemble flat. PGO (fat LTO)
against LLVM 23: assemble 4.30x, disassemble 3.70x, peak RSS 7.8/63.5 MiB and
6.6/60.5 MiB.

### Fast-path small slot numbers

Slot labels and operand numbers dominate decimal printing. `write_u64` now emits
values below 100 directly instead of running the divide loop and revalidating
the result as UTF-8.

Against `dae6730` in-process (`taskset -c 0`, 61 interleaved runs): print-only
2,626 -> 2,444 us (-7.0%); disassemble -2.3%; assemble flat. The PGO build is
neutral, so this mainly improves the daily non-PGO profile.

### Rejected: type-string cache

Caching the printed text of every interned type looked attractive: the printer
calls `write_type` for every operand. An eager cache built at intern improved
print-only by 7.2% and disassemble by 1.4%, but made assemble 0.4-1.3% slower.
It also materialized the full text of nested anonymous types. A test with 64
levels of duplicated anonymous structs doubles the text at each level, so the
cache tried to allocate an exponential string and the test process died.

A lazy `OnceCell` cache avoided the non-printing blowup, but the print win fell
to 3-6%, disassemble improved by less than 1.2%, and assemble still regressed
about 1.5%. The change was reverted. The identifier and integer fast paths stay.

### Cache layout-derived alignment and address-space queries

The parser asked the data layout for the same values on every instruction.
`program_address_space` split the layout string for each function, and
`integer_alignment` allocated `format!("i{bits}")` and scanned the layout twice
for each inferred load/store alignment. The parser now caches the program
address space and one ABI/preferred alignment pair per type, and invalidates
both when `target datalayout` is parsed. `integer_alignment` folds the exact
lookup and the fallback scan into one pass; the exact path still returns a
zero ABI alignment so malformed layouts stay rejected.

Two smaller fast paths skip work that cannot fail: the deferred callee
address-space check returns immediately when no function or global leaves
address space 0, and metadata finalization returns when the module has no
metadata.

Against `2b6810b` in-process (`taskset -c 0`, 101 interleaved runs, 20
iterations each): parse-only 4,148.5 -> 3,637.9 us (-12.3%), assemble
5,553.4 -> 5,048.2 us (-9.1%). Lex-only, print-only, bitcode-read, and
disassemble were flat within 1.1%.

### Hoist the program address space out of the printer

`write_call` asked the module for the program address space for every call,
which split the data layout string each time. `print_module_into` now computes
it once and passes it through the function, instruction, and call printers.

Against `3ac6216` in-process (`taskset -c 0`, 81 interleaved runs, 50
iterations each): print-only 986.5 -> 793.5 us (-19.6%), disassemble
3,490.6 -> 3,315.0 us (-5.0%). Parse and assemble were flat.

### Cut bitcode reader allocations

`read_body` kept a second `Vec<InstId>` just to translate metadata attachment
ordinals. The function instruction arena is append-only and the ordinal is its
index, so the reader now validates and indexes the arena directly. Function
value and block buffers are reused across functions, and non-phi instruction
results skip a redundant local type/definition store.

Against `bcb3bd1` in-process (`taskset -c 0`, 101 interleaved runs, 20
iterations each): bitcode-read 2,500.4 -> 2,433.9 us (-2.7%); disassemble
3,325.4 -> 3,266.3 us (-1.8%).

### Cache bitcode value names

VST records repeat the same local and block names in every function. The reader
now caches resolved symbols: short names use an exact packed key, longer names
use a hash plus byte verification so a collision cannot return the wrong
symbol. This skips UTF-8 conversion and the interner lookup on repeated names.

Against the allocation change above: bitcode-read -4.1%; disassemble -3.4%.
On a corpus with long function and local names, the reader is 6.9% faster and
disassembly 5.2% faster than before either reader change.

### Define bitcode functions and globals in place

`function_or_insert` created a placeholder `Function` and split the data layout
for every new function, then `define_function` immediately overwrote it. The
reader now appends new functions directly and only reuses an existing
placeholder; globals and aliases follow the same path.

Against the name-cache build: bitcode-read -5.0%, disassemble -3.8%.

### Reserve parser function slots without a layout split

`parse_function` called `function_or_insert`, which built a placeholder and
split the data layout for every function. `reserve_function` allocates the same
placeholder slot without consulting the layout, and globals now use
`define_global_or_insert` instead of a separate placeholder and definition.

Against the previous build: parse-only -3.3%, assemble -2.3%.

### Flatten deferred writer records

The writer buffered each record as an `Operands` value, copying every operand
into a fixed 88-byte slot before emitting the block. Deferred records now share
one operand vector and a compact `(code, start, len)` list. This removes the
per-record copy and keeps the plan code working on slices.

Against the pre-change build: bitcode-write -8.8%, assemble -4.0%.

Cumulative against `2b6810b`: parse-only -16.0%, print-only -19.0%, assemble
-14.5%, bitcode-write -8.7%, bitcode-read -9.9%, disassemble -12.5%, verify
-14.8%. Lex-only is flat. On the long-name corpus, bitcode-read -10.2% and
disassemble -12.5%.

### Use-list order, declaration ordering, and debug uniquing

`uselistorder` and `uselistorder_bb` now round-trip through the module,
`USELIST_BLOCK` records, and the reader, and block predecessor comments follow
the recorded order. Undefined functions referenced by calls are collected and
resolved like LLParser's `std::map`: groups are sorted by the requested name,
same-name groups keep the use-list order, and the declarations move after the
module's explicit definitions. A function that was first referenced by a call
now takes its definition position instead of the call-site position.

Intrinsic declarations rewritten by `UpgradeIntrinsicFunction` (ctlz, cttz,
lifetime, objectsize, masked, invariant, coro.end, and the NVVM legacy names)
are collected before the upgrade passes and moved after the module, matching
LLVM's append-on-upgrade order. Identical debug nodes now share one identity
through the parser's debug-node cache, so duplicate `!DIBasicType()` and
`!DICompositeType(...)` definitions collapse to one numbered node.

On the 523-file upstream assembler corpus (C++ accepts 244), writer mismatches
stay at 17 and reader mismatches at 3, with 224 exact matches. The remaining
writer mismatches are dominated by module summaries and by C++'s lazy bitcode
materialization reordering declarations that Rust has not yet canonicalized.
The ordering changes make the declaration stream match C++ structurally, but
do not add exact matches until the remaining intrinsic renames land.

The release tools on the 1000-function mixed corpus (1,308,925 bytes, 11 runs
after 3 warmups, `taskset -c 0`) measured 72.6 ms C++ / 21.9 ms Rust assembly
(3.3x) and 51.1 ms / 15.3 ms disassembly (3.3x), with 16.3 MiB peak RSS versus
64.6 MiB and 61.0 MiB. On the accepted upstream corpus, the Rust assembler took
0.43 s against 2.95 s for C++ (6.8x, same 244 inputs). A stripped
`llvm-as-rust` is 3.2 MiB; the C++ tool needs the 148 MiB `libLLVM.so.23.1`.

### Current bitcode reader parity

The Bitcode suite check runs the C++ `llvm-dis` oracle and the Rust tool over
every `.bc` file under `llvm/test/Bitcode`, comparing text output. Latest run:
374 exact, 22 diffs, 0 failures, 122 inputs the C++ oracle itself rejects. The
remaining diffs are legacy pre-3.9 compatibility modules and ThinLTO summary
inputs, mostly old type-attribute upgrade and stack-alignment details.

On the same 80-file, 89 KB Bitcode corpus with `taskset -c 0`, five process
medians after warmup: C++ `llvm-dis` 16.1 ms/file, Rust `llvm-dis-rust` 4.0
ms/file (4.0x). Peak RSS is 53.8 MiB for C++ against 10.9 MiB for Rust. A
stripped Rust `llvm-dis-rust` is 3.0 MiB; the C++ tool needs the 148 MiB
`libLLVM.so.23.1`.

### Differential oracle

The C++ oracle is LLVM 23 from apt.llvm.org. Installing the prebuilt package
does not build LLVM:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key |
    sudo gpg --dearmor -o /etc/apt/keyrings/apt.llvm.org.gpg
echo 'deb [signed-by=/etc/apt/keyrings/apt.llvm.org.gpg] http://apt.llvm.org/trixie/ llvm-toolchain-trixie-23 main' |
    sudo tee /etc/apt/sources.list.d/llvm-23.list
sudo apt-get update
sudo apt-get install -y llvm-23
LLVM_BIN=/usr/lib/llvm-23/bin tests/differential.sh
```

The last run against LLVM 23.1.8 reported `PASS=137 FAIL=0 SKIP=0`.

`tests/bench.py` runs the same 1000-function mixed corpus through both tool
chains. Process-level medians include C++ startup:

| Tool | C++ LLVM 23 | Rust | Speedup | C++ RSS | Rust RSS |
|---|---:|---:|---:|---:|---:|
| `llvm-as` | 77.8 ms | 21.2 ms | 3.67x | 64.3 MiB | 16.3 MiB |
| `llvm-dis` | 54.8 ms | 15.3 ms | 3.58x | 61.1 MiB | 16.3 MiB |
