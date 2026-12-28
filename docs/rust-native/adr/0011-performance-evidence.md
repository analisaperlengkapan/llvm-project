# 0011: Performance evidence: what is measured, how, and what a number may claim

- Status: Accepted
- Date: 2026-12-16

## Context

ADR-0007 sets performance gates; rule R2 forbids a 3% regression; rule R4
allows only generated numbers in the docs. None of them said exactly how a
number is made, so the same question got different answers.

- **One build, three RSS figures.** One llvm-dis-rust build measured
  7,992 KiB as the linker wrote it and 7,808 KiB as a copy, with ASLR off.
  With ASLR on, it fell into two modes 3-4% apart: the perf guard's whole
  tolerance.
- **The perf guard flipped between pushes** that changed little
  (+1.56%, then +4.78%).
- **Different build profiles.** The guard built release (thin LTO) while
  the M1 gate is judged on `dist` (fat LTO). A profile change hid a 10% code
  growth.
- **One input only.** The perf guard measured `mixed-1000`, which has no
  metadata. Most of llvm-rs's code paths, and rustc's real output, were
  never guarded.
- **No proof of equal work.** The full benchmark did not check that Rust
  and C++ wrote the same output. A tool that does less work looks faster.
- **Wall-time ratios without an interval.** A speedup of 2.02x from 11
  runs on a loaded machine was reported as a pass.

The owner asked for a method that is strict, exact (one reading, no room
for dispute), objective, accountable (every number traceable to its data),
and easy to review.

## Decision

### 1. Metrics

Every metric is defined once, here. A report names the metric, never a
paraphrase of it.

| Metric | Definition | Deterministic | Gated per PR |
| --- | --- | --- | --- |
| **instructions** | valgrind cachegrind `I refs` of one run, under `taskset -c 0` | yes | yes |
| **peak RSS** | the largest resident set of one run, counted from its page tables (`smaps_rollup`) each time it enters a system call, of a fresh copy of the binary (written in one `write` to a tmpfs), under `taskset -c 0` and `setarch <arch> -R` (ASLR off) | yes: repeats to a few pages | yes |
| **peak heap** | valgrind DHAT `t-gmax` bytes, under `taskset -c 0` | yes: repeats to the byte | yes |
| **wall time** | `perf_counter` around fork, exec and wait, under `taskset -c 0` | no | never |
| **CPU time** | `ru_utime + ru_stime` of the child | no | never |
| **.text bytes** | the ELF `.text` section size | yes | no (reported) |

`taskset -c 0` also makes the tools use one thread: their pools follow
the affinity mask. Peak RSS without ASLR off is **not a measurement**. If
`setarch -R` is denied, for example by Docker's default seccomp profile,
the tools stop with an error saying how to allow it. They never fall back
to a noisier number.

