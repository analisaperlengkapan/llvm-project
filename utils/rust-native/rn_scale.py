#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Scaling probe: does any tool grow faster than its input?

Each shape writes a module with N and with 8N copies of one construct (blocks,
phi operands, attribute groups, named metadata, ...). A tool that is linear in
the input takes about 8 times as long on the larger module; a quadratic one
takes 64 times as long. The perf guard (rn_perf_guard.py) measures one fixed
corpus and cannot see this, and a fuzzer finds it only as a timeout.

Measured per shape as CPU time (user + sys), best of --runs, with each tool
pinned to one CPU, so that its thread pool has one thread and the load of
the machine matters little:

  rust as          llvm-as-rust, with the verifier
  rust as -nv      llvm-as-rust -disable-verify (parser and writer only)
  rust dis         llvm-dis-rust on the bitcode llvm-as-rust wrote
  rust dis -d      the same, -disable-output (reader only)
  rust dis (C++)   llvm-dis-rust on the bitcode C++ llvm-as wrote  (--cxx-bin)
  C++ as, C++ dis  the oracle, for comparison                      (--cxx-bin)

A shape marked reader-only measures the parser, writer and reader but not
printing: some inputs, like many functions sharing one wide parameter group,
must expand that group into every function when printed, so only the tools
whose output is linear in the input are measured.

A bitcode shape writes the bitcode itself (rn_typed_bitcode.py), for what
no llvm-as writes: typed pointers, or one constant shared by many users.
It is measured with llvm-dis only:

  rust dis         llvm-dis-rust (reader and printer)
  rust dis -d      llvm-dis-rust -disable-output (reader only)
  C++ dis          the oracle, for comparison                      (--cxx-bin)

--check fails when a Rust tool fails on a shape, or grows faster than its
input. The growth is normalized to an 8x input: shapes with numbered
names make the larger source more than 8 times larger (8.9x for some), and a
linear tool grows with those bytes, not with the count. With G the input
growth, the gate fails when T(8N)/T(N) > G * --max-growth / 8, so the default
--max-growth 8 allows no time growth per byte. A shape over the limit is
measured again with three times the runs before it counts: a linear tool
grows 5 to 10 times, a quadratic one about 64, and the second measurement
keeps a noisy machine from failing the first kind. The limit of 8 is the
ideal ratio for an 8x input; n log n (10.4 at N=1,000) and n^1.5 (22.6) both
fail.

A tool still over the limit after the second measurement fails at once when
it is over --time-ceiling times the limit. Below that, instructions decide:
valgrind's cachegrind (--valgrind) counts what the tool executes at N and at
8N, on one CPU, and the same limit is applied to that count. The count is the
same on every run, so a linear tool that takes somewhat more than 8 times as
long because more of the larger module misses the cache passes.

Instructions do not show everything. The kernel's work for the tool (page
faults, zeroing fresh pages, reading files) is not in the count, and copying
memory or following pointers takes few instructions for its time. A tool over
the time limit with a linear count is therefore also run at 64N, where
whatever is quadratic is eight times as large a part. It fails when its time
grows from 8N to 64N by more than --larger-ceiling times the limit: a linear
tool reached 1.9 times there, because its data leave the cache, and one with a
quadratic part of a quarter of the time at 8N is at 2.75. And it fails when
its time in the kernel, which no cache excuses, grows by more than the input
does by over a tenth of the tool's time. When valgrind cannot run, the time
verdict stands.

A tool that takes less than --min-ms at 8N is not timed: process start-up is
too large a part of so short a run. About half of the measurements are like
that, and there the instruction count alone decides, against the same limit.
Those counts do not depend on the load, so --jobs of them run at once after
the timed part. A tool over the limit is counted once more at 64N, and fails
when the bytes from 8N to 64N cost more each than those from N to 8N. Small
bitcode is in part headers and the path of its source, which cost less to read
than the rest, so a linear tool can seem to grow by some percent; what is the
same at every size does not count in the added bytes, while growth that is not
linear is larger there. A tool that could not be counted fails the check,
because nothing shows that it is linear.

All of this runs on one CPU, where llvm-as-rust has one parser. For a source
of 8 MiB or more that ends with metadata it has two, on two threads, and
merges what they read. Each shape that ends with metadata is therefore also
assembled on two CPUs, after a comment of 8 MiB, at N/8, N and 8N. Its
instructions decide: the bytes from N to 8N must not cost more each than those
from N/8 to N, which leaves out the comment. At N they must also show that the
parts were merged: NOT_MERGED lists the shapes where they are dropped.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import os
import queue
import re
import resource
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import NamedTuple

import rn_bitcode_shapes
import rn_typed_bitcode

SHAPES = {}
# Shapes whose input every tool must reject: only llvm-as runs, and exit
# status 1 is the expected outcome. Error paths must stay linear too.
REJECTED = set()


def rejected(fn):
    REJECTED.add(fn.__name__.rstrip("_"))
    return fn


def shape(base, rust_only=False, reader_only=False):
    def wrap(fn):
        SHAPES[fn.__name__.rstrip("_")] = (base, fn, rust_only, reader_only)
        return fn

    return wrap


@shape(4000)
def functions(n):
    return "".join(f"define void @f{k}() {{\n  ret void\n}}\n" for k in range(n))


@shape(4000)
def datalayout_address_spaces(n):
    # Every pointer specification with a name of its own: the names are
    # checked against each other.
    specs = "-".join(f"p{k + 1}(a{k}):64:64" for k in range(n))
    return f'target datalayout = "e-{specs}"\n@g = global i32 0\n'


