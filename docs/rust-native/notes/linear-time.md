# Linear time: rules and the patterns M1 got wrong

Every llvm-rs tool must take time and memory linear in its input (rule R2,
the scaling probe). The perf guard cannot see a quadratic path: its corpus
has fixed sizes, and a construct repeated a few times costs nothing.
Fuzzing, review and `rn_scale.py` found many quadratic paths in M1; the
eleven patterns below cover them, each with the fix that replaced it. The
commits named here hold the numbers.

## How it is enforced

| Where | What | When |
| --- | --- | --- |
| `utils/rust-native/rn_scale.py`, `cargo xtask scale --check` | every tool measured at N and 8N on one shape per construct; fails over 8x (the ideal ratio) in time; up to 1.5 times that, the instruction count and the time at 64N decide, and for a run under 25 ms, the instruction count | `rn-oracle-gates` on every PR |
| `llvm-rs/clippy.toml` | `HashMap::clear` and `HashSet::clear` are disallowed: use `ClearForReuse` | `cargo xtask ci` (clippy `-D warnings`) |
| `rn-port` skill | a new looped construct gets a shape | while porting |
| `rn-parity-reviewer`, `rn-perf-analyst` | review against the list below | before a commit |

A probe shape that would have failed before a fix goes in with the fix.
`--cxx` adds the C++ column: when C++ is quadratic too, Rust still must not
be (ADR-0007), and the commit says so.

## The patterns

Each names the shape of input that triggers it. "n" is the count of the
repeated construct.

1. **A linear search per element over a growing list.** `Vec::contains`,
   `iter().position`, `find` or a scan of every slot, once per record,
   block, label or attribute: n². Use a map or a dense index built once.
   - parser block labels (`look up block labels in O(1) while parsing`);
   - metadata attachment kinds (`index long attachment lists by kind`);
   - GC names (`number GC names once per module`);
   - typed pointer element types (`type old pointers from their own
     slot`): a scan of every pointer slot per record.
2. **Copying a shared list to change one element.** `to_vec()` then set,
   or `Arc::make_mut` on a list that many items share, per element: n².
   Append in place (`append function attachments without copying the
   list`), or share the `Arc` and copy only when the item needs its own
   (`share function attribute lists while reading`).
3. **Rebuilding an index per merge.** Building a key map of the whole
   result for each list merged into it: n² over many lists. Keep one map
   for all merges (`write a function attribute set once`).
4. **Per-item work on shared data.** Normalizing, joining or hashing a
   group's text once per function that uses it costs functions × group
   size. Memoize by the shared id (`normalize each attribute group's text
   once when printing`, `share function attribute lists while reading`).
   Bitcode shares constants that text must repeat: a scan of an
   aggregate's elements per use (is it zero, a splat, one struct field)
   costs users × lanes, and is exponential when nested aggregates share
   elements. Keep the answer per `ConstId` (`scan a shared vector struct
   index once`, `check each shared aggregate once when printing`). Only a
   bitcode shape in `rn_scale.py` can show this.
5. **Order-sensitive keys for sets.** `#0 #1` and `#1 #0` are one set in
   C++. Keyed by the list, each order made its own copy and group: n
   copies of a long attribute. Key sets by an order-free hash and compare
   as sets.
6. **Hashing or unescaping a long value to get a short key.** Keying a
   string attribute by parsing its whole value. Read only the part the key
   needs, and check the rest without copying it.
7. **Clearing a table kept across items.** `HashMap::clear` costs the
   capacity, not the length: after one large function, every later small
   one paid for it. `ClearForReuse::clear_for_reuse` drops the storage
   when the last use filled little of it (`clear reused tables without
   paying for the largest use`). Clippy enforces this one.
8. **Recursion on input-controlled depth.** A recursive walk of nested
   types, constants or metadata overflows the stack on a deep input, and a
   walk with no visited set loops on a cyclic one. Walk with an explicit
   stack and a state per node (`types_reaching_a_cycle`,
   `first_recursive_definition`); make queries that run before the
   verifier safe on invalid input (`reject recursive structs where C++
   does, and size them safely`). Reusing a per-root answer as context
   makes a diamond double the work at every level; mark each node visited
   once per root (`loop_metadata_cyclic_diamond`).
9. **Checking each definition against everything before it.** C++ walks
   each new struct body's whole subtree (`StructType::checkBody`), which
   is quadratic for a chain. Find the same answer in one linear pass, and
   pay more only on the error path (one walk, then a binary search over
   the definitions).
10. **Letting hash order choose a result.** Taking "the first match" from
    a `std` `HashMap` (random seed per process) both scans every entry and
    gives a different answer from run to run. Keep the answer in a map
    filled in input order, or pick by a stable rule (lowest index).
11. **A hash function that clusters the keys it is given.** `FastHasher`
    mixed short ASCII keys so weakly that `"flag0"`, `"flag1"`, ...
    landed in a handful of buckets: inserting n metadata strings became
    n² while every loop looked linear. Avalanche the final value
    (`FastHasher::finish`), and test the distribution of realistic keys,
    not only that hashing runs. The probe shape is
    `global_attachments_with_module_flags`.
12. **Hash maps for dense, index-keyed side tables.** Locals and
    instructions already have dense ids. Keeping the overflow of a packed
    field in `HashMap<LocalId, _>` or `HashMap<InstId, _>` paid hashing and
    one allocation per entry once a module passed 4,095 types or 65,535
    locals (`struct_return_calls`): use a `Vec` indexed by the id, with a
    sentinel for empty slots. A type can also live in two maps (`map` and
    `named`): one entry per named type doubled the table and cost
    `named_types_wide` 11.9x until `named` became the only key.
13. **Walking one chain for each of its users.** n tags that name the types of
    one chain, or n roots behind one chain of casts, each walk to the same
    end: n². Keep the end for every link that was passed
    (`gcroots_behind_one_chain`, `tbaa_nested_structs`), or a jump further up
    where the answer depends on the user (`tbaa_scalar_type_chain`). One case
    is left, as in C++: tags with n different offsets into structs that are
    nested n deep cost the depth each, since no two of their paths are equal.

## Before writing a loop over input

- What does each iteration cost, as a function of the input? If it is
  not O(1) or O(this element), where does the rest come from?
- Does anything grow across iterations that an iteration scans, copies,
  clears or rebuilds?
- Is the depth of any recursion set by the input?
- Is there a shape in `rn_scale.py` with many of this construct, and one
  with a few large ones? Add it if not, and run
  `cargo xtask scale --check --shape <name>`. If bitcode can share what
  the construct uses, write a bitcode shape (`rn_typed_bitcode.py`).