**`/usr/bin/time %M` is not peak RSS.** It reports `ru_maxrss`, and since
Linux 6.2 the kernel counts a process's pages per CPU and adds a CPU's
count to the reported total only once it reaches max(32, 2 × CPUs) pages.
On the 48-CPU development machine `ru_maxrss` therefore moves in steps of
384 KiB and misses up to one step for each kind of page; on a 4-CPU runner
the step is 128 KiB. On 2026-12-22 a program that touched 48 KiB more on
each run showed it: its page tables grew by 48 KiB each time, `ru_maxrss`
by 0 or 384 KiB. The tools trace the measured run instead (`ptrace`, needs
no privilege for one's own child). Without memory pressure a resident set
shrinks only in a system call, so a reading before each call includes the
peak.

### 2. Builds

- **Rust: `cargo xtask dist`**, for both sides of every comparison: the
  `dist` profile (fat LTO, one codegen unit) and the layout step below. The
  base is built with the head's `[profile.*]` tables and layout step, so a
  change to either is never measured as a code change. Such a change is
  evaluated on its own, before and after.
- **C++: `build/oracle-perf`** (Release, no assertions, LLVM's libraries
  linked statically), at the upstream commit the branch is based on
  (ADR-0003), with its `llvm-as` and `llvm-dis` linked again by the layout
  step. Its CMake settings and compiler version are recorded in the report.
- **The layout step** (`rn_layout.py`, added 2026-12-22) places the functions
  a tool runs next to each other. The kernel maps code in blocks of 64 KiB
  around each page a run touches, so a tool whose used functions are
  scattered holds most of its `.text` in memory. The step runs the linked
  tool on training inputs, records each function it enters, and links again
  with that list as lld's `--symbol-ordering-file`. It changes no code. The
  list is made anew for every build and never stored, because names change
  with the code. A binary that does not follow its list is an error.
- **Both sides get what one side gets.** A build or link option that is not
  part of LLVM's or llvm-rs's code (layout, PGO, BOLT, static linking) goes
  to both sides of a comparison, or to neither.
- **Identity.** Every report records each binary's SHA-256 and `.text`
  size, the head commit, whether the tree had uncommitted changes, and the
  upstream base.

### 3. Inputs

- **Training inputs are not measured.** The manifest lists the layout step's
  inputs apart, as `layout_training`: one Rust program, compiled at
  opt-level 0 with debug info and at opt-level 3. No measured input comes
  from that program, so a layout is always judged on inputs it was not made
  from.
- **Named and reproducible.** Inputs are listed in
  `utils/rust-native/bench-inputs/manifest.json`. Each has a generator
  command run from this repository, and a report records each input's size
  and SHA-256.
- **Byte-identical on every machine.** Each generator writes the same bytes
  everywhere. `rustc-debug` uses the rustc pinned in
  `llvm-rs/rust-toolchain.toml` (its LLVM decides the IR), and remaps its
  source, working and `rust-src` directories to fixed names. The manifest
  records its SHA-256, and another result is an error.
- **What each input covers:**
  - `mixed-1000`: the M1 gate corpus, no metadata;
  - `rustc-debug`: real rustc output with full debug info;
  - `metadata-4000`, `debug-records-4000`, `constants-4000`: generated
    stress inputs for those paths.
- **Perf guard inputs:** `mixed-1000`, `rustc-debug` and `metadata-4000`,
  marked `guard`. That is code, real debug info and module metadata.
- **ADR-0007 gate input:** `mixed-1000` (marked `adr_0007_gate`), as
  ADR-0007 states.

### 4. Validity: equal work first

A Rust number only counts when the Rust tool did the same work as C++.

- **llvm-as:** the Rust bitcode, printed by C++ `llvm-dis`, must equal the
  C++ bitcode printed the same way.
- **llvm-dis:** reading the bitcode C++ `llvm-as` wrote, Rust's text must
  equal C++'s.
- **Normalization:** only the `; ModuleID` line, which names the file, is
  dropped.

A row that fails is marked INVALID, and none of its numbers enter a
verdict. So is a row whose tool fails, as an older revision may on an input
it cannot read; the other rows are still measured. The perf guard also reports, without gating, whether base and head
wrote the same output, so a reviewer sees when a performance change comes
with an output change.

### 5. The perf guard (every PR, rule R2)

`cargo xtask perf-guard <base>` measures base and head on the same machine,
in the same job, interleaved (base, head, base, head, ...).

- **What is gated**, for both tools:
  - instructions (median of 3) and peak heap (median of 2), on every guard
    input: a regression is head/base − 1 > **1%**;
  - peak RSS (minimum of 3), on the guard inputs the manifest marks
    `rss_gate` (`rustc-debug`): a regression is head/base − 1 > **3%**.
- **Why RSS gets 3%, and only on the large input.** The binary's mapped
  code is part of peak RSS, and the kernel maps it in fault-around blocks
  of 64 KiB around the pages the run touches, so moving code changes how
  many blocks a run needs. On the small inputs the tool's own pages are
  about a third of the total: a change that only shrank `.text` by 23 KiB
  moved peak RSS by +168 KiB on `mixed-1000` (+1.9%) and by −32 KiB on
  `rustc-debug` (−0.1%). So peak RSS is gated where such a step stays well
  under the tolerance, and reported, exactly, for the other inputs. Real
  allocation growth is caught on every input by the peak heap, which has
  no such step and gets the tighter limit, like instructions.
- **Invalid measurement:** the repeats of a gated value spread by more than
  0.5% ((max − min) / min). Then the guard exits 2 instead of judging
  noise. A deterministic metric that does not repeat means the environment
  is wrong, or the tool is not deterministic. There is no second try: the log
  has every value, and the cause is to be found. On 2026-12-28 peak RSS
  alternated between two values 1.5% apart, because llvm-as-rust parsed
  metadata on a second thread even on one CPU.
- **Exit status:** 0 pass, 1 regression, 2 invalid or not measurable. That
  includes a manifest in which no input gates one of the three metrics.
- **What is reported but not gated:** peak RSS of the inputs without
  `rss_gate`, `.text` bytes, every sample, the spreads, and whether base
  and head wrote the same output.
- **Where the report goes:** a JSON file and a Markdown table. CI appends
  the table to the job summary.
- **Rule R2** in AGENTS.md states these limits.

Wall time is never gated per PR. On a shared runner it varies by more than
3%, so a wall-time gate would fail at random. Instructions are a proxy for
it: they miss cache and branch effects. A change that is faster with more
instructions says so in its PR, with `cargo xtask bench` numbers.

### 6. The full benchmark (milestones, and any speed claim)

`cargo xtask bench [--revision REV]...` measures C++ and each Rust build on
every input and both tools, after the validity check.

- **Wall and CPU time:**
  - 3 warmups, then 31 rounds;
  - each round runs every side once, in an order drawn from a seeded
    random generator; the seed and every order are recorded;
  - per side: median, min, max and median absolute deviation.
- **Speedup:** median(C++ wall) / median(Rust wall), with a 95% percentile
  bootstrap interval (4,000 resamples, fixed seed). The same samples always
  give the same interval.
- **Ratios:** peak RSS (minimum of 5), instructions and peak heap, each as
  Rust / C++.
- **Verdict on the ADR-0007 gate**, conservatively:
  - speed **PASS** when the interval's lower bound is at least 2.0x;
  - speed **FAIL** when its upper bound is below 2.0x;
  - speed **INCONCLUSIVE** otherwise;
  - peak RSS **PASS** when Rust/C++ is at most 0.5. It is deterministic,
    so it gets no interval.
- **No wall-time verdict** when other programs' 1-minute load average went
  above 0.5, or more than 10% of samples waited (wall above 1.5x CPU). The
  load is read before the first run and after every row. After the first run
  1.0 is taken off it: the benchmark itself keeps one CPU busy.
  The report says which of the two applied. The deterministic metrics stay
  valid.
- **Stages.** `--revision REV` (repeatable) builds older revisions with the
  same profile, and adds them as columns. That shows each stage of the
  work under one method.
- **Output.**
  - JSON with every sample, and Markdown for review.
  - `--update` writes `docs/rust-native/status/perf-baseline.{json,md}`, and
    refuses a run that must not be quoted: uncommitted changes, changed
    settings, missing inputs, tools without the layout step, an INVALID row,
    or no wall-time verdict.
  - Rule R4: a performance claim in the docs quotes those files and nothing
    else.

### 7. What this method does not cover

- **The scaling probe** (`cargo xtask scale`, BENCHMARKING.md) compares a
  tool with itself on N and 8N copies of a construct. Its CPU time ratios
  decide whether a tool is linear and are never quoted as performance.
- **Numbers in this ADR** are dated evidence for the method, not
  performance claims about llvm-rs (rule R4).

### 8. Changing this method

- **Changes go through this ADR.** A change to a metric, an input, a
  threshold or the build rules supersedes this ADR or amends it in the same
  PR. Thresholds are never loosened to make a PR pass.
- **New inputs are added before the change they guard.** A new guard input
  is added in its own PR, so the change it guards is measured against a
  base that already has it.

## Alternatives rejected

- **Wall time in CI with a wider tolerance.** It would gate noise, or miss
  real 3% regressions.
- **ASLR on, minimum of many runs.** That is the method this ADR replaces.
  The two RSS modes still crossed the tolerance, and the result depended on
  how the linker wrote the file.
- **Dropping peak RSS from the guard, gating only instructions and heap
  at 1%.** That was proposed when RSS, measured with ASLR on, moved by
  2.7% between runs of the same revision. Most of that was `ru_maxrss`
  rounding (section 1). Counted from the page tables, with ASLR off on
  fresh copies on a tmpfs, it repeats to a few pages. And it is the metric
  ADR-0007 sets a gate on, so it stays guarded.
- **Gating `.text` bytes.** Code size is real memory, but peak RSS already
  includes the pages that are actually mapped. Gating both would count it
  twice.
- **A stored baseline.** Base and head measured in the same job need no
  baseline, and no machine identity to trust.
- **Comparing against a distro LLVM.** Ruled out by ADR-0003: a
  dynamically linked libLLVM inflates the speedup.
- **Linking glibc into the Rust tools only.** It was proposed on 2026-12-22
  to lower peak RSS. It lowers it for any program, C++ LLVM's tools more
  than ours: with both sides linked that way the ratio did not move
  (`llvm-as` on `mixed-1000`: 0.513 before, 0.514 after). It would have
  passed the gate through an unequal comparison. DHAT also sees no
  allocation in a static binary, so the heap metric would read zero.
- **Storing the function order in the repository.** Names change with the
  code and with the compiler, and the linker skips a name it does not find:
  a stored list decays without a sign.

## Consequences

- **More time per PR.** The perf guard runs three inputs, adding a few
  minutes to `rn-oracle-gates`, and the layout step links each tool twice,
  with fat LTO each time. `rustc-debug` needs the pinned toolchain,
  which CI installs anyway.
- **A stricter guard.** It covers metadata and debug-info paths that the
  old guard never measured, so a change can now fail the guard where it
  passed before. That is the intent.
- **Reproducible from a fresh checkout.** Every number in `status/` can be
  regenerated, and its inputs and binaries checked by hash.