@shape(4000)
def wide_datalayout_vector_casts(n):
    # Every vector width query once hashed the whole layout string to key a
    # cache: O(layout length x queries).
    s = 'target datalayout = "' + "-".join(["e"] * n) + '"\n'
    s += "define void @f(<2 x i32> %v) {\n"
    s += "".join(f"  %a{k} = bitcast <2 x i32> %v to i64\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(4000)
def declarations(n):
    return "".join(f"declare void @f{k}()\n" for k in range(n))


@shape(4000)
def globals_(n):
    return "".join(f"@g{k} = global i32 {k}\n" for k in range(n))


@shape(4000)
def calls_to_distinct(n):
    s = "".join(f"declare void @f{k}()\n" for k in range(n))
    s += "define void @main() {\n"
    s += "".join(f"  call void @f{k}()\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(4000)
def blocks_chain(n):
    s = "define void @f() {\nentry:\n  br label %b0\n"
    for k in range(n):
        s += f"b{k}:\n  br label %b{k + 1}\n"
    return s + f"b{n}:\n  ret void\n}}\n"


@shape(4000)
def insts_chain(n):
    s = "define i32 @f(i32 %a) {\n  %v0 = add i32 %a, 1\n"
    for k in range(1, n):
        s += f"  %v{k} = add i32 %v{k - 1}, 1\n"
    return s + f"  ret i32 %v{n - 1}\n}}\n"


@shape(4000)
def insts_unnamed(n):
    s = "define i32 @f(i32 %a) {\n  %1 = add i32 %a, 1\n"
    for k in range(2, n + 1):
        s += f"  %{k} = add i32 %{k - 1}, 1\n"
    return s + f"  ret i32 %{n}\n}}\n"


@shape(2000)
def phi_wide(n):
    s = "define i32 @f(i32 %x) {\nentry:\n  switch i32 %x, label %join ["
    s += "".join(f" i32 {k}, label %p{k}" for k in range(n))
    s += " ]\n"
    for k in range(n):
        s += f"p{k}:\n  br label %join\n"
    s += "join:\n  %r = phi i32 [ -1, %entry ]"
    s += "".join(f", [ {k}, %p{k} ]" for k in range(n))
    return s + "\n  ret i32 %r\n}\n"


@shape(2000)
def phis_forward(n):
    s = "define void @f(i1 %c) {\nentry:\n  br label %loop\nloop:\n"
    for k in range(n):
        s += f"  %p{k} = phi i32 [ 0, %entry ], [ %v{k}, %loop ]\n"
    for k in range(n):
        s += f"  %v{k} = add i32 %p{k}, 1\n"
    return s + "  br i1 %c, label %loop, label %exit\nexit:\n  ret void\n}\n"


@shape(4000)
def switch_cases(n):
    s = "define void @f(i32 %x) {\nentry:\n  switch i32 %x, label %d ["
    s += "".join(f" i32 {k}, label %d" for k in range(n))
    return s + " ]\nd:\n  ret void\n}\n"


@shape(2000)
def dominance_far_uses(n):
    s = "define i32 @f(i32 %a) {\nentry:\n  %v0 = add i32 %a, 1\n  br label %b1\n"
    for k in range(1, n):
        s += f"b{k}:\n  %v{k} = add i32 %v{k - 1}, 1\n  br label %b{k + 1}\n"
    s += f"b{n}:\n"
    for k in range(n):
        s += f"  %u{k} = add i32 %v{k}, %v{k}\n"
    return s + f"  ret i32 %u{n - 1}\n}}\n"


@shape(4000)
def one_value_many_uses(n):
    s = "define i32 @f(i32 %a) {\n"
    s += "".join(f"  %u{k} = add i32 %a, {k}\n" for k in range(n))
    return s + "  ret i32 %a\n}\n"


@shape(2000)
def global_many_users(n):
    s = "@g = global i32 0\n"
    s += "".join(f"define i32 @f{k}() {{\n  %v = load i32, ptr @g\n  ret i32 %v\n}}\n" for k in range(n))
    return s


@shape(2000)
def struct_fields(n):
    return "%s = type { " + ", ".join(["i32"] * n) + " }\n@g = global %s zeroinitializer\n"


@shape(2000)
def struct_chain(n):
    s = "".join(f"%s{k} = type {{ %s{k + 1} }}\n" for k in range(n))
    return s + f"%s{n} = type {{ i8 }}\n@g = global %s0 zeroinitializer\n"


@shape(4000)
def named_types_wide(n):
    s = "".join(f"%t{k} = type {{ i32, i{k % 60 + 1} }}\n" for k in range(n))
    return s + "".join(f"@g{k} = global %t{k} zeroinitializer\n" for k in range(n))


@shape(4000)
def unused_opaque_types(n):
    return "".join(f"%t{k} = type opaque\n" for k in range(n))


@shape(2000)
def byval_named_types(n):
    s = "".join(f"%t{k} = type {{ i32 }}\n" for k in range(n))
    s += "".join(
        f"define void @f{k}(ptr byval(%t{k}) %p) {{\n  ret void\n}}\n"
        for k in range(n)
    )
    return s


@shape(2000)
def byval_struct_chain(n):
    # Every type is the element of the next one. The verifier measures each
    # `byval` type, which must not measure its elements again.
    s = "%t0 = type { i32 }\n"
    s += "".join(f"%t{k} = type {{ %t{k - 1}, i8 }}\n" for k in range(1, n))
    return s + "".join(f"declare void @f{k}(ptr byval(%t{k}))\n" for k in range(n))


@shape(2000)
def wide_attribute_list_shared(n):
    # A group of n attributes on n functions and n calls: the checks must
    # read it once.
    names = " ".join(f'"a{k}"="{k}"' for k in range(n))
    s = f'attributes #0 = {{ nounwind "frame-pointer"="all" allocsize(0) {names} }}\n'
    s += "".join(f"declare ptr @f{k}(i32) #0\n" for k in range(n))
    s += "define void @main() {\n"
    s += "".join(f"  %r{k} = call ptr @f{k}(i32 1) #0\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(2000)
def alloc_variant_shared(n):
    # Every function names the same variant, whose attributes are long.
    features = ",".join(f"+f{k}" for k in range(n))
    s = 'declare ptr @variant(i32) allockind("alloc,zeroed") '
    s += f'"target-features"="{features}"\n'
    return s + "".join(
        f'declare ptr @f{k}(i32) allockind("alloc") "alloc-variant-zeroed"="variant"\n'
        for k in range(n)
    )


@shape(2000)
def inalloca_gep_chain(n):
    # Every call passes the next element of one chain, whose alloca the
    # verifier looks for.
    s = "declare void @g(ptr inalloca(i8))\ndefine void @f() {\n  %p0 = alloca inalloca i8\n"
    for k in range(1, n + 1):
        s += f"  %p{k} = getelementptr inbounds i8, ptr %p{k - 1}, i64 0\n"
        s += f"  call void @g(ptr inalloca(i8) %p{k})\n"
    return s + "  ret void\n}\n"


@shape(2000)
def byval_inline_types(n):
    return "".join(
        f"define void @f{k}(ptr byval([{k + 1} x i8]) %p) {{\n  ret void\n}}\n"
        for k in range(n)
    )


@shape(2000)
def empty_struct_attr_refs(n):
    s = "".join(f"%t{k} = type {{}}\n" for k in range(n))
    attrs = " ".join(f'"k{k}"="%t{k}"' for k in range(n))
    return s + f"define void @f() {attrs} {{\n  ret void\n}}\n"


@shape(4000)
def array_types_distinct(n):
    return "".join(f"@g{k} = global [{k + 1} x i8] zeroinitializer\n" for k in range(n))


@shape(4000)
def array_constant(n):
    return f"@g = global [{n} x i32] [" + ", ".join(f"i32 {k}" for k in range(n)) + "]\n"


@shape(4000)
def struct_constant(n):
    return "@g = global { " + ", ".join(["i32"] * n) + " } { " + ", ".join(f"i32 {k}" for k in range(n)) + " }\n"


@shape(16000)
def string_constant(n):
    return f'@g = global [{n} x i8] c"' + "ab" * (n // 2) + '"\n'


@shape(4000)
def vector_constant(n):
    return f"@g = global <{n} x i32> <" + ", ".join(f"i32 {k}" for k in range(n)) + ">\n"


@shape(2000)
def constexpr_globals(n):
    s = "@base = global [16 x i8] zeroinitializer\n"
    return s + "".join(f"@p{k} = global ptr getelementptr (i8, ptr @base, i64 {k})\n" for k in range(n))


@shape(2000)
def constexpr_operands(n):
    s = "@base = global [16 x i8] zeroinitializer\n"
    return s + "@a = global [%d x ptr] [" % n + ", ".join(f"ptr getelementptr (i8, ptr @base, i64 {k})" for k in range(n)) + "]\n"


@shape(4000)
def aliases(n):
    return "@g = global i32 0\n" + "".join(f"@a{k} = alias i32, ptr @g\n" for k in range(n))


# C++ follows every alias to the end of its chain, in a recursion.
@shape(4000, rust_only=True)
def alias_chain(n):
    s = "define ptr @r() {\n  ret ptr null\n}\n@a0 = alias ptr (), ptr @r\n"
    s += "".join(f"@a{k} = alias ptr (), ptr @a{k - 1}\n" for k in range(1, n))
    s += "".join(f"@b{k} = alias ptr (), ptr @b{k + 1}\n" for k in range(n))
    s += f"@b{n} = alias ptr (), ptr @r\n"
    return s + "".join(f"@i{k} = ifunc void (), ptr @a{k}\n" for k in range(n))


# C++ visits the target of an alias again for each of its uses.
@shape(4000, rust_only=True)
def alias_offsets_chain(n):
    """Each alias is an offset from the one before it, in two operands."""
    s = "@a0 = global i8 0\n"
    for k in range(1, n):
        a = f"ptr @a{k - 1}"
        s += f"@a{k} = alias i8, getelementptr (i8, {a}, i64 ptrtoint ({a} to i64))\n"
    return s


@shape(4000, rust_only=True)
def alias_shared_constants(n):
    """N aliases of one constant of N steps; ifuncs with casts of their own."""
    s = "@g = global i8 0\ndefine ptr @r() {\n  ret ptr null\n}\n"
    s += "@b0 = alias i8, ptr @g\n"
    for k in range(1, n):
        s += f"@b{k} = alias i8, getelementptr (i8, ptr @b{k - 1}, i64 1)\n"
    for k in range(n):
        s += f"@c{k} = alias i8, getelementptr (i8, ptr @b{n - 1}, i64 {k})\n"
        s += f"@i{k} = ifunc void (), inttoptr (i64 ptrtoint (ptr @r to i64) to ptr)\n"
    return s


@rejected
@shape(4000, rust_only=True)
def alias_cycle(n):
    s = "".join(f"@a{k} = alias i32, ptr @a{k + 1}\n" for k in range(n))
    return s + f"@a{n} = alias i32, ptr @a0\n"


@shape(2000)
def comdats(n):
    return "".join(f"$c{k} = comdat any\n@g{k} = global i32 0, comdat($c{k})\n" for k in range(n))


@shape(2000)
def params(n):
    ps = ", ".join(f"i32 %a{k}" for k in range(n))
    s = f"define i32 @f({ps}) {{\n  ret i32 %a0\n}}\n"
    args = ", ".join(f"i32 {k}" for k in range(n))
    return s + f"define i32 @g() {{\n  %r = call i32 @f({args})\n  ret i32 %r\n}}\n"


@shape(2000)
def indirectbr_dests(n):
    s = "define void @f(ptr %p) {\nentry:\n  indirectbr ptr %p, ["
    s += ", ".join(f"label %b{k}" for k in range(n))
    s += "]\n"
    return s + "".join(f"b{k}:\n  ret void\n" for k in range(n)) + "}\n"


@shape(2000)
def blockaddresses(n):
    s = "@t = global [%d x ptr] [" % n + ", ".join(f"ptr blockaddress(@f, %b{k})" for k in range(n)) + "]\n"
    s += "define void @f(ptr %p) {\nentry:\n  indirectbr ptr %p, ["
    s += ", ".join(f"label %b{k}" for k in range(n))
    s += "]\n"
    return s + "".join(f"b{k}:\n  ret void\n" for k in range(n)) + "}\n"


@shape(2000)
def blockaddresses_elsewhere(n):
    """Blocks of functions above, below and of the function itself."""
    blocks = "".join(f"b{k}:\n  br label %b{k + 1}\n" for k in range(n)) + f"b{n}:\n  ret void\n}}\n"
    s = "define void @above() {\n  br label %b0\n" + blocks
    for k in range(n):
        s += f"define void @f{k}(ptr %p) {{\n  store ptr blockaddress(@above, %b{k}), ptr %p\n"
        s += f"  store ptr blockaddress(@below, %b{k}), ptr %p\n  br label %b\nb:\n"
        s += f"  store ptr blockaddress(@f{k}, %c), ptr %p\n  br label %c\nc:\n  ret void\n}}\n"
    return s + "define void @below() {\n  br label %b0\n" + blocks


@shape(2000)
def landingpad_clauses(n):
    s = "".join(f"@ti{k} = external global ptr\n" for k in range(n))
    s += "declare i32 @__gxx_personality_v0(...)\ndeclare void @g()\n"
    s += "define void @f() personality ptr @__gxx_personality_v0 {\nentry:\n  invoke void @g() to label %ok unwind label %lp\nok:\n  ret void\nlp:\n  %x = landingpad { ptr, i32 }"
    s += "".join(f" catch ptr @ti{k}" for k in range(n))
    return s + "\n  resume { ptr, i32 } %x\n}\n"


@shape(2000)
def attribute_groups(n):
    # N=2000 keeps the 8N module below the cache cliff, where memory
    # bandwidth would dominate the attribute-group scan.
    s = "".join(f"declare void @f{k}() #{k}\n" for k in range(n))
    return s + "".join(f'attributes #{k} = {{ nounwind "k{k}"="v" }}\n' for k in range(n))


@shape(2000)
def attributes_in_one_group(n):
    s = "declare void @f() #0\n"
    return s + "attributes #0 = { " + " ".join(f'"k{k}"="v{k}"' for k in range(n)) + " }\n"


@shape(2000)
def call_site_attributes(n):
    s = "declare void @g(i32)\ndefine void @f() {\n"
    s += "".join(f"  call void @g(i32 noundef {k}) #{k % 50}\n" for k in range(n))
    s += "  ret void\n}\n"
    return s + "".join(f'attributes #{k} = {{ "c{k}" }}\n' for k in range(50))


@shape(4000)
def metadata_tuple_wide(n):
    return "!n = !{!0}\n!0 = !{" + ", ".join(f"i32 {k}" for k in range(n)) + "}\n"


@shape(1000)
def metadata_nested_constant(n):
    # One metadata operand wraps a chain of single-field named structs. Keying
    # each aggregate by a deep copy of its children makes the cache quadratic
    # in the nesting depth.
    s = "%s0 = type { i32 }\n"
    for k in range(1, n + 1):
        s += f"%s{k} = type {{ %s{k - 1} }}\n"
    value = "%s0 { i32 1 }"
    for k in range(1, n + 1):
        value = f"%s{k} {{ {value} }}"
    return s + f"!root = !{{!0}}\n!0 = !{{{value}}}\n"


@shape(4000)
def metadata_nodes(n):
    s = "!n = !{" + ", ".join(f"!{k}" for k in range(n)) + "}\n"
    return s + "".join(f"!{k} = !{{i32 {k}}}\n" for k in range(n))


@shape(4000)
def metadata_on_one_line(n):
    # A reader that looks for the end of the line at each definition reads
    # all those after it.
    s = "!n = !{" + ", ".join(f"!{k}" for k in range(n)) + "} "
    return s + " ".join(f"!{k} = !{{i32 {k}}}" for k in range(n)) + "\n"


@shape(4000)
def metadata_lines_end_with_carriage_returns(n):
    # As above, when it takes only a line feed for the end of a line. Every
    # other definition is equal to the one before it.
    s = "!n = !{" + ", ".join(f"!{k}" for k in range(n)) + "}\r"
    return s + "".join(f"!{k} = !{{i32 {k // 2}}}\r" for k in range(n)) + "\n"


@shape(2000)
def self_referential_metadata(n):
    # Every node points at itself. The canonicalizer must not look for an
    # earlier twin of each node: no earlier node can project to a later one.
    s = "".join(f"!{k} = !{{!{k}}}\n" for k in range(n))
    return s + "!n = !{" + ", ".join(f"!{k}" for k in range(n)) + "}\n"


@shape(2000)
def self_referential_with_candidates(n):
    # n plain nodes defined before n self-referential nodes. Projecting every
    # earlier candidate for every self node is quadratic; candidates are
    # indexed by the child they name.
    s = "".join(f'!{k} = !{{!"s{k}"}}\n' for k in range(n))
    s += "".join(f"!{n + k} = !{{!{n + k}}}\n" for k in range(n))
    s += "!z = !{" + ", ".join(f"!{n + k}" for k in range(n)) + "}\n"
    return s


@shape(2000)
def self_referential_merge_pairs(n):
    # A candidate and a self-referential node with the same creation key in
    # each pair. Rescanning candidates, or rewriting every node representative,
    # once per merge is quadratic; both are indexed or deferred to `canonical`.
    s = ""
    for k in range(n):
        s += f"!{2 * k} = !{{!{2 * k + 1}}}\n!{2 * k + 1} = !{{!{2 * k + 1}}}\n"
    s += "!z = !{" + ", ".join(f"!{2 * k + 1}" for k in range(n)) + "}\n"
    return s


@shape(2000)
def forward_group_projection(n):
    # Many nodes share one creation key (a forward reference), then one
    # self-referential node projects each of them. Expanding the whole
    # historical group per projection is quadratic; a group projects to its
    # earliest member plus any member that redirects outside the group.
    s = "".join(f"!{k} = !{{!{n}}}\n" for k in range(n))
    s += f"!{n} = !{{i32 0}}\n"
    s += "".join(f"!{n + 1 + k} = !{{!{n + 1 + k}, !{k}}}\n" for k in range(n))
    s += "!z = !{" + ", ".join(f"!{n + 1 + k}" for k in range(n)) + "}\n"
    return s


@shape(4000)
def metadata_named_many(n):
    s = "".join(f"!n{k} = !{{!{k}}}\n" for k in range(n))
    return s + "".join(f"!{k} = !{{!\"s{k}\"}}\n" for k in range(n))


@shape(2000)
def alias_scope_domains(n):
    # Domains without the i1 disjoint flag, which the reader upgrades: half
    # self-named distinct nodes, half uniqued named nodes.
    s = "declare void @llvm.experimental.noalias.scope.decl(metadata)\n"
    s += "define void @f(ptr %p) {\n"
    for k in range(n):
        s += f"  call void @llvm.experimental.noalias.scope.decl(metadata !{3 * k})\n"
        s += f"  store i32 {k}, ptr %p, !alias.scope !{3 * k}, !noalias !{3 * k}\n"
    s += "  ret void\n}\n"
    for k in range(n):
        a, b, c = 3 * k, 3 * k + 1, 3 * k + 2
        s += f"!{a} = !{{!{b}}}\n!{b} = distinct !{{!{b}, !{c}, !\"s{k}\"}}\n"
        s += f"!{c} = distinct !{{!{c}, !\"d{k}\"}}\n" if k % 2 else f"!{c} = !{{!\"d{k}\"}}\n"
    return s


@shape(2000)
def alias_scope_list_shared(n):
    # One list of n scopes whose domain needs no upgrade, on n loads: the
    # reader's upgrade reads the list once, not once per load.
    s = "define void @f(ptr %p) {\n"
    s += "".join(f"  %v{k} = load i8, ptr %p, !alias.scope !0\n" for k in range(n))
    s += "  ret void\n}\n"
    s += "!0 = !{" + ", ".join(f"!{k + 2}" for k in range(n)) + "}\n"
    s += "!1 = distinct !{!1, i1 false, !\"domain\"}\n"
    return s + "".join(f"!{k + 2} = distinct !{{!{k + 2}, !1}}\n" for k in range(n))


@shape(8000, rust_only=True)
@rejected
def call_with_failing_arguments(n):
    # n arguments of one call each fail the same check. The call's text
    # follows its message, so printing it for every one made that n * n. C++
    # does print it for every one.
    s = "declare void @g(...)\ndefine void @f() {\n  call void (...) @g("
    return s + ", ".join("i32 align 8 1" for _ in range(n)) + ")\n  ret void\n}\n"


@shape(4000, rust_only=True)
@rejected
def alias_scope_wide_shared(n):
    # One invalid scope of n operands in n different noalias lists. The
    # verifier reports it for every list; reading the whole scope each time
    # made that n * n. C++ is quadratic here too: it prints the scope with
    # every error.
    s = "define void @f(ptr %p) {\n"
    s += "".join(f"  %v{k} = load i8, ptr %p, !noalias !{k + 2}\n" for k in range(n))
    s += "  ret void\n}\n"
    s += "!0 = !{!0, !1" + "".join(', !"x"' for _ in range(n)) + "}\n"
    s += "!1 = distinct !{!1, i1 false}\n"
    return s + "".join(f'!{k + 2} = !{{!0, !"l{k}"}}\n' for k in range(n))


@shape(2000)
def instruction_attachments(n):
    s = "define void @f(ptr %p) {\n"
    s += "".join(f"  store i32 {k}, ptr %p, !tag !{k}\n" for k in range(n))
    s += "  ret void\n}\n"
    return s + "".join(f"!{k} = !{{i32 {k}}}\n" for k in range(n))


DEBUG_HEAD = """!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2, !3}
!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, producer: "x", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 2, !"Debug Info Version", i32 3}
!3 = !{i32 7, !"Dwarf Version", i32 5}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, type: !5, unit: !0, spFlags: DISPFlagDefinition)
!5 = !DISubroutineType(types: !{})
!6 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
"""


@shape(2000, reader_only=True)
def debug_subprograms_with_many_flags(n):
    # Every DISubprogram asks for the debug-info version. A module with many
    # flags must answer that once, not scan all flags per subprogram.
    # Fixed-width names and ids keep the 8N source exactly 8x the N source.
    width = 5  # the shape base is 2000, so 8N is 16000
    flag, subprogram = 200_000, 400_000  # apart at 64N, too
    flags = ", ".join(f"!{flag + k}" for k in range(n))
    s = "!llvm.dbg.cu = !{!0}\n"
    s += f"!llvm.module.flags = !{{!2, !3, {flags}}}\n"
    s += '!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, producer: "x", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)\n'
    s += '!1 = !DIFile(filename: "a.c", directory: "/")\n'
    s += '!2 = !{i32 2, !"Debug Info Version", i32 3}\n'
    s += '!3 = !{i32 7, !"Dwarf Version", i32 5}\n'
    s += "!5 = !DISubroutineType(types: !{})\n"
    for k in range(n):
        name = f"{k:0{width}d}"
        s += f"define void @f{name}() !dbg !{subprogram + k} {{\n  ret void\n}}\n"
        s += (
            f'!{subprogram + k} = distinct !DISubprogram(name: "f{name}", scope: !1, '
            "file: !1, line: 1, type: !5, unit: !0, "
            "spFlags: DISPFlagDefinition)\n"
        )
    s += "".join(
        f'!{flag + k} = !{{i32 7, !"F{k:0{width}d}", i32 {k:<{width}d}}}\n'
        for k in range(n)
    )
    return s


@shape(2000)
def debug_locations(n):
    s = "define void @f(ptr %p) !dbg !4 {\n"
    s += "".join(f"  store i32 {k}, ptr %p, !dbg !{k + 10}\n" for k in range(n))
    s += "  ret void\n}\n" + DEBUG_HEAD
    return s + "".join(f"!{k + 10} = !DILocation(line: {k + 1}, column: 1, scope: !4)\n" for k in range(n))


@shape(2000, rust_only=True)
def callee_many_attachments_many_calls(n):
    # A defined callee with n non-debug attachments, called n times. Looking
    # for its debug subprogram on every call is n * n; cache it per callee.
    s = "define void @callee() "
    s += " ".join(f"!k{k} !7" for k in range(n))
    s += " {\n  ret void\n}\n"
    s += "define void @f() !dbg !4 {\n"
    s += "".join("  call void @callee()\n" for _ in range(n))
    s += "  ret void\n}\n" + DEBUG_HEAD + "!7 = !{}\n"
    return s


@shape(2000)
def debug_inlined_chain(n):
    # One deep inlinedAt chain, shared by n instructions. Walking the chain
    # once per instruction is quadratic; caching per function is linear.
    base = 10
    s = "define void @f(ptr %p) !dbg !4 {\n"
    s += "".join(f"  store i32 {k}, ptr %p, !dbg !{base + n - 1}\n" for k in range(n))
    s += "  ret void\n}\n" + DEBUG_HEAD
    s += f"!{base} = !DILocation(line: 1, scope: !4)\n"
    s += f"!7 = distinct !DISubprogram(name: \"g\", scope: !1, file: !1, line: 1, type: !5, unit: !0, spFlags: DISPFlagDefinition)\n"
    for k in range(1, n):
        s += f"!{base + k} = !DILocation(line: {k + 1}, scope: !7, inlinedAt: !{base + k - 1})\n"
    return s


@shape(2000, rust_only=True)
def debug_inlined_chain_each(n):
    # A chain of n inlinedAt locations, each the location of one store. The
    # verifier wants the outermost scope of every location: following the
    # chain from each one is n * n, remembering where it ends is linear.
    # C++ follows the chain each time.
    base = 10
    s = "define void @f(ptr %p) !dbg !4 {\n"
    s += "".join(f"  store i32 {k}, ptr %p, !dbg !{base + k}\n" for k in range(n))
    s += "  ret void\n}\n" + DEBUG_HEAD
    s += f"!{base} = !DILocation(line: 1, scope: !4)\n"
    s += '!7 = distinct !DISubprogram(name: "g", scope: !1, file: !1, line: 1, type: !5, unit: !0, spFlags: DISPFlagDefinition)\n'
    for k in range(1, n):
        s += f"!{base + k} = !DILocation(line: {k + 1}, scope: !7, inlinedAt: !{base + k - 1})\n"
    return s


@shape(2000, rust_only=True)
def debug_nested_blocks_with_records(n):
    # n nested lexical blocks, each with a variable and a record. Every
    # record asks for the subprogram of its variable and of its location:
    # walking up the blocks each time is n * n, remembering the answer per
    # block is linear. C++ walks up each time.
    s = "define void @f(i32 %a) !dbg !4 {\n"
    for k in range(n):
        node = 10 + 3 * k
        s += f"    #dbg_value(i32 %a, !{node + 1}, !DIExpression(), !{node + 2})\n"
        s += f"  %x{k} = add i32 %a, {k}, !dbg !{node + 2}\n"
    s += "  ret void\n}\n" + DEBUG_HEAD
    for k in range(n):
        node = 10 + 3 * k
        parent = "!4" if k == 0 else f"!{node - 3}"
        s += f"!{node} = distinct !DILexicalBlock(scope: {parent}, file: !1, line: {k + 1})\n"
        s += f'!{node + 1} = !DILocalVariable(name: "v{k}", scope: !{node}, file: !1, line: 1, type: !6)\n'
        s += f"!{node + 2} = !DILocation(line: {k + 1}, scope: !{node})\n"
    return s


@shape(2000)
def debug_invalid_record_per_block(n):
    # One invalid record in each of n blocks: every message prints its
    # block, `label %bK`. Numbering the blocks again for each is n * n.
    s = "define void @f(i32 %a) !dbg !4 {\nentry:\n  br label %b0\n"
    for k in range(n):
        s += f"b{k}:\n    #dbg_value(i32 %a, !{{}}, !DIExpression(), !7)\n  br label %b{k + 1}\n"
    s += f"b{n}:\n  ret void, !dbg !7\n}}\n" + DEBUG_HEAD
    return s + "!7 = !DILocation(line: 1, scope: !4)\n"


@shape(2000)
def debug_merge_chain(n):
    # Two identical inlinedAt chains: the shared tail merges first, then one
    # parent per pass becomes equal. Re-scanning every node per pass is
    # quadratic; following only the merged node's parents is linear.
    a = 10
    b = 500_000  # above the other chain at 64N, too
    s = f"define void @f() !dbg !4 {{\n  ret void, !dbg !{a}\n}}\n" + DEBUG_HEAD
    for base in (a, b):
        for k in range(n):
            tail = f", inlinedAt: !{base + k + 1}" if k + 1 < n else ""
            s += f"!{base + k} = !DILocation(line: 1, scope: !4{tail})\n"
    return s


@shape(2000)
def generic_debug_merge_chain(n):
    # Two identical GenericDINode operand chains merge one level per pass.
    # Re-scanning every node per pass is quadratic; only the merged node's
    # parents can become equal, so the work is linear.
    a = 10
    b = 500_000  # above the other chain at 64N, too
    s = ""
    for base in (a, b):
        for k in range(n):
            tail = f", operands: {{!{base + k + 1}}}" if k + 1 < n else ""
            s += f"!{base + k} = !GenericDINode(tag: DW_TAG_entry_point{tail})\n"
    return s


@shape(2000)
def byval_distinct_types(n):
    # Every function has a distinct structural type in a byval attribute.
    # Resolving each text by scanning the type table is quadratic; indexing
    # the table once keeps the writer linear.
    return "".join(
        f"define void @f{k}(ptr byval([{k + 1} x i8]) %p) {{\n  ret void\n}}\n"
        for k in range(n)
    )


@shape(10000)
def loop_metadata_chain(n):
    # A deep llvm.loop metadata chain, stripped after invalid debug info.
    # Recursing once per link overflows the stack; an explicit stack is linear.
    s = '!llvm.module.flags = !{!0}\n!0 = !{i32 2, !"Debug Info Version", i32 3}\n'
    s += '!llvm.dbg.foo = !{!1}\n!1 = !{!"x"}\n!10 = !{!11}\n'
    for k in range(11, 10 + n):
        s += f"!{k} = !{{!{k + 1}}}\n"
    s += f'!{10 + n} = !{{!"llvm.loop.unroll.disable"}}\n'
    s += "define void @f(i1 %c) {\nentry:\n"
    s += "  br i1 %c, label %a, label %b, !llvm.loop !10\na:\n  ret void\nb:\n  ret void\n}\n"
    return s


@shape(1000)
def loop_metadata_cyclic_diamond(n):
    # Cyclic loop metadata with a diamond at every level. Re-walking a
    # context-dependent false answer doubles the work per level; one visited
    # set per loop ID keeps it linear.
    s = '!llvm.dbg.cu = !{}\n!0 = distinct !{!0, !1}\n'
    next_id = 1
    for _ in range(n):
        a, b, c, nxt = next_id, next_id + 1, next_id + 2, next_id + 3
        s += f"!{a} = distinct !{{!{b}, !{c}}}\n"
        s += f"!{b} = distinct !{{!{nxt}, !0}}\n"
        s += f"!{c} = distinct !{{!{nxt}, !0}}\n"
        next_id = nxt
    s += f'!{next_id} = distinct !{{!0, !"llvm.loop.mustprogress"}}\n'
    s += "define void @f() {\nentry:\n  br label %loop\nloop:\n"
    s += "  br label %loop, !llvm.loop !0\n}\n"
    return s


@shape(2000)
def old_loop_metadata_shared_wide_node(n):
    # n loops share one wide pre-LLVM-7 loop node. Mapping its vectorizer
    # properties must happen once per node, not once per attachment.
    s = ""
    for k in range(n):
        s += (
            f"define void @f{k}() {{\nentry:\n  br label %loop\nloop:\n"
            "  br label %loop, !llvm.loop !0\n}\n"
        )
    s += "!0 = distinct !{" + ", ".join(["!0"] + [f"!{k + 1}" for k in range(n)]) + "}\n"
    return s + "".join(
        f'!{k + 1} = !{{!"llvm.vectorizer.unroll", i32 {k}}}\n' for k in range(n)
    )


@shape(1000)
def loop_metadata_shared_chain(n):
    # n distinct loop IDs share one location-free chain of n tuples. A walk
    # per loop ID that keeps no answer across loop IDs costs n * n.
    s = "!llvm.dbg.cu = !{}\n"
    for k in range(n):
        s += f"define void @f{k}() {{\nentry:\n  br label %loop\nloop:\n"
        s += f"  br label %loop, !llvm.loop !{k}\n}}\n"
    s += "".join(f"!{k} = distinct !{{!{k}, !{n}}}\n" for k in range(n))
    s += "".join(f'!{n + i} = !{{!"llvm.loop.x{i}", !{n + i + 1}}}\n' for i in range(n - 1))
    return s + f'!{2 * n - 1} = !{{!"llvm.loop.mustprogress"}}\n'


@shape(2000)
def debug_records(n):
    s = "define void @f(i32 %a) !dbg !4 {\n"
    s += "".join(f"    #dbg_value(i32 {k}, !{k + 10}, !DIExpression(), !{n + k + 10})\n  store volatile i32 %a, ptr null\n" for k in range(n))
    s += "  ret void\n}\n" + DEBUG_HEAD
    s += "".join(f"!{k + 10} = !DILocalVariable(name: \"v{k}\", scope: !4, file: !1, line: {k + 1}, type: !6)\n" for k in range(n))
    return s + "".join(f"!{n + k + 10} = !DILocation(line: {k + 1}, scope: !4)\n" for k in range(n))


@shape(2000)
def records_on_one_instruction(n):
    s = "define void @f(i32 %a) !dbg !4 {\n"
    s += "".join(f"    #dbg_value(i32 {k}, !{k + 10}, !DIExpression(), !{n + 10})\n" for k in range(n))
    s += f"  ret void, !dbg !{n + 10}\n}}\n" + DEBUG_HEAD
    s += "".join(f"!{k + 10} = !DILocalVariable(name: \"v{k}\", scope: !4, file: !1, line: {k + 1}, type: !6)\n" for k in range(n))
    return s + f"!{n + 10} = !DILocation(line: 1, scope: !4)\n"


@shape(4000)
def tbaa_shared_wide_node(n):
    # n instructions share one wide `!tbaa.struct` node (n/3 field triples; a
    # `!tbaa` tag itself takes at most five operands). The tag is looked up in
    # the node cache before its fields are read, so sharing it must not clone
    # it once per instruction.
    triples = ", ".join("i64 0, i64 8, null" for _ in range(max(n // 3, 1)))
    s = "define void @f() {\n"
    s += "".join("  store i32 0, ptr null, !tbaa.struct !0\n" for _ in range(n))
    s += "  ret void\n}\n"
    return s + f"!0 = !{{{triples}}}\n"


@shape(4000, rust_only=True)
def tbaa_scalar_type_chain(n):
    # Each type is the parent of the next one, and each load accesses another
    # type. Its tag has to reach the root, and the access type from the base
    # type: walking there for every tag made that n * n, as it is in C++.
    s = "define void @f(ptr %p) {\n"
    s += "".join(f"  %v{k} = load i8, ptr %p, !tbaa !{n + k + 2}\n" for k in range(n))
    s += '  ret void\n}\n!0 = !{!"root"}\n!1 = !{!"t", !0, i64 0}\n'
    s += "".join(f'!{k + 2} = !{{!"t{k}", !{k + 1}, i64 0}}\n' for k in range(n))
    access = [1 if k % 2 else k + 2 for k in range(n)]
    return s + "".join(f"!{n + k + 2} = !{{!{k + 2}, !{access[k]}, i64 0}}\n" for k in range(n))


@shape(4000, rust_only=True)
def tbaa_scalar_type_chain_new_format(n):
    # The same with the types in the new format: (parent, size, name).
    s = "define void @f(ptr %p) {\n"
    s += "".join(f"  %v{k} = load i8, ptr %p, !tbaa !{n + k + 2}\n" for k in range(n))
    s += '  ret void\n}\n!0 = !{!"root"}\n!1 = !{!0, i64 1, !"t"}\n'
    s += "".join(f'!{k + 2} = !{{!{k + 1}, i64 1, !"t{k}"}}\n' for k in range(n))
    return s + "".join(f"!{n + k + 2} = !{{!{k + 2}, !{k + 2}, i64 0, i64 1}}\n" for k in range(n))


@shape(2000)
def tbaa_nested_structs(n):
    # Each struct is the first field of the next one, and each load is through
    # another struct. Their paths have the same end. C++ is quadratic here.
    s = "define void @f(ptr %p) {\n"
    s += "".join(f"  %v{k} = load i8, ptr %p, !tbaa !{n + k + 2}\n" for k in range(n))
    s += '  ret void\n}\n!0 = !{!"root"}\n!1 = !{!"t", !0, i64 0}\n'
    s += "".join(f'!{k + 2} = !{{!"s{k}", !{k + 1}, i64 0, !1, i64 {k + 1}}}\n' for k in range(n))
    return s + "".join(f"!{n + k + 2} = !{{!{k + 2}, !1, i64 0}}\n" for k in range(n))


@shape(4000)
def tbaa_fields_of_one_struct(n):
    # A tag for each field of one struct with n fields, which is found by a
    # search. C++ looks at the fields one after another.
    s = "define void @f(ptr %p) {\n"
    s += "".join(f"  %v{k} = load i8, ptr %p, !tbaa !{k + 3}\n" for k in range(n))
    s += '  ret void\n}\n!0 = !{!"root"}\n!1 = !{!"t", !0, i64 0}\n'
    s += '!2 = !{!"s"' + "".join(f", !1, i64 {k}" for k in range(n)) + "}\n"
    return s + "".join(f"!{k + 3} = !{{!2, !1, i64 {k}}}\n" for k in range(n))


@shape(2000)
def tbaa_wide_node_of_many_functions(n):
    # As tbaa_shared_wide_node, but with each use in another function: what is
    # known about a node belongs to the module.
    triples = ", ".join("i64 0, i64 8, null" for _ in range(max(n // 3, 1)))
    store = "store i32 0, ptr null, !tbaa.struct !0"
    s = "".join(f"define void @f{k}() {{\n  {store}\n  ret void\n}}\n" for k in range(n))
    return s + f"!0 = !{{{triples}}}\n"


@shape(4000, rust_only=True)
def range_shared_wide_node(n):
    # n loads have one `!range` of n ranges. C++ is quadratic here.
    s = "define void @f(ptr %p) {\n"
    s += "".join(f"  %v{k} = load i64, ptr %p, !range !0\n" for k in range(n))
    pairs = ", ".join(f"i64 {4 * k}, i64 {4 * k + 2}" for k in range(n))
    return s + f"  ret void\n}}\n!0 = !{{{pairs}}}\n"


@shape(4000, rust_only=True)
def memprof_shared_wide_nodes(n):
    # n calls share one call stack of n frames and one list of n allocation
    # contexts, which share the call stack. C++ checks all of it for each call.
    s = "declare ptr @malloc(i64)\ndefine void @f() {\n"
    call = "call ptr @malloc(i64 1), !memprof !0, !callsite !1"
    s += "".join(f"  %v{k} = {call}\n" for k in range(n)) + "  ret void\n}\n"
    s += "!0 = !{" + ", ".join("!2" for _ in range(n)) + "}\n"
    s += "!1 = !{" + ", ".join(f"i64 {k}" for k in range(n)) + "}\n"
    return s + '!2 = !{!1, !"cold"}\n'


@shape(4000)
def annotation_shared_wide_node(n):
    # n instructions share one `!annotation` of n strings. C++ is quadratic
    # here.
    s = "define void @f(ptr %p) {\n"
    s += "".join(f"  store i32 {k}, ptr %p, !annotation !0\n" for k in range(n))
    strings = ", ".join(f'!"a{k}"' for k in range(n))
    return s + f"  ret void\n}}\n!0 = !{{{strings}}}\n"


@shape(4000, rust_only=True)
def associated_with_an_alias_chain(n):
    # Each variable is associated with another alias of one chain, and the
    # object of the last one is behind all of them.
    s = "@a0 = alias i8, ptr @g\n@g = global i8 0\n"
    s += "".join(f"@a{k + 1} = alias i8, ptr @a{k}\n" for k in range(n))
    s += "".join(f"@v{k} = global i8 0, !associated !{k}\n" for k in range(n))
    return s + "".join(f"!{k} = !{{ptr @a{k}}}\n" for k in range(n))


@shape(4000)
def structured_gep_distinct_types(n):
    # Each call names another type in `elementtype`, half of them written out.
    types = [f"%t{k}" if k % 2 else f"{{ i32, [{k + 1} x i8] }}" for k in range(n)]
    s = "".join(f"%t{k} = type {{ i32, [{k + 1} x i8] }}\n" for k in range(1, n, 2))
    s += "declare ptr @llvm.structured.gep.p0(ptr, ...)\ndefine void @f(ptr %p) {\n"
    call = "call ptr (ptr, ...) @llvm.structured.gep.p0"
    s += "".join(f"  %v{k} = {call}(ptr elementtype({types[k]}) %p, i32 1, i32 0)\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(4000, rust_only=True)
@rejected
def musttail_calls_in_one_block(n):
    # Only the last one comes before the `ret`. What follows a call must not
    # be searched for.
    call = "  musttail call void @g()\n"
    return "declare void @g()\ndefine void @f() {\n" + call * n + "  ret void\n}\n"


@shape(2000)
def musttail_calls_of_one_wide_caller(n):
    # n `tailcc` calls in a function with n parameters. The attributes of the
    # parameters are looked at once. C++ is quadratic here.
    params = ", ".join(f"ptr nonnull %a{k}" for k in range(n))
    s = f"declare tailcc void @g()\ndefine tailcc void @f(i32 %c, {params}) {{\n"
    s += "  switch i32 %c, label %b0 ["
    s += " ".join(f"i32 {k}, label %b{k}" for k in range(1, n)) + "]\n"
    block = "  musttail call tailcc void @g()\n  ret void\n"
    return s + "".join(f"b{k}:\n{block}" for k in range(n)) + "}\n"


@shape(2000)
def gcroots_behind_one_chain(n):
    # Each root is another link of one chain of geps with no offset.
    s = 'declare void @llvm.gcroot(ptr, ptr)\ndefine void @f() gc "shadow-stack" {\n'
    s += "  %g0 = alloca ptr\n"
    s += "".join(f"  %g{k + 1} = getelementptr i8, ptr %g{k}, i32 0\n" for k in range(n))
    s += "".join(f"  call void @llvm.gcroot(ptr %g{k}, ptr null)\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(1000)
def gc_relocates_of_one_statepoint(n):
    # n live pointers of one statepoint, each with its relocation.
    statepoint = "@llvm.experimental.gc.statepoint.p0"
    kind = "token (i64, i32, ptr, i32, i32, ...)"
    s = f"declare void @g()\ndeclare token {statepoint}(i64, i32, ptr, i32, i32, ...)\n"
    s += "declare ptr addrspace(1) @llvm.experimental.gc.relocate.p1(token, i32, i32)\n"
    s += "define void @f(" + ", ".join(f"ptr addrspace(1) %a{k}" for k in range(n))
    s += f') gc "statepoint-example" {{\n  %t = call {kind} {statepoint}(i64 0, i32 0, '
    s += "ptr elementtype(void ()) @g, i32 0, i32 0, i32 0, i32 0) "
    s += '[ "gc-live"(' + ", ".join(f"ptr addrspace(1) %a{k}" for k in range(n)) + ") ]\n"
    relocate = "call ptr addrspace(1) @llvm.experimental.gc.relocate.p1(token %t"
    s += "".join(f"  %r{k} = {relocate}, i32 {k}, i32 {k})\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(4000)
def musttail_calls_with_a_long_string_attribute(n):
    # The value of a string attribute of the one parameter looks like n
    # attributes of the ABI, which every `musttail` call compares.
    value = '"k"="' + "align " * n + '"'
    s = f"define void @f(ptr {value} %p, i32 %c) {{\n"
    s += "  switch i32 %c, label %b0 ["
    s += " ".join(f"i32 {k}, label %b{k}" for k in range(1, n)) + "]\n"
    block = "  musttail call void @f(ptr %p, i32 %c)\n  ret void\n"
    return s + "".join(f"b{k}:\n{block}" for k in range(n)) + "}\n"


@shape(4000)
def debug_shared_wide_attachment(n):
    # n instructions share one wide non-debug attachment while the module has
    # valid debug info. Checking that attachment's graph for locations must
    # not walk the wide tuple once per instruction: only `!dbg` locations can
    # fail that check.
    triples = ", ".join("i64 0, i64 8, null" for _ in range(max(n // 3, 1)))
    s = "define void @f() !dbg !4 {\n"
    s += "".join("  store i32 0, ptr null, !tbaa.struct !10\n" for _ in range(n))
    s += "  ret void\n}\n" + DEBUG_HEAD
    s += f"!10 = !{{{triples}}}\n"
    return s


@shape(4000, reader_only=True)
def dbg_addr_wide_expression(n):
    # n `llvm.dbg.addr` calls share one wide DIExpression. Appending DW_OP_deref
    # must be done once per expression, not once per call. Printing is excluded:
    # every record's text repeats the whole expression, so the output is
    # quadratic even when the work is not.
    expr = ", ".join("DW_OP_plus_uconst, 1" for _ in range(n))
    s = "declare void @llvm.dbg.addr(metadata, metadata, metadata)\n"
    s += "define void @f(ptr %p) !dbg !4 {\n"
    s += "".join(
        "  call void @llvm.dbg.addr(metadata ptr %p, metadata !7, metadata !8), "
        "!dbg !9\n"
        for _ in range(n)
    )
    s += "  ret void\n}\n" + DEBUG_HEAD
    s += '!7 = !DILocalVariable(name: "p", arg: 1, scope: !4, file: !1, line: 1, type: !6)\n'
    s += f"!8 = !DIExpression({expr})\n"
    return s + "!9 = !DILocation(line: 1, column: 1, scope: !4)\n"


SUMMARY_FLAGS = (
    "flags: (linkage: external, visibility: default, notEligibleToImport: 0, "
    "live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, "
    "noRenameOnPromotion: 0)"
)


def summary_variable(number, name):
    return (
        f'^{number} = gv: (name: "{name}", summaries: (variable: (module: ^0, '
        f"{SUMMARY_FLAGS}, varFlags: (readonly: 0, writeonly: 0, constant: 0))))\n"
    )


SUMMARY_MODULE = '^0 = module: (path: "m.o", hash: (0, 0, 0, 0, 0))\n'


@shape(4000)
def summary_types(n):
    # A summary with n types of each kind, all of which one function names.
    tests = ", ".join(f"^{k + 3}" for k in range(2 * n))
    s = "@v = global i32 0\ndefine void @f() {\n  ret void\n}\n" + SUMMARY_MODULE
    s += summary_variable(1, "v")
    s += f'^2 = gv: (name: "f", summaries: (function: (module: ^0, {SUMMARY_FLAGS}, '
    s += f"insts: 1, typeIdInfo: (typeTests: ({tests})))))\n"
    s += "".join(
        f'^{k + 3} = typeid: (name: "t{k}", summary: (typeTestRes: '
        "(kind: allOnes, sizeM1BitWidth: 7)))\n"
        for k in range(n)
    )
    return s + "".join(
        f'^{k + n + 3} = typeidCompatibleVTable: (name: "v{k}", '
        "summary: ((offset: 16, ^1)))\n"
        for k in range(n)
    )


@shape(4000)
def summary_numbers_given_again(n):
    # One number for n variables and one for n types; each entry of a function
    # refers to both, so finding what it means must not search the others.
    s = "".join(f"@v{k} = global i32 0\n" for k in range(n))
    s += "".join(f"define void @f{k}() {{\n  ret void\n}}\n" for k in range(n))
    s += SUMMARY_MODULE
    for k in range(n):
        s += summary_variable(1, f"v{k}")
        s += f'^{k + 3} = gv: (name: "f{k}", summaries: (function: (module: ^0, '
        s += f"{SUMMARY_FLAGS}, insts: 1, refs: (^1), "
        s += "typeIdInfo: (typeTests: (^2)))))\n"
        s += f'^2 = typeidCompatibleVTable: (name: "t{k}", summary: ((offset: 16, ^1)))\n'
    return s


@shape(4000)
def summary_entries_by_guid(n):
    # One function calls n functions that the module does not have, and refers
    # to n more: each is an entry with only a GUID, with a number of its own.
    s = "define void @f() {\n  ret void\n}\n" + SUMMARY_MODULE
    s += "".join(f"^{k + 1} = gv: (guid: {k + 5})\n" for k in range(2 * n))
    calls = ", ".join(f"(callee: ^{k + 1})" for k in range(n))
    refs = ", ".join(f"^{k + n + 1}" for k in range(n))
    s += f'^{2 * n + 1} = gv: (name: "f", summaries: (function: (module: ^0, '
    return s + f"{SUMMARY_FLAGS}, insts: 1, calls: ({calls}), refs: ({refs}))))\n"


@shape(4000)
def debug_fragments_behind_typedefs(n):
    # Records with a fragment of one variable, whose type is n typedefs away
    # from the one with a size: the chain is walked once, not per record.
    s = "define void @f(ptr %p) !dbg !4 {\n"
    s += "  #dbg_value(ptr %p, !8, !DIExpression(DW_OP_LLVM_fragment, 0, 8), !9)\n" * n
    s += "  ret void\n}\n" + DEBUG_HEAD
    s += '!8 = !DILocalVariable(name: "a", arg: 1, scope: !4, file: !1, line: 1, type: !10)\n'
    s += "!9 = !DILocation(line: 1, column: 1, scope: !4)\n"
    s += "".join(
        f'!{k + 10} = !DIDerivedType(tag: DW_TAG_typedef, name: "t{k}", baseType: !{k + 11})\n'
        for k in range(n)
    )
    return s + f'!{n + 10} = !DIBasicType(name: "x", size: 64)\n'


@shape(4000)
def swiftasync_entry_value_records(n):
    # A wide parameter attribute list and one entry-value debug record per
    # attribute: deciding whether the record may target the parameter must not
    # rescan the whole list for every record.
    attrs = " ".join(f'"a{k}"' for k in range(n))
    s = f"define void @f(ptr {attrs} swiftasync %a) !dbg !4 {{\n"
    s += "".join(
        "  #dbg_value(ptr %a, !8, !DIExpression(DW_OP_LLVM_entry_value, 1), !9)\n"
        for _ in range(n)
    )
    s += "  ret void\n}\n"
    s += "!llvm.dbg.cu = !{!0}\n!llvm.module.flags = !{!2, !3}\n"
    s += (
        '!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, '
        'producer: "x", isOptimized: false, runtimeVersion: 0, '
        "emissionKind: FullDebug)\n"
    )
    s += '!1 = !DIFile(filename: "a.c", directory: "/")\n'
    s += '!2 = !{i32 7, !"Dwarf Version", i32 5}\n'
    s += '!3 = !{i32 2, !"Debug Info Version", i32 3}\n'
    s += (
        '!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, '
        "type: !5, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !0)\n"
    )
    s += "!5 = !DISubroutineType(types: !6)\n!6 = !{null, !7}\n"
    s += '!7 = !DIBasicType(name: "ptr", size: 64, encoding: DW_ATE_unsigned)\n'
    s += '!8 = !DILocalVariable(name: "a", arg: 1, scope: !4, file: !1, line: 1, type: !7)\n'
    s += "!9 = !DILocation(line: 1, column: 1, scope: !4)\n"
    return s


@shape(2000)
def module_flags(n):
    s = "!llvm.module.flags = !{" + ", ".join(f"!{k}" for k in range(n)) + "}\n"
    return s + "".join(f"!{k} = !{{i32 1, !\"f{k}\", i32 {k}}}\n" for k in range(n))


@shape(4000)
def module_flags_shared_wide_node(n):
    # n module flags share one wide value node. Looking at a flag's shape must
    # not clone the node's operands.
    operands = ", ".join("i32 0" for _ in range(n))
    s = "!llvm.module.flags = !{" + ", ".join(f"!{k + 1}" for k in range(n)) + "}\n"
    s += f"!0 = !{{{operands}}}\n"
    return s + "".join(f'!{k + 1} = !{{i32 5, !"f{k}", !0}}\n' for k in range(n))


@shape(4000, rust_only=True)
def module_flags_require_one_long_name(n):
    # n requirements of one flag whose name is long. Finding the flag must not
    # copy or compare the name each time. C++ hashes it each time.
    name = "b" * n
    s = "!llvm.module.flags = !{!1" + ", !0" * n + "}\n"
    s += f'!0 = !{{i32 3, !"r", !{{!"{name}", i32 1}}}}\n'
    return s + f'!1 = !{{i32 1, !"{name}", i32 1}}\n'


@shape(4000, rust_only=True)
def linker_options_among_named_metadata(n):
    # n "Linker Options" flags, each of which asks whether the module has the
    # named metadata for them, in a module with n other names.
    s = "!llvm.module.flags = !{!1" + ", !0" * n + "}\n"
    s += "".join(f"!n{k} = !{{}}\n" for k in range(n))
    s += '!llvm.linker.options = !{}\n!0 = !{i32 3, !"Linker Options", !{!"b", i32 1}}\n'
    return s + '!1 = !{i32 1, !"b", i32 1}\n'


@shape(2000)
def global_attachments_with_module_flags(n):
    # One global attachment per flag: each attachment asks whether the module
    # has a debug compile unit or a debug-info version. Rescanning named
    # metadata per attachment made writing quadratic.
    s = "".join(f"@g{k} = global i32 0, !dbg !0\n" for k in range(n))
    s += "!0 = !{}\n"
    s += "".join(f"!{k + 1} = !{{i32 2, !\"flag{k}\", i32 0}}\n" for k in range(n))
    s += "!llvm.module.flags = !{" + ", ".join(f"!{k + 1}" for k in range(n)) + "}\n"
    return s


@shape(2000)
def inline_asm_calls(n):
    s = "define void @f() {\n"
    s += "".join(f"  call void asm sideeffect \"nop # {k}\", \"\"()\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(4000)
def allocas(n):
    s = "define void @f() {\n"
    s += "".join(f"  %a{k} = alloca i32\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(2000)
def gep_fields(n):
    s = "%s = type { " + ", ".join(["i32"] * n) + " }\ndefine void @f(ptr %p) {\n"
    s += "".join(f"  %q{k} = getelementptr %s, ptr %p, i32 0, i32 {k}\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(16000)
def long_name(n):
    name = "x" * n
    return f"@{name} = global i32 0\ndefine ptr @f() {{\n  ret ptr @{name}\n}}\n"


@shape(2000)
def similar_names(n):
    s = "define void @f() {\n"
    s += "".join(f"  %x{k} = alloca i32\n  %x.{k} = alloca i32\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(1000)
def calls_with_bundles(n):
    s = "declare void @g()\ndefine void @f(i32 %a) {\n"
    s += "".join(f"  call void @g() [ \"b{k}\"(i32 %a) ]\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(2000)
def type_uses_many_functions(n):
    s = "%t = type { i32, ptr }\n"
    return s + "".join(f"define %t @f{k}(%t %x) {{\n  ret %t %x\n}}\n" for k in range(n))


@shape(2000)
def sections(n):
    return "".join(f'@g{k} = global i32 0, section "s{k}"\n' for k in range(n))


@shape(2000)
def partitions(n):
    return "".join(f'@g{k} = global i32 0, partition "p{k}"\n' for k in range(n))


@shape(4000)
def module_asm_lines(n):
    return "".join(f'module asm ".globl sym{k}"\n' for k in range(n))


@shape(2000)
def switch_same_target_phi(n):
    # One edge per case into %c: the phi has an entry per edge, all from
    # %entry and with the same value, which the verifier must accept.
    s = "define i32 @f(i32 %x) {\nentry:\n  switch i32 %x, label %c ["
    s += "".join(f" i32 {k}, label %c" for k in range(n))
    s += " ]\nc:\n  %r = phi i32 " + ", ".join("[ 7, %entry ]" for _ in range(n + 1))
    return s + "\n  ret i32 %r\n}\n"


@shape(2000)
def local_metadata_args(n):
    s = "declare void @llvm.foo(metadata)\ndefine void @f(i32 %a) {\n"
    for k in range(n):
        s += f"  %v{k} = add i32 %a, {k}\n  call void @llvm.foo(metadata i32 %v{k})\n"
    return s + "  ret void\n}\n"


@shape(2000)
def uselistorder_wide(n):
    # %a has n uses; the directive gives them in reverse order.
    s = "define i32 @f(i32 %a) {\nentry:\n"
    for k in range(n):
        s += f"  %v{k} = add i32 %a, {k}\n"
    s += f"  ret i32 %v{n - 1}\n"
    s += "  uselistorder i32 %a, { " + ", ".join(str(n - 1 - k) for k in range(n)) + " }\n}\n"
    return s


@shape(1000)
def uselistorder_per_function(n):
    # Each function has its own order. Printing must group orders by function;
    # scanning the module's orders for every function costs n^2. N=1000
    # keeps the 8N module below the cache cliff.
    s = ""
    for k in range(n):
        s += f"define i32 @f{k}(i32 %a) {{\nentry:\n"
        s += f"  %x{k} = add i32 %a, 0\n"
        s += f"  %y{k} = add i32 %a, 1\n"
        s += f"  ret i32 %x{k}\n"
        s += "  uselistorder i32 %a, { 1, 0 }\n}\n"
    return s


@shape(2000)
def uselistorder_labels(n):
    # One function, one directive per block. Checking a directive needs the
    # number of uses of its block; walking the function's terminators for each
    # one costs n^2.
    s = "define void @f(i1 %c) {\nentry:\n  br i1 %c, label %b0, label %b0\n"
    for k in range(n):
        s += f"b{k}:\n  br i1 %c, label %b{k + 1}, label %b{k + 1}\n"
    s += f"b{n}:\n  ret void\n"
    for k in range(n + 1):
        s += f"  uselistorder label %b{k}, {{ 1, 0 }}\n"
    return s + "}\n"


@shape(1000)
def uselistorder_constant_expressions(n):
    # Every function uses a shared constant expression over @g and one of its
    # own, each written twice; the repeats are one uniqued expression, so the
    # shared one has three uses per function, one from inside the function's
    # own expression. Predicting its use list must visit each expression
    # once, not once per function or per use.
    s = "@g = global [64 x i8] zeroinitializer\n"
    shared = "getelementptr (i8, ptr @g, i64 1)"
    for k in range(n):
        own = f"getelementptr (i8, ptr {shared}, i64 {k + 2})"
        s += f"define void @f{k}() {{\n"
        s += f"  store ptr {shared}, ptr {own}\n"
        s += f"  store ptr {own}, ptr {shared}\n"
        s += "  ret void\n}\n"
    s += f"uselistorder ptr {shared}, {{ " + ", ".join(str(3 * n - 1 - k) for k in range(3 * n)) + " }\n"
    return s


@shape(2000)
def upgraded_intrinsic_calls(n):
    # The old name is remangled for opaque pointers on every module load.
    s = "declare void @llvm.memcpy.p0i8.p0i8.i64(ptr, ptr, i64, i1)\n"
    for k in range(n):
        s += f"define void @f{k}(ptr %d, ptr %s) {{\n"
        s += "  call void @llvm.memcpy.p0i8.p0i8.i64(ptr %d, ptr %s, i64 8, i1 false)\n  ret void\n}\n"
    return s


@shape(1000)
def upgraded_intrinsics_distinct(n):
    # Many distinct old-style declarations, each with a call.
    s = ""
    for k in range(n):
        w = 8 * (k + 1)
        s += f"declare i{w} @llvm.ctlz.i{w}(i{w}, i1)\n"
        s += f"define i{w} @f{k}(i{w} %x) {{\n  %r = call i{w} @llvm.ctlz.i{w}(i{w} %x, i1 false)\n  ret i{w} %r\n}}\n"
    return s


@shape(1000)
def implicit_intrinsic_types(n):
    # One undeclared intrinsic called with N types: each gets a declaration.
    s = "define void @f() {\n"
    for k in range(n):
        s += f"  %v{k} = call i{8 * (k + 1)} @llvm.vscale()\n"
    return s + "  ret void\n}\n"


@shape(500)
def named_struct_intrinsic_returns(n):
    # Every declaration returns a named struct of its own, and all have the
    # same name once the struct is a literal one. Each call becomes a call
    # and four moves of fields in the one block.
    width = 4  # 8N is 4000
    names = [f"{k:0{width}d}" for k in range(n)]
    s = "".join(f"%s{name} = type {{ i32, i1 }}\n" for name in names)
    for name in names:
        s += f"declare %s{name} @llvm.uadd.with.overflow.x{name}(i32, i32)\n"
    s += "define void @f() {\n"
    for name in names:
        s += f"  %a{name} = call %s{name} @llvm.uadd.with.overflow.x{name}(i32 1, i32 2)\n"
        s += f"  %b{name} = call %s{name} @llvm.uadd.with.overflow(i32 1, i32 2)\n"
    return s + "  ret void\n}\n"


@shape(500)
def unnamed_struct_intrinsics(n):
    # The structs have no names, so each declaration needs a number that no
    # other one of the same spelling has.
    s = "".join(f"%{k} = type {{ i32, [{10000 + k} x i8] }}\n" for k in range(n))
    s += "define void @f() {\n"
    for k in range(n):
        s += f"  %a{k:04d} = call %{k} @llvm.ssa.copy(%{k} zeroinitializer)\n"
    return s + "  ret void\n}\n"


@shape(2000)
def bit_count_spellings(n):
    # Many differently spelled declarations of one ctlz overload, each with
    # a call: all are remangled to llvm.ctlz.i32 and merged into one, so
    # merging must not walk the module once per declaration.
    # Fixed-width names keep the 8N source exactly 8x the N source.
    width = 5  # the shape base is 2000, so 8N is 16000
    s = "".join(
        f"declare i32 @llvm.ctlz.old{k:0{width}d}(i32, i1)\n" for k in range(n)
    )
    for k in range(n):
        name = f"{k:0{width}d}"
        s += f"define i32 @f{name}(i32 %x) {{\n  %r = call i32 @llvm.ctlz.old{name}(i32 %x, i1 false)\n  ret i32 %r\n}}\n"
    return s


@shape(2000)
def bit_count_spellings_with_orders(n):
    # The same merge as bit_count_spellings, but every retired declaration
    # also has a use-list directive. Recording which declarations contribute
    # to the one survivor's new order must not scan the contributors once per
    # declaration.
    width = 5  # the shape base is 2000, so 8N is 16000
    s = "".join(
        f"declare i32 @llvm.ctlz.old{k:0{width}d}(i32, i1)\n" for k in range(n)
    )
    for k in range(n):
        name = f"{k:0{width}d}"
        s += f"define i32 @f{name}(i32 %x) {{\n"
        s += f"  %a = call i32 @llvm.ctlz.old{name}(i32 %x, i1 false)\n"
        s += f"  %r = call i32 @llvm.ctlz.old{name}(i32 %a, i1 false)\n"
        s += "  ret i32 %r\n}\n"
        s += f"uselistorder ptr @llvm.ctlz.old{name}, {{ 1, 0 }}\n"
    return s


@shape(500)
def independent_intrinsic_merges_with_orders(n):
    # Every overload has its own canonical declaration, old spelling and
    # directive. A rebuild that rescans all directives per merged declaration
    # compares N directives N times. N=500 keeps the 8N module below the
    # cache cliff, where memory bandwidth would dominate the pass itself.
    s = ""
    for k in range(n):
        w = 8 * (k + 1)
        s += f"declare i{w} @llvm.ctlz.i{w}(i{w}, i1)\n"
        s += f"declare i{w} @llvm.ctlz.i{w}.p0(i{w}, i1)\n"
        s += f"define void @f{k}(i{w} %x) {{\n"
        s += f"  %a = call i{w} @llvm.ctlz.i{w}(i{w} %x, i1 false)\n"
        s += f"  %b = call i{w} @llvm.ctlz.i{w}(i{w} %a, i1 false)\n"
        s += f"  %c = call i{w} @llvm.ctlz.i{w}.p0(i{w} %b, i1 false)\n"
        s += "  ret void\n}\n"
        s += f"uselistorder ptr @llvm.ctlz.i{w}, {{ 1, 0 }}\n"
    return s


@shape(4000)
def fp16_conversions_one_block(n):
    # The upgrade replaces every call with two casts in its place; in one
    # block, placing them must not scan the block once per call.
    s = "declare i16 @llvm.convert.to.fp16(float)\ndefine void @f(float %x) {\n"
    s += "".join(f"  %r{k} = call i16 @llvm.convert.to.fp16(float %x)\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(2000)
def struct_return_calls(n):
    # One caller calls n old struct-return intrinsics: rewriting its block
    # once per declaration made the pass quadratic. The names use a fixed
    # width so the input itself grows exactly 8x, not 8.18x from longer
    # indices, which would fail a linear tool. N=2000 keeps the 8N module
    # below the cache cliff.
    s = "%struct.S = type { i32, i32 }\n"
    for k in range(n):
        s += f"declare %struct.S @llvm.aarch64.neon.ld{k:06d}.v8i8.p0(ptr)\n"
    s += "define void @f(ptr %p) {\n"
    for k in range(n):
        s += f"  %r{k:06d} = call %struct.S @llvm.aarch64.neon.ld{k:06d}.v8i8.p0(ptr %p)\n"
    return s + "  ret void\n}\n"


@shape(4000)
def nvvm_fresh_locals(n):
    # Each upgrade inserts casts with new slot locals; finding the next slot
    # must not scan every local already added.
    s = "declare float @llvm.nvvm.h2f(i16)\ndefine void @f(i16 %x) {\n"
    s += "".join(f"  %r{k} = call float @llvm.nvvm.h2f(i16 %x)\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(2000)
def global_gep_shared_fields(n):
    # Each struct holds the one before it twice: N types, 2^N paths. The
    # reader asks whether a global GEP's source type holds a scalable
    # vector, which must cost once per type, not once per path.
    s = "%t0 = type { i8 }\n"
    s += "".join(f"%t{k} = type {{ %t{k - 1}, %t{k - 1} }}\n" for k in range(1, n + 1))
    return s + f"@g = global ptr getelementptr (%t{n}, ptr null, i64 1)\n"


@shape(2000)
def inline_string_attrs(n):
    return "define void @f() " + " ".join(f'"k{k}"="v"' for k in range(n)) + " {\n  ret void\n}\n"


@shape(2000)
def metadata_strings_wide(n):
    return "!named = !{!0}\n!0 = !{" + ", ".join(f'!"s{k}"' for k in range(n)) + "}\n"


@shape(2000)
def ifuncs(n):
    s = "define ptr @r() {\n  ret ptr null\n}\n"
    return s + "".join(f"@i{k} = ifunc void (), ptr @r\n" for k in range(n))


@shape(2000)
def global_ctors(n):
    s = "".join(f"define void @c{k}() {{\n  ret void\n}}\n" for k in range(n))
    s += f"@llvm.global_ctors = appending global [{n} x {{ i32, ptr, ptr }}] ["
    s += ", ".join(f"{{ i32, ptr, ptr }} {{ i32 {k}, ptr @c{k}, ptr null }}" for k in range(n))
    return s + "]\n"


@shape(4000)
def big_then_small_functions(n):
    # One function of n blocks, then n one-block functions: per-function
    # tables cleared in place made each small function pay for the big one.
    s = "define void @big() {\nb0:\n"
    s += "".join(f"  %v{k} = add i32 0, 0\n  br label %b{k}\nb{k}:\n" for k in range(1, n))
    s += "  ret void\n}\n"
    return s + "".join(
        f"define void @f{k}(i32 %a) {{\n  %x = add i32 %a, 1\n  ret void\n}}\n"
        for k in range(n)
    )


@shape(1000)
def shared_long_attribute(n):
    # n functions sharing one group whose string grows with n: work done
    # per function on the group's text is quadratic.
    s = f'attributes #0 = {{ "long"="{"x" * (64 * n)}" }}\n'
    return s + "".join(f"define void @f{k}() #0 {{\n  ret void\n}}\n" for k in range(n))


@shape(1000)
def shared_wide_attribute_group(n):
    # n functions sharing one group with n attributes: expanding, joining or
    # copying the group per function is quadratic.
    attrs = " ".join(f'"a{k}"' for k in range(n))
    return f"attributes #0 = {{ {attrs} }}\n" + "".join(
        f"define void @f{k}() #0 {{\n  ret void\n}}\n" for k in range(n)
    )


@shape(2000)
def shared_wide_group_debug_callees(n):
    # n callee definitions share one wide attribute group, and a debug-bearing
    # caller calls each of them: checking whether a callee is interposable must
    # not rescan the shared group once per callee.
    attrs = " ".join(f'"a{k}"' for k in range(n))
    s = f"attributes #0 = {{ {attrs} }}\n"
    s += "".join(f"define void @g{k}() #0 {{\n  ret void\n}}\n" for k in range(n))
    s += "define void @f() !dbg !4 {\n"
    s += "".join(f"  call void @g{k}()\n" for k in range(n))
    s += "  ret void\n}\n"
    s += "!llvm.dbg.cu = !{!0}\n!llvm.module.flags = !{!2, !3}\n"
    s += (
        '!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, '
        'producer: "x", isOptimized: false, runtimeVersion: 0, '
        "emissionKind: FullDebug)\n"
    )
    s += '!1 = !DIFile(filename: "a.c", directory: "/")\n'
    s += '!2 = !{i32 7, !"Dwarf Version", i32 5}\n'
    s += '!3 = !{i32 2, !"Debug Info Version", i32 3}\n'
    s += (
        '!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, '
        "type: !5, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !0)\n"
    )
    s += "!5 = !DISubroutineType(types: !6)\n!6 = !{null}\n"
    return s


@shape(1000)
def shared_wide_parameter_group_calls(n):
    # n calls to one declaration whose parameter has n attributes: the
    # verifier expanded that list again for every call. The attributes are
    # written inline, as C++ text has no `#N` on a parameter ("expected ')'
    # at end of argument list"). n functions sharing one wide group are
    # measured by shared_wide_attribute_group.
    attrs = " ".join(f'"a{k}"' for k in range(n))
    s = f"declare void @g(i32 {attrs})\n"
    s += "define void @f() {\n"
    s += "".join("  call void @g(i32 0)\n" for _ in range(n))
    return s + "  ret void\n}\n"


@shape(1000)
def shared_wide_call_group(n):
    # n calls sharing one group with n attributes.
    attrs = " ".join(f'"a{k}"' for k in range(n))
    s = f"attributes #0 = {{ {attrs} }}\ndeclare void @g()\ndefine void @f() {{\n"
    s += "".join("  call void @g() #0\n" for _ in range(n))
    return s + "  ret void\n}\n"


@shape(1000)
def shared_wide_function_group_align(n):
    # n functions sharing one group of n attributes and `align=16`, which
    # becomes each function's alignment: splitting the alignment out of the
    # shared list again for every function copies the whole list.
    attrs = " ".join(f'"a{k}"' for k in range(n))
    s = f"attributes #0 = {{ {attrs} align=16 }}\n"
    return s + "".join(f"define void @f{k}() #0 {{\n  ret void\n}}\n" for k in range(n))


@shape(1000)
def shared_wide_global_group(n):
    # n globals sharing one group with n attributes.
    attrs = " ".join(f'"a{k}"' for k in range(n))
    s = f"attributes #0 = {{ {attrs} }}\n"
    return s + "".join(f"@g{k} = global i32 0 #0\n" for k in range(n))


@shape(1000)
def shared_wide_call_group_with_arg_attrs(n):
    # n call attribute lists that share a wide group and add one distinct
    # argument attribute each: seeding the group per list is quadratic.
    attrs = " ".join(f'"a{k}"' for k in range(n))
    s = f"attributes #0 = {{ {attrs} }}\ndeclare void @g(i32)\ndefine void @f() {{\n"
    s += "".join(f'  call void @g(i32 "b{k}" 0) #0\n' for k in range(n))
    return s + "  ret void\n}\n"


@shape(2000)
def gc_names(n):
    return "".join(f'define void @f{k}() gc "g{k}" {{\n  ret void\n}}\n' for k in range(n))


@shape(2000)
def metadata_kinds(n):
    # Distinct kinds on one instruction.
    s = "define void @f() {\n  ret void"
    s += "".join(f", !k{k} !0" for k in range(n))
    return s + "\n}\n!0 = !{}\n"


@shape(2000)
def function_attachments(n):
    # Distinct kinds on one function definition.
    s = "define void @f() " + " ".join(f"!k{k} !0" for k in range(n))
    return s + " {\n  ret void\n}\n!0 = !{}\n"


@shape(2000)
def callbr_dests(n):
    constraints = ",".join("!i" for _ in range(n))
    s = f'define void @f() {{\nentry:\n  callbr void asm "", "{constraints}"() to label %d ['
    s += ", ".join(f"label %i{k}" for k in range(n))
    s += "]\nd:\n  ret void\n"
    s += "".join(f"i{k}:\n  ret void\n" for k in range(n))
    return s + "}\n"


@shape(500)
def nested_vector_bitcasts(n):
    # n casts of one n-lane vector, back and forth between two types: each
    # level folds element by element, to a vector already folded.
    lanes = ", ".join(f"i32 {k + 1}" for k in range(n))
    value, ty = f"<{lanes}>", "i32"
    for _ in range(n):
        other = "float" if ty == "i32" else "i32"
        value = f"bitcast (<{n} x {ty}> {value} to <{n} x {other}>)"
        ty = other
    return f"@g = global <{n} x {ty}> {value}\n"


@shape(2000, rust_only=True)
def deeply_nested_vector_bitcasts(n):
    # At 8 * 500 a copy of the vector per level still takes less time than
    # the probe looks at. C++ overflows its stack on this many levels.
    return nested_vector_bitcasts(n)


# The first CPU this process may use; every tool runs on it alone.
CPU = min(os.sched_getaffinity(0))


# Bitcode shapes: each generator returns bytes, not text.


@shape(2000)
def shared_vector_index(n):
    """N typed-pointer GEPs share one N-lane vector struct index."""
    return rn_typed_bitcode.shared_vector_index(n)


@shape(2000)
def shared_splat_elements(n):
    """A global [N x <N x i32>] of one shared splat vector."""
    return rn_typed_bitcode.shared_splat_elements(n)


@shape(2000)
def shared_zero_elements(n):
    """A global [N x [N x i32]] of one shared zero array."""
    return rn_typed_bitcode.shared_zero_elements(n)


@shape(2000)
def shared_zero_dag(n):
    """N nested [2 x ...] zero arrays, each constant used twice by the next."""
    return rn_typed_bitcode.shared_zero_dag(n)


@shape(2000)
def forward_vector_bitcasts(n):
    """N bitcasts of one N-lane all-ones vector whose last lane is defined
    after them: a provisional answer must not be recomputed per bitcast."""
    return rn_typed_bitcode.forward_vector_bitcasts(n)


@shape(2000)
def chained_deferred_bitcasts(n):
    """N bitcasts, each of the next, the last of an all-ones constant defined
    after them: each waits on its source, and the chain must fold without a
    walk of it per bitcast."""
    return rn_typed_bitcode.chained_deferred_bitcasts(n)


@shape(1000)
def legacy_struct_access(n):
    """N typed-pointer struct-access declarations, one per struct: remangling
    each must not scan every pointer type of the module."""
    return rn_typed_bitcode.legacy_struct_access(n)


@shape(1000)
def implicit_section_shared_list(n):
    """N declarations share one attribute list of "implicit-section-name" and
    N string attributes: the reader must strip the section once per list."""
    return rn_typed_bitcode.implicit_section_shared_list(n)


@shape(4000)
def removed_constexpr_per_function(n):
    """One removed constant expression per small function. Expansion picks a
    fresh `constexpr` local in each function; a module-wide dense bitmap per
    function makes that n * n."""
    return rn_typed_bitcode.removed_constexpr_per_function(n)


# C++ looks through the whole switch for each edge.
@shape(4000, rust_only=True)
def switch_phi_constexprs(n):
    """One switch edge per target, each phi taking a removed constexpr: the
    switch must be rewritten once, not once per edge."""
    return rn_typed_bitcode.switch_phi_constexprs(n)


@shape(1000)
def phi_removed_constexprs(n):
    """A phi of N removed constexprs, one per edge: each operand gets an edge
    block and an instruction."""
    return rn_typed_bitcode.phi_removed_constexprs(n)


@shape(4000)
def nested_removed_constexprs(n):
    """An array of N removed constexprs, each an operand of the next: each
    becomes one instruction, without recursion."""
    return rn_typed_bitcode.nested_removed_constexprs(n)


@shape(4000)
def initializers_and_constants_blocks(n):
    """N variables, each with an initializer in a constants block of its own, and
    one constant that no initializer can use: a block must not look at every
    variable that still waits for its value."""
    return rn_typed_bitcode.initializers_and_constants_blocks(n)


@shape(1000)
def memcpy_declaration_merges(n):
    """N memcpy spellings with an alignment operand that upgrade to one."""
    s = "".join(
        f"declare void @llvm.memcpy.p0i8.p0i8.a{k}.i64(ptr, ptr, i64, i32, i1)\n"
        for k in range(n)
    )
    s += "define void @f(ptr %a, ptr %b) {\n"
    for k in range(n):
        s += f"  call void @llvm.memcpy.p0i8.p0i8.a{k}.i64(ptr %a, ptr %b, i64 8, i32 1, i1 false)\n"
    return s + "  ret void\n}\n"


@shape(2000)
def struct_chain_allocas(n):
    """A chain of N structs, each in the next, and one alloca of each."""
    s = "%t0 = type { i32 }\n"
    s += "".join(f"%t{k} = type {{ %t{k - 1}, i8 }}\n" for k in range(1, n))
    s += "define void @f() {\n"
    s += "".join(f"  %a{k} = alloca %t{k}\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(2000)
def wide_struct_alignment(n):
    """N allocas of one N-field struct."""
    s = "%t = type { " + ", ".join(["i32"] * n) + " }\n"
    s += "define void @f() {\n"
    s += "".join(f"  %a{k} = alloca %t\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(1000)
def long_datalayout_queries(n):
    """N specifications in the layout string and N entities that ask it."""
    s = 'target datalayout = "e' + "".join(f"-i{k + 65}:64" for k in range(n)) + '"\n'
    s += "define void @f(ptr %p) {\n"
    for k in range(n):
        s += f"  %a{k} = alloca i{k + 65}\n  call void @g{k}()\n"
    s += "  ret void\n}\n"
    return s + "".join(f"declare void @g{k}()\n" for k in range(n))


@shape(20000)
def float_literal_digits(n):
    """One literal with N digits, and one with N zeros at its end."""
    return f"@a = global double 1.{'3' * n}\n@b = global double 1{'0' * 30}.{'0' * n}\n"


@shape(2000)
def lifetime_pointer_chain(n):
    """N lifetime calls on the end of a chain of N zero offsets."""
    s = "declare void @llvm.lifetime.start.p0(i64, ptr)\n"
    s += "define void @f() {\n  %g0 = alloca [4 x i32]\n"
    s += "".join(
        f"  %g{k} = getelementptr i32, ptr %g{k - 1}, i64 0\n" for k in range(1, n)
    )
    call = f"  call void @llvm.lifetime.start.p0(i64 4, ptr %g{n - 1})\n"
    return s + call * n + "  ret void\n}\n"


@shape(2000)
def wide_struct_constant_geps(n):
    """N constant addresses in one global of N fields."""
    s = "%s = type { " + ", ".join(["i32"] * n) + " }\n@g = global %s zeroinitializer\n"
    return s + "".join(
        f"@p{k} = global ptr getelementptr (%s, ptr @g, i32 0, i32 {k})\n" for k in range(n)
    )


@shape(1000)
def stores_of_an_incomplete_struct(n):
    """N accesses to a struct of N fields whose last field is defined last,
    each after the definition of another type."""
    s = "%w = type { " + "i32, " * n + "%late }\n"
    for k in range(n):
        s += f"define void @f{k}(ptr %p) {{\n  store %w zeroinitializer, ptr %p, align 4\n"
        s += "  %a = load %w, ptr %p, align 4\n  %b = alloca %w, align 4\n  ret void\n}\n"
        s += f"%t{k} = type {{ i32 }}\n@g{k} = external global %w\n"
    return s + "%late = type { i8 }\n"


@shape(2000)
def late_bool_compares(n):
    """N types before i1 in the type table, and N comparisons."""
    s = "".join(f"@g{k} = global [{k + 1} x i8] zeroinitializer\n" for k in range(n))
    s += "define void @f(i32 %a) {\n"
    s += "".join(f"  %c{k} = icmp eq i32 %a, {k}\n" for k in range(n))
    return s + "  ret void\n}\n"


@shape(2000)
def summary_name_attachments(n):
    """N summary entries that name one global of N attachments."""
    s = "@g = global i32 0" + "".join(f", !k{k} !0" for k in range(n)) + "\n!0 = !{}\n"
    s += '^0 = module: (path: "m", hash: (0, 0, 0, 0, 0))\n'
    flags = (
        "linkage: external, visibility: default, notEligibleToImport: 0, live: 0,"
        " dsoLocal: 0, canAutoHide: 0, importType: definition"
    )
    variable = f"(module: ^0, flags: ({flags}), varFlags: (readonly: 0, writeonly: 0, constant: 0))"
    return s + "".join(
        f'^{k + 1} = gv: (name: "g", summaries: (variable: {variable}))\n' for k in range(n)
    )


@shape(4000)
def shared_wide_attribute_list(n):
    """N calls of one group whose text grows with N."""
    s = "declare void @g()\ndefine void @f() {\n" + "  call void @g() #0\n" * n
    return s + f'  ret void\n}}\nattributes #0 = {{ "long"="{"x" * (64 * n)}" }}\n'


@shape(2000, reader_only=True)
def long_attribute_types(n):
    """N attributes that name one type with N parameters.

    The text of each attribute held the whole spelling. `llvm-dis` prints it
    at each of them, so its output is quadratic, in C++ too.
    """
    s = '%t = type target("a"' + ", i8" * n + ")\n"
    return s + "".join(f"declare void @f{10000 + k}(ptr sret(%t))\n" for k in range(n))


@shape(1000, reader_only=True)
def doubling_attribute_types(n):
    """Attributes for a chain of N types that each name the last one twice.

    A spelling doubles with each step: only the first few can be written out.
    """
    # The name is empty: measuring a spelling must count the rest of it.
    s = '%t10000 = type target("")\n'
    for k in range(10001, 10000 + n):
        s += f'%t{k} = type target("", %t{k - 1}, %t{k - 1})\n'
        s += f"declare void @f{k}(ptr sret(%t{k}))\n"
    return s


# Nesting that C++ LLVM reads with one stack frame per level, and crashes on.
@shape(4000, rust_only=True)
def nested_metadata(n):
    """N tuples, N locations and N lists of a generic node, each in the next."""
    location = "!DILocation(line: 1, scope: !1, inlinedAt: "
    return (
        "!named = !{!0, !2, !3}\n!0 = " + "!{" * n + "}" * n + "\n"
        "!1 = distinct !DISubprogram(name: \"f\", type: !4, unit: !6)\n"
        "!2 = !{" + location * n + "null" + ")" * n + "}\n"
        "!3 = !{" + "!GenericDINode(tag: 1, operands: {" * n + "})" * n + "}\n"
        "!4 = !DISubroutineType(types: !5)\n!5 = !{null}\n"
        "!6 = distinct !DICompileUnit(language: DW_LANG_C99, file: !7)\n"
        '!7 = !DIFile(filename: "a", directory: "b")\n'
        '!llvm.dbg.cu = !{!6}\n!llvm.module.flags = !{!8}\n'
        '!8 = !{i32 2, !"Debug Info Version", i32 3}\n'
    )


@shape(1000, rust_only=True)
def metadata_above_merged_nodes(n):
    """Two equal chains of N nodes that differ only in how the last expression
    is written, and N equal pairs of tuples above equal types."""
    s = ""
    for first, end in ((0, "DW_OP_deref "), (n + 1, "DW_OP_deref")):
        for k in range(first, first + n):
            s += (
                f"!{k} = !{{!{k + 1}}}\n" if (k - first) % 2
                else f"!{k} = !GenericDINode(tag: 3, operands: {{!{k + 1}}})\n"
            )
        s += f"!{first + n} = !{{!DIExpression({end})}}\n"
    pairs = range(2 * n + 2, 8 * n + 2, 3)
    for k in pairs:
        s += (
            f"!{k} = !{{!{k + 1}}}\n"
            f"!{k + 1} = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: !{k + 2})\n"
            f'!{k + 2} = !DIBasicType(name: "t{(k - pairs.start) // 6}")\n'
        )
    s += f"!named = !{{!0, !{n + 1}}}\n"
    s += "!pairs = !{" + ", ".join(f"!{k}" for k in pairs) + "}\n"
    return s


@shape(2000, rust_only=True)
def metadata_merges_below_wide_tuples(n):
    """Two chains that merge from the end on, one node at a time, in two tuples
    that have every node of a chain as an operand."""
    last = 2 * n
    s = "!n = !{!0, !1}\n"
    for first in (0, 1):
        s += f"!{first} = !{{" + ", ".join(f"!{k + first}" for k in range(2, last, 2)) + "}\n"
    s += "".join(f"!{k} = !{{!{k + 2}}}\n" for k in range(2, last))
    return s + f"!{last} = !DIExpression(DW_OP_deref)\n!{last + 1} = !DIExpression( DW_OP_deref)\n"


@shape(2000, rust_only=True)
def debug_equal_types_with_members(n):
    """Every type has the members of the one before it, too, and each member is
    there twice."""
    s = "!llvm.module.flags = !{!0}\n" + '!0 = !{i32 2, !"Debug Info Version", i32 3}\n'
    s += '!1 = !DIBasicType(name: "i", size: 32)\n'
    s += "!types = !{" + ", ".join(f"!{4 * k}" for k in range(1, n + 1)) + "}\n"
    for k in range(4, 4 * n + 4, 4):
        s += f"!{k} = !DICompositeType(tag: DW_TAG_structure_type, elements: !{k + 1}, "
        s += f'identifier: "T{k}")\n'
        others = f", !{k - 2}, !{k - 1}" if k > 4 else ""
        s += f"!{k + 1} = !{{!{k + 2}, !{k + 3}{others}}}\n"
        for member, size in ((k + 2, 32), (k + 3, 64)):
            s += f'!{member} = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !{k}, '
            s += f"baseType: !1, size: {size})\n"
    return s


@shape(4000, rust_only=True)
def nested_constants(n):
    """N of each constant expression, each an operand of the next."""
    s = "@g = global i8 0\n"
    base = "ptrtoint (ptr @g to i64)"
    for k, (ty, head, tail) in enumerate([
        ("ptr", "getelementptr (i8, ptr ", ", i64 1)"),
        ("ptr", "getelementptr (i8, ptr @g, i64 ptrtoint (ptr ", " to i64))"),
        ("i64", "add (i64 ", ", i64 1)"),
        ("i64", f"sub (i64 {base}, i64 ", ")"),
        ("i64", "ptrtoint (ptr inttoptr (i32 trunc (i64 ", " to i32) to ptr) to i64)"),
        ("ptr", "ptrauth (ptr @g, i32 0, i64 1, ptr ", ")"),
        (
            "i64",
            "extractelement (<vscale x 2 x i64> insertelement"
            " (<vscale x 2 x i64> poison, i64 ",
            ", i32 1), i32 0)",
        ),
    ]):
        inner = "@g" if ty == "ptr" else base
        s += f"@p{k} = global {ty} " + head * n + inner + tail * n + "\n"
    return s


@shape(2000)
def attributes_in_place_and_groups(n):
    # The list of each function, call and variable is merged with its groups.
    s = "".join(f'@v{k} = global i32 0 "v"="{k}" #0 #1\n' for k in range(n))
    for k in range(n):
        s += f'define void @f{k}() nounwind "k"="{k}" #0 #1 {{\n'
        s += f'  call void @f{k}() cold "c"="{k}" #1 #0\n  ret void\n}}\n'
    return s + 'attributes #0 = { "k"="zero" "z" }\nattributes #1 = { noinline "o" }\n'


@shape(1000)
def attributes_that_one_wide_group_overrides(n):
    # Each function and call has an attribute of its own that the group has.
    s = "attributes #0 = { " + " ".join(f'"a{k}"' for k in range(n)) + " }\n"
    for k in range(n):
        s += f'define void @f{k}() "a{k}" #0 {{\n  call void @f{k}() "a{n - 1 - k}" #0\n  ret void\n}}\n'
    return s


@shape(1000)
def attributes_that_one_wide_group_overrides_in_part(n):
    # The function has one more, and they all end with the same attributes.
    s = "attributes #0 = { " + " ".join(f'"a{k}"' for k in range(n)) + " }\n"
    for k in range(n):
        s += f'define void @f{k}() "a{k}"="{k}" "z" #0 {{\n  call void @f{k}() "a{n - 1 - k}" cold #0\n  ret void\n}}\n'
    return s


@shape(2000)
def groups_of_one_function(n):
    groups = " ".join(f"#{k}" for k in range(n))
    s = f"define void @f() {groups} {{\n  call void @f() {groups}\n  ret void\n}}\n"
    return s + "".join(f'attributes #{k} = {{ "k{k}" }}\n' for k in range(n))


@shape(4000)
def undefined_groups(n):
    s = "".join(f"@v{k} = global i32 0 #{3 * k}\n" for k in range(n))
    return s + "".join(
        f"define void @f{k}() cold #{3 * k + 1} {{\n  call void @f{k}() #{3 * k + 2}\n  ret void\n}}\n"
        for k in range(n)
    )


@shape(4000)
def forward_references_in_address_spaces(n):
    s = "@t = global i32 0\ndefine void @user() {\n"
    for k in range(n):
        s += f"  call addrspace(1) void @f{k}()\n"
        s += f"  store ptr addrspace(2) @v{k}, ptr dso_local_equivalent @e{k}, align 8\n"
    s += "  ret void\n}\n"
    for k in range(n):
        s += f"declare void @f{k}() addrspace(1)\ndeclare void @e{k}()\n"
        s += f"@v{k} = addrspace(2) global i32 {k}\n"
    return s


@rejected
@shape(8000)
def undefined_globals(n):
    # One error, for the smallest name of all that nothing defines.
    s = "".join(f"  call void @f{n - k}()\n  store ptr @{k}, ptr @v{k}, align 8\n" for k in range(n))
    return "define void @user() {\n" + s + "  ret void\n}\n"


@shape(4000)
def old_masked_calls(n):
    s = "define <4 x float> @f(ptr %p, <4 x i1> %m, <4 x float> %q) {\n"
    for k in range(n):
        s += f"  %a{k} = call fast <4 x float> @llvm.masked.load.v4f32.p0(ptr %p, i32 4, <4 x i1> %m, <4 x float> %q)\n"
        s += f"  call void @llvm.masked.store.v4f32.p0(<4 x float> %a{k}, ptr %p, i32 4, <4 x i1> %m)\n"
    s += "  ret <4 x float> %q\n}\n"
    s += "declare <4 x float> @llvm.masked.load.v4f32.p0(ptr, i32, <4 x i1>, <4 x float>)\n"
    return s + "declare void @llvm.masked.store.v4f32.p0(<4 x float>, ptr, i32, <4 x i1>)\n"


@shape(4000)
def old_memory_calls(n):
    s = "define void @f(ptr %p, ptr %q) {\n"
    for k in range(n):
        s += f"  call void @llvm.memcpy.p0.p0.i64(ptr %p, ptr align 2 %q, i64 {k}, i32 8, i1 false)\n"
        s += f"  call void @llvm.memset.p0.i64(ptr %p, i8 0, i64 {k}, i32 4, i1 false), !foo !{{i32 {k}}}\n"
    s += "  ret void\n}\n"
    s += "declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i32, i1)\n"
    return s + "declare void @llvm.memset.p0.i64(ptr, i8, i64, i32, i1)\n"


@shape(2000)
def old_ptest_calls(n):
    # Two casts per call, each with a name of its own in its function.
    s = "define void @f(<4 x float> %v) {\n"
    s += "".join(
        f"  %a{k} = call i32 @llvm.x86.sse41.ptestc(<4 x float> %v, <4 x float> %v)\n" for k in range(n)
    )
    s += "  ret void\n}\n"
    for k in range(n):
        s += f"define i32 @g{k}(<4 x float> %v) {{\n"
        s += "  %a = call i32 @llvm.x86.sse41.ptestc(<4 x float> %v, <4 x float> %v)\n  ret i32 %a\n}\n"
    return s + "declare i32 @llvm.x86.sse41.ptestc(<4 x float>, <4 x float>)\n"


@shape(4000)
def constant_extracts(n):
    s = "@g = global i8 0\n"
    for k in range(n):
        lanes = f"i64 ptrtoint (ptr @g to i64), i64 {k}, i64 poison, i64 {k + 1}"
        s += f"@e{k} = global i64 extractelement (<4 x i64> <{lanes}>, i32 {k % 4})\n"
    lanes = ", ".join(f"i64 {k}" for k in range(n))
    return s + f"@w = global i64 extractelement (<{n} x i64> <{lanes}>, i64 {n - 1})\n"


@shape(4000)
def constant_vector_folds(n):
    """Operations on constants of N lanes, one splat in N places, and N sums
    that fold with the one below."""
    lanes = ", ".join(f"i32 {k}" for k in range(n))
    vector = f"<{n} x i32>"
    s = "@g = global i8 0\n"
    for k, value in enumerate([
        f"add ({vector} <{lanes}>, {vector} <{lanes}>)",
        f"xor ({vector} <{lanes}>, {vector} splat (i32 1))",
        f"shufflevector ({vector} <{lanes}>, {vector} poison, {vector} <{lanes}>)",
        f"ptrtoint (<{n} x ptr> getelementptr (i8, ptr @g, {vector} <{lanes}>) to {vector})",
    ]):
        s += f"@v{k} = global {vector} {value}\n"
    base = "ptrtoint (ptr @g to i64)"
    for k in range(n):
        s += f"@s{k} = global <1024 x i8> splat (i8 1)\n" if k % 16 == 0 else ""
        s += f"@a{k} = global i64 add (i64 add (i64 {base}, i64 {k}), i64 1)\n"
    return s


@shape(4000)
def insertelement_extracts(n):
    """N extracts of one lane from a chain of N insertelements."""
    return rn_typed_bitcode.insertelement_extracts(n)


for generator, base, *reader_only in rn_bitcode_shapes.SHAPES:
    shape(base, reader_only=any(reader_only))(generator)


# A linear tool takes under 1 GB on every shape at 64N. One that keeps a
# quadratic amount must not take the machine down before it is judged.
MEMORY_LIMIT = 9 << 30


def limit_child() -> None:
    """One CPU, and no more memory than MEMORY_LIMIT."""
    os.sched_setaffinity(0, {CPU})
    resource.setrlimit(resource.RLIMIT_AS, (MEMORY_LIMIT, MEMORY_LIMIT))


def cpu_seconds(
    command: list[str], timeout: float, reject: bool = False
) -> tuple[tuple[float, float] | None, str]:
    """CPU time of one run, in the tool and in the kernel, or None and the
    reason it failed. With `reject`, the run must fail with exit status 1, as
    a tool does on invalid input."""
    # stderr goes to a file, not a pipe: a tool that reports one error per
    # construct would fill a pipe nobody reads until it exits, and block.
    with tempfile.TemporaryFile() as stderr:
        process = subprocess.Popen(
            command, stdout=subprocess.DEVNULL, stderr=stderr, preexec_fn=limit_child
        )
        deadline = time.monotonic() + timeout
        while True:
            pid, status, usage = os.wait4(process.pid, os.WNOHANG)
            if pid:
                break
            if time.monotonic() > deadline:
                process.kill()
                os.wait4(process.pid, 0)
                return None, f"timed out after {timeout:.0f} s"
            time.sleep(0.002)
        stderr.seek(0)
        error = stderr.read().decode(errors="replace").strip()
    code = process.returncode = os.waitstatus_to_exitcode(status)
    if reject and code == 0:
        return None, "accepted an input it must reject"
    if code != (1 if reject else 0):
        lines = error.splitlines()
        # The last lines of a source error quote the source.
        what = next((line for line in lines if "error" in line), lines[-1] if lines else "")
        return None, f"exit {code}: {what[:160]}"
    return (usage.ru_utime, usage.ru_stime), ""


def best_of(
    command: list[str], runs: int, timeout: float, reject: bool = False
) -> tuple[float | None, str]:
    best = None
    for _ in range(runs):
        seconds, error = cpu_seconds(command, timeout, reject)
        if seconds is None:
            return None, error
        best = sum(seconds) if best is None else min(best, sum(seconds))
    return best, ""


class CpuTime(NamedTuple):
    """The time of several runs of one command."""

    # The best, in the tool and the kernel together.
    total: float
    # The mean, in the kernel. Not the best: the kernel samples where a run
    # spends its time at each tick of a clock of some milliseconds, so a short
    # run can seem to spend none there.
    kernel: float


def cpu_time(
    command: list[str], runs: int, timeout: float, reject: bool = False
) -> tuple[CpuTime | None, str]:
    samples = []
    for _ in range(runs):
        seconds, error = cpu_seconds(command, timeout, reject)
        if seconds is None:
            return None, error
        samples.append(seconds)
    kernel = sum(in_kernel for _, in_kernel in samples) / runs
    return CpuTime(min(map(sum, samples)), kernel), ""


# Cachegrind without its cache simulation runs a tool about 20 to 50 times
# slower; a run gets this many times --timeout.
VALGRIND_SLOWDOWN = 50


def instruction_count(
    valgrind: str,
    command: list[str],
    reject: bool = False,
    *,
    timeout: float,
    cpu: int = CPU,
    second_cpu: int | None = None,
) -> tuple[int | None, str]:
    """Instructions one run executes (cachegrind's `I refs`), or None and the
    reason it could not be counted. Pinned to one CPU like `cpu_seconds`, or to
    two, so the tool's thread pool, and with it the count, is the same on any
    host."""
    cpus = {cpu} if second_cpu is None else {cpu, second_cpu}
    with tempfile.TemporaryDirectory() as scratch:
        full = [
            valgrind,
            "--tool=cachegrind",
            "--cache-sim=no",
            f"--cachegrind-out-file={Path(scratch) / 'cachegrind.out'}",
            *command,
        ]
        try:
            result = subprocess.run(
                full,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
                timeout=timeout * VALGRIND_SLOWDOWN,
                preexec_fn=lambda: os.sched_setaffinity(0, cpus),
            )
        except FileNotFoundError:
            return None, f"{valgrind} not found"
        except subprocess.TimeoutExpired:
            return None, f"timed out under valgrind after {timeout * VALGRIND_SLOWDOWN:.0f} s"
    error = result.stderr.decode(errors="replace")
    if result.returncode != (1 if reject else 0):
        lines = error.strip().splitlines()
        return None, f"exit {result.returncode} under valgrind: {lines[-1][:160] if lines else ''}"
    match = re.search(r"I\s+refs:\s+([\d,]+)", error)
    if not match:
        return None, "no instruction count in valgrind's output"
    return int(match.group(1).replace(",", "")), ""


def over_limit(
    costs: tuple[float, float], sizes: tuple[int, int], max_growth: float, times: float = 1.0
) -> bool:
    """Whether a cost grew faster than the input from N to 8N, over `times`
    the limit. Compared by cross multiplication: a linear tool has
    large_cost/small_cost <= large_bytes/small_bytes, and --max-growth 8 means
    no growth per byte."""
    small_cost, large_cost = costs
    small_bytes, large_bytes = sizes
    limit = small_cost * large_bytes * max_growth / 8.0
    return large_cost * small_bytes > times * limit * (1.0 + 1e-9)


# Counts of one command differ by a few instructions in a million: the length
# of the path and where the kernel puts the stack are part of them. It shows
# where the input of a tool does not grow at all, as for the digits of a
# literal that is one double in bitcode.
COUNT_NOISE = 1.005


def added_bytes_cost_more(
    costs: tuple[int, int, int], sizes: tuple[int, int, int], max_growth: float
) -> bool:
    """Whether a byte added from the second size to the third costs more than
    one added from the first to the second, given the counts at the three."""
    added_costs = costs[1] - costs[0], costs[2] - costs[1]
    added_sizes = sizes[1] - sizes[0], sizes[2] - sizes[1]
    if min(added_sizes) <= 0:
        # The input does not grow with N, so a linear tool costs the same.
        return over_limit(costs[1:], sizes[1:], max_growth, COUNT_NOISE)
    return over_limit(added_costs, added_sizes, max_growth, COUNT_NOISE)


# How much of a tool's time the kernel's work may grow by beyond the input,
# from 8N to 64N. Work that is quadratic and 2% of the time at 8N is over it.
KERNEL_EXCESS = 0.1


def kernel_grows(times: tuple[CpuTime, CpuTime], growth: float) -> bool:
    """Whether the time in the kernel grew by more than `growth` from 8N to
    64N, and by a notable part of what a linear tool takes at 64N."""
    small, large = times
    return large.kernel - growth * small.kernel > KERNEL_EXCESS * growth * small.total


class ToolRun(NamedTuple):
    """A tool on a shape, at N and at 8N."""

    shape: str
    key: str
    # The commands, each with whether it must reject its input.
    commands: tuple[tuple[list[str], bool], tuple[list[str], bool]]
    sizes: tuple[int, int]


def time_at_64n(
    args, run: ToolRun, measured: tuple[dict, dict, dict, dict]
) -> tuple[str | None, str]:
    """What is wrong with the time of `run` from 8N to 64N, and that time.
    `measured` is what `measure` gave for the shape at 64N."""
    _, errors, sizes, commands = measured
    if run.key.endswith("(C++)") and "C++ as" in errors:
        # No fault of the tool that reads what C++ writes.
        return None, f"not run at 64N (C++ as: {errors['C++ as']})"
    if run.key in errors or run.key not in sizes:
        error = f"not confirmed at 64N ({errors.get(run.key, 'its input was not written')})"
        return error, error
    times = []
    for (command, reject), runs in (
        (run.commands[1], args.runs * 3),
        (commands[run.key], args.runs),
    ):
        time_taken, error = cpu_time(command, runs, args.timeout, reject)
        if not time_taken:
            error = f"not confirmed at 64N ({error})"
            return error, error
        times.append(time_taken)
    small, large = times
    bytes_growth = sizes[run.key] / run.sizes[1]
    described = (
        f"at 64N {large.total * 1000:.0f} ms ({large.total / small.total:.1f}x for"
        f" {bytes_growth:.2f}x input), kernel {small.kernel * 1000:.1f}->{large.kernel * 1000:.1f} ms"
    )
    ends = run.sizes[1], sizes[run.key]
    if over_limit((small.total, large.total), ends, args.max_growth, args.larger_ceiling):
        problem = f"grows {large.total / small.total:.0f}x from 8N to 64N"
    elif kernel_grows((small, large), bytes_growth * args.max_growth / 8.0):
        ratio = large.kernel / max(small.kernel, 1e-9)
        problem = f"takes {ratio:.0f}x the time in the kernel from 8N to 64N"
    else:
        return None, described
    return f"{problem} for {bytes_growth:.2f}x input", described


def check_fast_runs(args, runs: list[ToolRun]) -> list[str]:
    """The problems of `runs`, judged by the instructions they execute."""
    cpus: queue.SimpleQueue[int] = queue.SimpleQueue()
    for cpu in sorted(os.sched_getaffinity(0)):
        cpus.put(cpu)

    def count(command: list[str], reject: bool) -> tuple[int | None, str]:
        cpu = cpus.get()
        try:
            return instruction_count(args.valgrind, command, reject, timeout=args.timeout, cpu=cpu)
        finally:
            cpus.put(cpu)

    def judge(run: ToolRun) -> tuple[str | None, tuple[int, int] | None]:
        """What is wrong with `run`, with its counts if that is its growth."""
        (small, small_error), (large, large_error) = (count(*command) for command in run.commands)
        what = f"{run.shape}: {run.key}"
        if not small or not large:
            why = small_error or large_error or "no instructions counted"
            return f"{what} is too fast to time, and was not counted ({why})", None
        if not over_limit((small, large), run.sizes, args.max_growth, COUNT_NOISE):
            return None, None
        return (
            f"{what} executes {large / small:.2f}x the instructions from N to 8N"
            f" for {run.sizes[1] / run.sizes[0]:.2f}x input"
            f" ({small / 1e6:.2f}M->{large / 1e6:.2f}M)"
        ), (small, large)

    def confirm(run: ToolRun, counts: tuple[int, int]) -> str | None:
        """What a third count, at 64N, says about a tool that seems to grow."""
        base, generate, rust_only, reader_only = SHAPES[run.shape]
        _, errors, sizes, commands = measure(
            args, run.shape, base * 64, generate, rust_only, reader_only, 1
        )
        if run.key in errors or run.key not in sizes:
            return f"not confirmed at 64N ({errors.get(run.key, 'its input was not written')})"
        third, error = count(*commands[run.key])
        if not third:
            return f"not confirmed at 64N ({error or 'no instructions counted'})"
        if not added_bytes_cost_more((*counts, third), (*run.sizes, sizes[run.key]), args.max_growth):
            return None
        return (
            f"{third / counts[1]:.2f}x from 8N to 64N for {sizes[run.key] / run.sizes[1]:.2f}x input"
            f" (->{third / 1e6:.2f}M)"
        )

    with concurrent.futures.ThreadPoolExecutor(min(args.jobs, cpus.qsize())) as pool:
        first = list(pool.map(judge, runs))
    problems = []
    # One by one: the tools of one shape write and read the same files.
    for run, (problem, counts) in zip(runs, first):
        if counts:
            print(f"\n{problem}: counting again at 64N")
            confirmed = confirm(run, counts)
            problem = f"{problem}; {confirmed}" if confirmed else None
        if problem:
            problems.append(problem)
    return problems


# llvm-as-rust reads a source of this size with two parsers, if it ends with
# metadata that follows a function.
IN_PARTS = f"; {'x' * (8 << 20)}\ndeclare void @a.function.before.it()\n"

# Shapes with metadata that a merge of the parts cannot take. The parts are
# then dropped, and one parser reads the whole source.
NOT_MERGED = {
    "associated_with_an_alias_chain": "constants that name an alias",
    "debug_invalid_record_per_block": "a node written in a debug record",
    "debug_subprograms_with_many_flags": "nodes defined between the functions",
    "metadata_nested_constant": "a constant with a type that the module names",
}

# Two parsers take 0.7 to 0.95 times the instructions of one, and at least 1.6
# times when the parts are dropped.
MAX_COST_OF_PARTS = 1.25


def ends_with_metadata(source: str | bytes) -> bool:
    """Whether the last line is a metadata node or list."""
    return isinstance(source, str) and source.rstrip("\n").rpartition("\n")[2][:1] == "!"


def check_in_parts(args, names: list[str]) -> list[str]:
    """The problems of llvm-as-rust with the shapes `names` where it reads the
    metadata block on a second thread."""
    cpus = sorted(os.sched_getaffinity(0))[:2]

    def judge(name: str) -> str | None:
        base, generate, _, _ = SHAPES[name]
        counts, sizes = [], []
        for size in (max(1, base // 8), base, base * 8):
            source = generate(size)
            path = args.out / f"{name}-{size}.parts.ll"
            path.write_text(IN_PARTS + source)
            command = [str(args.rust_bin / "llvm-as-rust"), "-disable-verify", "-o", os.devnull]
            # One CPU has one parser.
            for second_cpu in (cpus[1], None) if size == base else (cpus[1],):
                count, error = instruction_count(
                    args.valgrind,
                    [*command, str(path)],
                    timeout=args.timeout,
                    cpu=cpus[0],
                    second_cpu=second_cpu,
                )
                if not count:
                    path.unlink()
                    return f"{name}: rust as in parts was not counted ({error or 'no instructions'})"
                if second_cpu is None:
                    in_one = count
                else:
                    counts.append(count)
            path.unlink()
            sizes.append(len(source.encode()))
        cost = counts[1] / in_one
        if (cost > MAX_COST_OF_PARTS) != (name in NOT_MERGED):
            return (
                f"{name}: rust as in parts executes {cost:.2f} times the instructions of one"
                f" parser: the parts were {'dropped' if cost > MAX_COST_OF_PARTS else 'merged'},"
                f" and NOT_MERGED says otherwise"
            )
        if not added_bytes_cost_more(tuple(counts), tuple(sizes), args.max_growth):
            return None
        first, second = (
            (counts[i + 1] - counts[i]) / (sizes[i + 1] - sizes[i]) for i in range(2)
        )
        return (
            f"{name}: rust as in parts executes {first:.0f} instructions for each byte"
            f" from N/8 to N, and {second:.0f} from N to 8N"
        )

    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        return [problem for problem in pool.map(judge, names) if problem]


def measure(
    args, name: str, size: int, generate, rust_only: bool, reader_only: bool, runs: int
) -> tuple[dict, dict, dict, dict]:
    """Times, errors and input sizes per tool, and the command each tool ran
    with whether it must reject its input, for counting its instructions."""
    rust = args.rust_bin
    times: dict[str, float | None] = {}
    errors: dict[str, str] = {}
    input_bytes: dict[str, int] = {}
    commands: dict[str, tuple[list[str], bool]] = {}

    def record(key, command, reject=False):
        commands[key] = (command, reject)
        times[key], error = best_of(command, runs, args.timeout, reject)
        if error:
            errors[key] = error
        else:
            try:
                input_bytes[key] = os.path.getsize(command[-1])
            except OSError:
                # The faked tools in the tests do not write their output.
                input_bytes[key] = len(generated.encode())

    generated = generate(size)
    if isinstance(generated, bytes):
        bitcode = args.out / f"{name}-{size}.bc"
        bitcode.write_bytes(generated)
        if not reader_only:
            record("rust dis", [str(rust / "llvm-dis-rust"), "-o", os.devnull, str(bitcode)])
        record("rust dis -d", [str(rust / "llvm-dis-rust"), "-disable-output", str(bitcode)])
        if args.cxx_bin and not rust_only and not reader_only:
            record("C++ dis", [str(args.cxx_bin / "llvm-dis"), "-o", os.devnull, str(bitcode)])
        return times, errors, input_bytes, commands
    source = args.out / f"{name}-{size}.ll"
    source.write_text(generated)
    if name in REJECTED:
        record("rust as", [str(rust / "llvm-as-rust"), "-o", os.devnull, str(source)], True)
        if args.cxx_bin and not rust_only:
            record("C++ as", [str(args.cxx_bin / "llvm-as"), "-o", os.devnull, str(source)], True)
        return times, errors, input_bytes, commands
    rust_bc = source.with_suffix(".r.bc")
    cxx_bc = source.with_suffix(".c.bc")

    if reader_only:
        record("rust as", [str(rust / "llvm-as-rust"), "-o", str(rust_bc), str(source)])
        record(
            "rust as -nv",
            [str(rust / "llvm-as-rust"), "-disable-verify", "-o", os.devnull, str(source)],
        )
        if "rust as" not in errors:
            record("rust dis -d", [str(rust / "llvm-dis-rust"), "-disable-output", str(rust_bc)])
        return times, errors, input_bytes, commands

    record("rust as", [str(rust / "llvm-as-rust"), "-o", str(rust_bc), str(source)])
    record("rust as -nv", [str(rust / "llvm-as-rust"), "-disable-verify", "-o", os.devnull, str(source)])
    if "rust as" not in errors:
        record("rust dis", [str(rust / "llvm-dis-rust"), "-o", os.devnull, str(rust_bc)])
        record("rust dis -d", [str(rust / "llvm-dis-rust"), "-disable-output", str(rust_bc)])
    if args.cxx_bin and not rust_only:
        record("C++ as", [str(args.cxx_bin / "llvm-as"), "-o", str(cxx_bc), str(source)])
        if "C++ as" not in errors:
            record("C++ dis", [str(args.cxx_bin / "llvm-dis"), "-o", os.devnull, str(cxx_bc)])
            record("rust dis (C++)", [str(rust / "llvm-dis-rust"), "-o", os.devnull, str(cxx_bc)])
    return times, errors, input_bytes, commands


def positive_int(text: str) -> int:
    """An argparse type: a count of at least one, so a check measures."""
    value = int(text)
    if value < 1:
        raise argparse.ArgumentTypeError(f"must be at least 1, not {value}")
    return value


def shard(text: str) -> tuple[int, int]:
    """An argparse type: `K/N`, the K-th of N parts."""
    try:
        part, parts = map(int, text.split("/"))
    except ValueError:
        raise argparse.ArgumentTypeError(f"must be K/N, not {text}") from None
    if not 1 <= part <= parts:
        raise argparse.ArgumentTypeError(f"there is no part {part} of {parts}")
    return part, parts


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--rust-bin", type=Path, required=True, help="directory with llvm-as-rust and llvm-dis-rust")
    parser.add_argument("--cxx-bin", type=Path, help="directory with C++ llvm-as and llvm-dis, for comparison")
    parser.add_argument("--out", type=Path, default=Path("build/scale"), help="where the generated inputs go")
    parser.add_argument("--shape", action="append", default=[], help="only this shape (repeatable)")
    parser.add_argument(
        "--shard", type=shard, default=(1, 1), metavar="K/N", help="only the K-th of N parts of the shapes"
    )
    parser.add_argument("--runs", type=positive_int, default=3, help="runs per tool and size, best taken")
    parser.add_argument("--timeout", type=float, default=120.0, help="seconds per run")
    parser.add_argument(
        "--max-growth",
        type=float,
        default=8.0,
        help="time per input byte: 8 allows none (default), 10 allows 25%%",
    )
    parser.add_argument(
        "--time-ceiling",
        type=float,
        default=1.5,
        help="over this many times the limit, time fails a tool whatever its instructions (default 1.5)",
    )
    parser.add_argument(
        "--larger-ceiling",
        type=float,
        default=2.5,
        help="the same from 8N to 64N, for a tool over the limit at 8N (default 2.5)",
    )
    parser.add_argument(
        "--min-ms",
        type=float,
        default=25.0,
        help="judge a tool faster than this at 8N by its instructions, not its time",
    )
    parser.add_argument(
        "-j",
        "--jobs",
        type=positive_int,
        default=len(os.sched_getaffinity(0)),
        help="instruction counts at once (default: every CPU); times are taken one by one",
    )
    parser.add_argument("--check", action="store_true", help="exit 1 on a failure or super-linear growth")
    parser.add_argument(
        "--valgrind",
        default=os.environ.get("VALGRIND", "valgrind"),
        help="valgrind, to count the instructions of a tool over the time limit",
    )
    parser.add_argument("--list", action="store_true", help="list the shapes and exit")
    args = parser.parse_args()
    unknown = [name for name in args.shape if name not in SHAPES]
    if unknown:
        parser.error(f"unknown shape(s): {', '.join(unknown)}; see --list")
    part, parts = args.shard
    names = [name for name in SHAPES if not args.shape or name in args.shape][part - 1 :: parts]
    if not names:
        parser.error(f"part {part} of {parts} has no shapes")
    if args.list:
        for name in names:
            base, _, rust_only, reader_only = SHAPES[name]
            note = "  (reader only)" if reader_only else "  (Rust only)" if rust_only else ""
            print(f"{name:28s} N={base}{note}")
        return 0
    args.out.mkdir(parents=True, exist_ok=True)

    problems = []
    fast: list[ToolRun] = []
    for name in names:
        base, generate, rust_only, reader_only = SHAPES[name]
        small, small_errors, small_bytes, small_commands = measure(
            args, name, base, generate, rust_only, reader_only, args.runs
        )
        large, large_errors, large_bytes, large_commands = measure(
            args, name, base * 8, generate, rust_only, reader_only, args.runs
        )

        def input_growth(key: str) -> float:
            small_size = small_bytes.get(key, 0)
            large_size = large_bytes.get(key, 0)
            return large_size / small_size if small_size and large_size else 1.0

        def grows(key: str, small_cost: float, large_cost: float, times: float = 1.0) -> bool:
            sizes = small_bytes[key], large_bytes[key]
            return over_limit((small_cost, large_cost), sizes, args.max_growth, times)

        def too_fast_growing() -> list[str]:
            flagged = []
            for key in small:
                small_time, large_time = small.get(key), large.get(key)
                small_size, large_size = small_bytes.get(key), large_bytes.get(key)
                if (
                    not key.startswith("rust")
                    or not small_time
                    or large_time is None
                    or large_time * 1000 < args.min_ms
                    or not small_size
                    or not large_size
                ):
                    continue
                if grows(key, small_time, large_time):
                    flagged.append(key)
            return flagged

        rust_failed = any(key.startswith("rust") for key in (*small_errors, *large_errors))
        if too_fast_growing() and not rust_failed:
            # Confirm on a second, longer measurement, which replaces the
            # first pair by pair: mixing the rounds (the best small time of
            # one, the best large time of the other) can make a linear tool
            # look super-linear.
            again_small, _, _, _ = measure(
                args, name, base, generate, rust_only, reader_only, args.runs * 3
            )
            again_large, _, _, _ = measure(
                args, name, base * 8, generate, rust_only, reader_only, args.runs * 3
            )
            for key in small:
                if again_small.get(key) is not None and again_large.get(key) is not None:
                    small[key], large[key] = again_small[key], again_large[key]

        def tool_run(key: str) -> ToolRun:
            commands = small_commands[key], large_commands[key]
            return ToolRun(name, key, commands, (small_bytes[key], large_bytes[key]))

        # Tools still over the time limit, but not far: their instruction
        # counts decide.
        counts: dict[str, tuple[int, int]] = {}
        uncounted: dict[str, str] = {}
        # What is wrong with those at 64N, and what was measured there.
        larger: dict[str, tuple[str | None, str]] = {}
        at_64n = None
        if not rust_failed:
            for key in too_fast_growing():
                if grows(key, small[key], large[key], args.time_ceiling):
                    continue
                small_count, small_error = instruction_count(
                    args.valgrind, *small_commands[key], timeout=args.timeout
                )
                large_count, large_error = instruction_count(
                    args.valgrind, *large_commands[key], timeout=args.timeout
                )
                if not small_count or not large_count:
                    uncounted[key] = small_error or large_error or "no instructions counted"
                    continue
                counts[key] = (small_count, large_count)
                if not grows(key, small_count, large_count):
                    at_64n = at_64n or measure(
                        args, name, base * 64, generate, rust_only, reader_only, 1
                    )
                    larger[key] = time_at_64n(args, tool_run(key), at_64n)
        cells = []
        flagged = []
        for key in small:
            error = small_errors.get(key) or large_errors.get(key)
            if error:
                cells.append(f"{key}: {error}")
                if key.startswith("rust"):
                    flagged.append(f"{key} failed: {error}")
                continue
            a, b = small.get(key), large.get(key)
            if a is None or b is None:
                # Not run at one size, because the input it reads failed.
                continue
            growth = b / a if a > 0 else float("inf")
            cell = f"{key} {a * 1000:.1f}->{b * 1000:.1f} ms ({growth:.1f}x)"
            if key in counts:
                ca, cb = counts[key]
                cell += f"; instructions {ca / 1e6:.1f}M->{cb / 1e6:.1f}M ({cb / ca:.2f}x)"
                if grows(key, ca, cb):
                    flagged.append(
                        f"{key} executes {cb / ca:.2f}x the instructions from N to 8N"
                        f" for {input_growth(key):.2f}x input"
                    )
                if key in larger:
                    problem, measured = larger[key]
                    cell += f"; {measured}"
                    if problem:
                        flagged.append(f"{key} {problem}")
            elif key in too_fast_growing():
                if key in uncounted:
                    cell += f"; instructions not counted ({uncounted[key]}): the time verdict stands"
                flagged.append(
                    f"{key} grows {growth:.0f}x from N to 8N for {input_growth(key):.2f}x input"
                )
            cells.append(cell)
        print(f"{name} [N={base}]" + ("  <<< " + "; ".join(flagged) if flagged else ""))
        for cell in cells:
            print(f"    {cell}")
        sys.stdout.flush()
        problems.extend(f"{name}: {flag}" for flag in flagged)
        if not rust_failed:
            fast.extend(
                tool_run(key)
                for key in small
                if key.startswith("rust") and key in large and large[key] * 1000 < args.min_ms
            )

    if fast:
        found = check_fast_runs(args, fast)
        print(
            f"\nrn_scale: {len(fast)} runs under {args.min_ms:g} ms judged by"
            f" their instructions, {len(found)} problem(s)"
        )
        problems.extend(found)

    in_parts = [
        name
        for name in names
        if name not in REJECTED and ends_with_metadata(SHAPES[name][1](SHAPES[name][0]))
    ]
    if in_parts and len(os.sched_getaffinity(0)) < 2:
        print("\nrn_scale: one CPU, so no shape was parsed in parts")
    elif in_parts:
        found = check_in_parts(args, in_parts)
        print(f"\nrn_scale: {len(in_parts)} shapes parsed in parts, {len(found)} problem(s)")
        problems.extend(found)

    if problems:
        print(f"\nrn_scale: {len(problems)} problem(s):")
        for problem in problems:
            print(f"  {problem}")
        return 1 if args.check else 0
    which = "every shape" if len(names) == len(SHAPES) else f"these {len(names)} of {len(SHAPES)} shapes"
    print(f"\nrn_scale: every Rust tool is linear on {which}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
