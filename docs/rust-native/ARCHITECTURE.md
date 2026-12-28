# Architecture of llvm-rs

This describes the target design. Decisions with alternatives are recorded in
`adr/`; this file gives the shape and the rules that follow from it.

## Where speed and memory come from

Rust itself does not make a compiler faster: bounds checks, generic code
duplication (monomorphisation) and `Rc<RefCell<_>>` graphs can make it slower.
llvm-rs aims for 2x lower compile time and memory (ADR-0007) through design:

1. **Compact, index-based IR.** Arenas and dense `u32` indices instead of heap
   objects linked by pointers. Values, instructions and blocks are rows in typed
   tables (`IndexVec<InstId, InstData>`), and operands are small inline arrays.
   Fewer allocations, better cache locality, cheap cloning and freeing.
2. **Function-level parallelism.** LLVM processes one module on one thread
   (rustc compensates with codegen units). llvm-rs runs function passes and
   O0 codegen per function in parallel, with module-level work kept small.
   Output stays deterministic (below).
3. **Streaming.** Lower, emit and free each function as soon as it is
   finished. Peak memory follows the largest function, not the whole module.
4. **Bump allocation per function** for scratch data; no global allocator
   traffic in hot loops.
5. **A dedicated O0 path.** Direct selection and fast register allocation
   without the general optimising machinery (M4).

Every claim above must be shown by the benchmark protocol
(`BENCHMARKING.md`) before it is relied on.

## Layers and crates (target layout)

```
tools/ (llvm-as-rs, llvm-dis-rs, opt-rs, llc-rs, llvm-mc-rs, ...)   rustc-backend/
   │                                                                  │
passes ── transforms ── analysis                                     │
   │                                                                  │
codegen ── target-x86 / target-aarch64 / ...  ◄── tablegen (build time)
   │
mc ── object ── debuginfo
   │
verifier  asmparser  asmwriter  bitcode  autoupgrade
   │
ir (types, constants, values, instructions, metadata, debug records)
   │
adt (arena, IndexVec, interner, bitsets, APInt/APFloat)   support (diag, errors, fs, threads)
```

Dependencies point downwards only. `rustc-backend` depends on `ir`, `passes`,
`codegen` and `object`, and is the only crate that uses rustc's
`rustc_private` crates (nightly, ADR-0004).

The imported Track B crates (`support`, `ir`, `bitcode`, `tools`) are split
into this layout in M1.

## IR memory model (ADR-0002)

- `Module` owns the tables. `TypeId`, `ConstId`, `GlobalId`, `FuncId`,
  `BlockId`, `InstId` and `MetadataId` are `u32` newtypes. No IR object holds a
  reference to another; it holds an id.
- Types and constants are interned (uniqued) per module, so equality is id
  equality.
- Instruction operands are an inline small array with heap fallback (four
  inline operands were best on the M1 corpus).
- Use lists (def-use chains) are computed on demand by the analyses that need
  them, not maintained eagerly by every mutation. Passes that need them
  request an analysis result that is invalidated through the pass manager.
- Names are interned symbols; source text is borrowed while parsing.
- Functions can be detached from the module for parallel processing. Interned
  module data is read-only during the parallel phase, and new interned items
  are merged back in a fixed order.

## Determinism

The same input and flags must give byte-identical output, whatever the thread
count. Rules:

- Parallel phases produce per-function results that are merged in function
  order, never in completion order.
- Work that is split gives what the serial code gives, whatever the number of
  CPUs. `llvm-as-rust` once cut the metadata of a large module into as many
  parts as there were CPUs, and wrote other bitcode, with other metadata
  numbers for some modules, on each kind of machine. The fuzz target
  `assemble` compares the two parsers, down to the id of each entry.
- Hash maps are never iterated to produce output. Use ordered or index-based
  tables, or sort before emitting.
- CI checks determinism by running the same build twice and with 1 vs N
  threads (rule R2), on each corpus file as it is and, for text, after a
  comment that makes it large enough for the parallel parser.

## Errors, diagnostics, panics

- Recoverable errors use `Result<T, Error>` with source spans. Diagnostic text
  matches LLVM where lit tests check it.
- A panic is a bug (R7). Inputs from files are untrusted: parsers, readers and
  decoders are fuzzed.
- Allocation failure aborts, as in LLVM.

## Unsafe code

`unsafe_code` is forbidden workspace-wide. If a measured hot spot needs it
(for example SIMD in a lexer), the exception requires an ADR, a separate
module with `#![allow(unsafe_code)]`, `// SAFETY:` comments on every block,
Miri tests, and a review by `rn-unsafe-auditor`.

## Targets come from TableGen (ADR-0005)

LLVM describes registers, instructions, encodings, calling conventions and
scheduling models in `.td` files: about 660k lines for the targets. Hand-porting
that data would be impossible to keep in sync. llvm-rs reads the same `.td`
files (oracle paths, unmodified) with its own TableGen implementation and
generates Rust tables at build time. When upstream changes a `.td` file, a
rebuild picks it up.

## Integration with rustc (ADR-0004)

rustc reaches LLVM through `rustc_codegen_llvm` and C++ wrappers
(`compiler/rustc_llvm/llvm-wrapper/*.cpp`) that call LLVM's C++ API.
llvm-rs cannot plug in there without C++. Instead `rustc-backend` implements
the backend-neutral `rustc_codegen_ssa` traits, as `rustc_codegen_cranelift`
and `rustc_codegen_gcc` do. Until that exists (M5), rustc-produced bitcode
(`--emit=llvm-bc`) is the integration test input for `llc-rs`.

## Build profiles

| Use | Profile | LTO | codegen-units |
| --- | --- | --- | --- |
| Edit and test loop | `dev` | off | default |
| Daily performance runs | `release` | thin | 16 |
| Release candidate, final benchmarks, bootstrap | `dist` | fat | 1 |

`cargo xtask dist` builds the tools that ship: the `dist` profile, and a second
link that places the functions a run enters next to each other (ADR-0011).

PGO and BOLT are compared only against a C++ oracle built the same way
(BENCHMARKING.md).
