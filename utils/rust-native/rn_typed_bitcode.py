#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Writes typed-pointer bitcode, which LLVM 18 and later can no longer
produce: LLVM 3.x records that take a value's type from a pointer, and
modules that share one constant between many users, as `llvm-as` never
writes them for these shapes.

usage: rn_typed_bitcode.py OUT VARIANT [N]

Fixtures (llvm-rs/crates/bitcode/tests/fixtures/typed_pointer_<VARIANT>.bc,
whose `.ll` files are `llvm-dis` output from the C++ oracle):
  store             an atomic store of a forward value through a loaded i32*
  load              an old-form load through a loaded i32*
  vector_gep_zero, vector_gep_data, vector_gep_splat
                    an old-form load through a lane of a GEP over a vector of
                    pointers to { i32, i64 }, whose struct index is a vector:
                    zeroinitializer (field 0, i32), a data vector
                    <i32 1, i32 1> or an integer splat of 1 (field 1, i64)
  zero_dag          a global of 64 nested [2 x ...] arrays of zero, each
                    level one constant used twice by the next
  metadata_fwd_ref_block
                    a metadata block whose only node refers to !1, which
                    no record defines
  metadata_fwd_ref_call, metadata_fwd_ref_call_then_block
                    a call that passes metadata !5 before any record
                    defines it, then a ret, or a metadata block and a ret
  inline_asm_elementtype
                    calls to inline asm with indirect operands: of
                    void (i32*, i8*) with an explicit type, of
                    void (i8*, i32*) with the callee's (one opaque type),
                    and "=r,*m", whose output takes no argument
  phi_repeat_unresolved
                    a phi with two entries from one predecessor: the first
                    takes i32 10, the repeat names value 1003, which no
                    record defines (C++ reads only the first)
  x86_intrcc_two_pointers
                    an x86_intrcc declaration of void (i32*, i32*): only the
                    first parameter becomes byval(i32)
  x86_intrcc_int_arg
                    an x86_intrcc declaration of void (i32), which C++
                    rejects: its first parameter has no element type
  implicit_section  three version 1 declarations sharing an attribute list
                    with "implicit-section-name"="sec", which C++ turns into
                    their section in every module version
  old_global_variables
                    version 0 DIGlobalVariables of a global @g and of i32 7,
                    in a compile unit's list
  old_global_variables_null
                    the same list with null elements, on which C++ asserts
  shared_unit_lists two compile units that share the list of an old subprogram
                    without a unit, and a list of imports local to it
  forward_struct_in_signature
                    %a = type { void (%a*)* } with types numbered as LLVM 3.x
                    did: %a* comes three types before %a
  removed_constexprs_in_order
                    `or` constant expressions in two phis that share an edge
                    and in the instructions before and after them
  old_constants     functions that each return one constant which LLVM reads as
                    instructions, as poison or folded, a node of one, and
                    constants without a user that would be errors
  old_constant_in_initializer, short_vector_in_initializer
                    a global whose initializer holds a `mul` constant
                    expression, or has one element for two lanes
In every pointer variant the lowest pointer slot of the type table is an
unrelated i64*, so a reader that takes the element type from the opaque
pointer type instead of the pointer's own type ID reads i64.

Scaling shapes (rn_scale.py), N given:
  shared_vector_index   N GEPs share one N-lane struct index vector
  shared_splat_elements a global [N x <N x i32>] of one shared splat vector
  shared_zero_elements  a global [N x [N x i32]] of one shared zero array
  shared_zero_dag       a global of N nested [2 x ...] arrays of zero, each
                        level one constant used twice by the next
  forward_vector_bitcasts N bitcasts of one <N x i32> of all-ones whose last
                        element is a constant defined after the bitcasts
  chained_deferred_bitcasts N bitcasts, each of the next, the last of an
                        i32 -1 defined after them
  insertelement_extracts
                        N extracts of one lane from a chain of N
                        insertelements that set another
  legacy_struct_access  N named structs, each with one typed-pointer
                        declaration of llvm.preserve.struct.access.index
                        that returns i32*
  implicit_section_shared_list
                        N declarations sharing one function attribute list
                        of "implicit-section-name" and N string attributes
  removed_constexpr_per_function
                        N functions, each returning its own `or` constant
                        expression, which LLVM 15 and later expand
  switch_phi_constexprs a switch with N targets, each with a phi of an `or`
                        constant expression
  phi_removed_constexprs
                        a phi of N `or` constant expressions, one per edge
  nested_removed_constexprs
                        a function that returns an array of N `mul` constant
                        expressions, each an operand of the next
"""
import sys

# Block IDs, record codes and type codes from LLVMBitCodes.h.
MODULE_BLOCK, CONSTANTS_BLOCK, FUNCTION_BLOCK, TYPE_BLOCK_NEW = 8, 11, 12, 17
METADATA_BLOCK, METADATA_NODE, TYPE_METADATA, INST_CALL = 15, 3, 16, 34
METADATA_STRING_OLD, METADATA_VALUE, METADATA_NAME, METADATA_NAMED_NODE = 1, 2, 4, 10
METADATA_BASIC_TYPE, METADATA_FILE = 15, 16
METADATA_SUBROUTINE_TYPE, METADATA_COMPILE_UNIT, METADATA_SUBPROGRAM = 19, 20, 21
METADATA_GLOBAL_VAR, METADATA_IMPORTED_ENTITY = 27, 31
MODULE_VERSION, MODULE_GLOBALVAR, MODULE_FUNCTION = 1, 7, 8
TYPE_NUMENTRY, TYPE_VOID, TYPE_INTEGER, TYPE_POINTER = 1, 2, 7, 8
TYPE_ARRAY, TYPE_VECTOR, TYPE_STRUCT_ANON, TYPE_FUNCTION = 11, 12, 18, 21
TYPE_STRUCT_NAME, TYPE_STRUCT_NAMED = 19, 20
PARAMATTR_BLOCK, PARAMATTR_GROUP_BLOCK, PARAMATTR_ENTRY, PARAMATTR_GRP_ENTRY = 9, 10, 2, 3
ATTR_STRING_VALUE, FUNCTION_INDEX = 4, 0xFFFFFFFF
VALUE_SYMTAB_BLOCK, VST_ENTRY = 14, 1
CST_SETTYPE, CST_NULL, CST_INTEGER, CST_AGGREGATE, CST_DATA = 1, 2, 4, 7, 22
CST_INLINEASM_OLD2, CALL_EXPLICIT_TYPE = 23, 1 << 15
CST_CE_CAST, CAST_BITCAST, TYPE_FLOAT = 11, 11, 3
CST_CE_BINOP, BINOP_OR, CAST_PTRTOINT = 10, 11, 9
CST_CE_EXTRACTELT, CST_CE_INSERTELT, CST_POISON = 14, 15, 26
CST_FLOAT, CST_CE_GEP, CST_CE_INBOUNDS_GEP, CST_CE_CMP = 6, 32, 20, 17
BINOP_MUL, BINOP_XOR, TYPE_OPAQUE_POINTER = 2, 12, 25
INST_BINOP, BINOP_ADD = 2, 0
INST_DECLAREBLOCKS, INST_CAST, INST_EXTRACTELT, INST_RET, INST_BR = 1, 3, 6, 10, 11
INST_SWITCH = 12
INST_PHI, INST_LOAD, INST_STOREATOMIC, INST_GEP = 16, 20, 42, 43


class Writer:
    def __init__(self):
        self.width = 2
        self.stack = []
        self.out = bytearray()
        self.cur = 0
        self.nbits = 0

    def emit(self, value, width):
        for i in range(width):
            if (value >> i) & 1:
                self.cur |= 1 << self.nbits
            self.nbits += 1
            if self.nbits == 32:
                self.out += self.cur.to_bytes(4, "little")
                self.cur = 0
                self.nbits = 0

    def vbr(self, value, width):
        hi = 1 << (width - 1)
        while value >= hi:
            self.emit((value & (hi - 1)) | hi, width)
            value >>= width - 1
        self.emit(value, width)

    def align32(self):
        if self.nbits:
            self.emit(0, 32 - self.nbits)

    def enter(self, block_id, width):
        self.emit(1, self.width)
        self.vbr(block_id, 8)
        self.vbr(width, 4)
        self.align32()
        pos = len(self.out)
        self.emit(0, 32)
        self.stack.append((self.width, pos))
        self.width = width

    def end(self):
        self.emit(0, self.width)
        self.align32()
        old, pos = self.stack.pop()
        words = (len(self.out) - pos - 4) // 4
        self.out[pos:pos + 4] = words.to_bytes(4, "little")
        self.width = old

    def record(self, code, ops):
        self.emit(3, self.width)
        self.vbr(code, 6)
        self.vbr(len(ops), 6)
        for op in ops:
            self.vbr(op, 6)

    def types(self, types):
        self.enter(TYPE_BLOCK_NEW, 4)
        self.record(TYPE_NUMENTRY, [len(types)])
        for code, ops in types:
            self.record(code, ops)
        self.end()


def module(body) -> bytes:
    """A version 1 module (relative value IDs) whose blocks `body` writes."""
    w = Writer()
    for byte in b"BC\xc0\xde":
        w.emit(byte, 8)
    w.enter(MODULE_BLOCK, 3)
    w.record(MODULE_VERSION, [1])
    body(w)
    w.end()
    w.align32()
    return bytes(w.out)


def define(w, fn_ptr_type):
    # FUNCTION: [type, cc, isproto, linkage, paramattr, align, section, visibility]
    w.record(MODULE_FUNCTION, [fn_ptr_type, 0, 0, 0, 0, 0, 0, 0])


def pointer_fixture(variant) -> bytes:
    def body(w):
        w.types([
            (TYPE_INTEGER, [32]),  # 0 i32
            (TYPE_INTEGER, [64]),  # 1 i64
            (TYPE_POINTER, [1, 0]),  # 2 i64*   (the lowest pointer slot)
            (TYPE_POINTER, [0, 0]),  # 3 i32*
            (TYPE_POINTER, [3, 0]),  # 4 i32**
            (TYPE_VOID, []),  # 5 void
            (TYPE_FUNCTION, [0, 5, 2, 4]),  # 6 void (i64*, i32**)
            (TYPE_POINTER, [6, 0]),  # 7 void (i64*, i32**)*
        ])
        define(w, 7)
        w.enter(FUNCTION_BLOCK, 4)  # @0 = 0, %a = 1 (i64*), %pp = 2 (i32**)
        w.record(INST_DECLAREBLOCKS, [3])
        # entry: %q = load i32** %pp (value 3, an i32*); br bb2
        w.record(INST_LOAD, [1, 3, 0])
        w.record(INST_BR, [2])
        if variant == "store":
            # bb1: store atomic i32 %v, i32* %q seq_cst, %v (value 4) defined later
            w.record(INST_STOREATOMIC, [1, 0, 3, 0, 6, 1])
            w.record(INST_RET, [])
            # bb2: %v = ptrtoint i64* %a to i32; br bb1
            w.record(INST_CAST, [3, 0, 9])
            w.record(INST_BR, [1])
        else:
            # bb1: ret void
            w.record(INST_RET, [])
            # bb2: %v = load i32* %q; br bb1
            w.record(INST_LOAD, [1, 3, 0])
            w.record(INST_BR, [1])
        w.end()

    return module(body)


# The struct index of each vector_gep variant: a constant record.
VECTOR_INDEX = {
    "vector_gep_zero": (CST_NULL, []),
    "vector_gep_data": (CST_DATA, [1, 1]),
    "vector_gep_splat": (CST_INTEGER, [2]),  # 1 as a signed VBR: a splat
}


def gep_types(w, lanes):
    w.types([
        (TYPE_INTEGER, [32]),  # 0 i32
        (TYPE_INTEGER, [64]),  # 1 i64
        (TYPE_POINTER, [1, 0]),  # 2 i64*   (the lowest pointer slot)
        (TYPE_POINTER, [0, 0]),  # 3 i32*
        (TYPE_STRUCT_ANON, [0, 0, 1]),  # 4 { i32, i64 }
        (TYPE_POINTER, [4, 0]),  # 5 { i32, i64 }*
        (TYPE_VECTOR, [lanes, 5]),  # 6 <lanes x { i32, i64 }*>
        (TYPE_VECTOR, [lanes, 0]),  # 7 <lanes x i32>
        (TYPE_VOID, []),  # 8 void
        (TYPE_FUNCTION, [0, 8, 6]),  # 9 void (<lanes x { i32, i64 }*>)
        (TYPE_POINTER, [9, 0]),  # 10 a pointer to it
    ])
    define(w, 10)


def gep_constants(w, index):
    w.enter(CONSTANTS_BLOCK, 4)
    w.record(CST_SETTYPE, [7])  # <lanes x i32>
    w.record(*index)  # the struct index (value 2)
    w.record(CST_SETTYPE, [0])  # i32
    w.record(CST_NULL, [])  # i32 0 (value 3)
    w.end()


def vector_gep(index) -> bytes:
    def body(w):
        gep_types(w, 2)
        w.enter(FUNCTION_BLOCK, 4)  # @0 = 0, %v = 1
        w.record(INST_DECLAREBLOCKS, [1])
        gep_constants(w, index)
        # %4 = getelementptr { i32, i64 }, %v, i32 0, <2 x i32> index
        w.record(INST_GEP, [0, 4, 3, 1, 2])
        # %5 = extractelement %4, i32 0
        w.record(INST_EXTRACTELT, [1, 2])
        # %6 = load i32* %5, or i64*
        w.record(INST_LOAD, [1, 3, 0])
        w.record(INST_RET, [])
        w.end()

    return module(body)


def shared_vector_index(n) -> bytes:
    def body(w):
        gep_types(w, n)
        w.enter(FUNCTION_BLOCK, 4)  # @0 = 0, %v = 1
        w.record(INST_DECLAREBLOCKS, [1])
        gep_constants(w, (CST_DATA, [1] * n))
        # %(4+k) = getelementptr { i32, i64 }, %v, i32 0, <n x i32> <1, ...>
        for k in range(n):
            w.record(INST_GEP, [0, 4, 3 + k, 1 + k, 2 + k])
        w.record(INST_RET, [])
        w.end()

    return module(body)


def global_of(w, types, constants):
    """`@0 = global` the last of `constants`, of the last of `types`.

    Each constant is (type index, record code, operands); an aggregate's
    operands are absolute value IDs, and value k + 1 is constant k.
    """
    pointer = len(types)
    w.types(types + [(TYPE_POINTER, [pointer - 1, 0])])
    # GLOBALVAR: [pointer type, isconst, initid + 1, linkage, align, section]
    w.record(MODULE_GLOBALVAR, [pointer, 0, len(constants) + 1, 0, 0, 0])
    w.enter(CONSTANTS_BLOCK, 4)
    for ty, code, ops in constants:
        w.record(CST_SETTYPE, [ty])
        w.record(code, ops)
    w.end()


def shared_splat_elements(n) -> bytes:
    types = [(TYPE_INTEGER, [32]), (TYPE_VECTOR, [n, 0]), (TYPE_ARRAY, [n, 1])]
    constants = [(1, CST_DATA, [1] * n), (2, CST_AGGREGATE, [1] * n)]
    return module(lambda w: global_of(w, types, constants))


def shared_zero_elements(n) -> bytes:
    types = [(TYPE_INTEGER, [32]), (TYPE_ARRAY, [n, 0]), (TYPE_ARRAY, [n, 1])]
    constants = [(1, CST_DATA, [0] * n), (2, CST_AGGREGATE, [1] * n)]
    return module(lambda w: global_of(w, types, constants))


def zero_dag(depth=64) -> bytes:
    types = [(TYPE_INTEGER, [32])] + [(TYPE_ARRAY, [2, k]) for k in range(depth)]
    constants = [(0, CST_NULL, [])] + [(k + 1, CST_AGGREGATE, [k + 1, k + 1]) for k in range(depth)]
    return module(lambda w: global_of(w, types, constants))


def shared_zero_dag(n) -> bytes:
    return zero_dag(n)


def metadata_fixture(variant) -> bytes:
    def body(w):
        if variant == "metadata_fwd_ref_block":
            w.enter(METADATA_BLOCK, 3)
            w.record(METADATA_NODE, [2])  # !0 = !{!1}: operands are one-based
            w.end()
            return
        w.types([
            (TYPE_VOID, []),  # 0 void
            (TYPE_FUNCTION, [0, 0]),  # 1 void ()
            (TYPE_POINTER, [1, 0]),  # 2 void ()*
            (TYPE_METADATA, []),  # 3 metadata
            (TYPE_FUNCTION, [0, 0, 3]),  # 4 void (metadata)
            (TYPE_POINTER, [4, 0]),  # 5 void (metadata)*
        ])
        define(w, 2)  # @0, the body below
        w.record(MODULE_FUNCTION, [5, 0, 1, 0, 0, 0, 0, 0])  # @1, a declaration
        w.enter(FUNCTION_BLOCK, 4)  # the first instruction is value 2
        w.record(INST_DECLAREBLOCKS, [1])
        # CALL: [paramattrs, cc, callee, args], IDs relative to 2: @1 and !5
        w.record(INST_CALL, [0, 0, 1, (2 - 5) & 0xFFFFFFFF])
        if variant == "metadata_fwd_ref_call_then_block":
            w.enter(METADATA_BLOCK, 3)
            w.end()
        w.record(INST_RET, [])
        w.end()

    return module(body)


def inline_asm_elementtype() -> bytes:
    def asm(w, constraints):
        # INLINEASM_OLD2: [flags, asm size, asm..., constraint size, constraints...]
        w.record(CST_INLINEASM_OLD2, [1, 0, len(constraints)] + list(constraints))

    def body(w):
        w.types([
            (TYPE_INTEGER, [32]),  # 0 i32
            (TYPE_INTEGER, [64]),  # 1 i64
            (TYPE_POINTER, [1, 0]),  # 2 i64*   (the lowest pointer slot)
            (TYPE_POINTER, [0, 0]),  # 3 i32*
            (TYPE_INTEGER, [8]),  # 4 i8
            (TYPE_POINTER, [4, 0]),  # 5 i8*
            (TYPE_VOID, []),  # 6 void
            (TYPE_FUNCTION, [0, 6, 3, 5]),  # 7 void (i32*, i8*)
            (TYPE_FUNCTION, [0, 6, 5, 3]),  # 8 void (i8*, i32*)
            (TYPE_POINTER, [7, 0]),  # 9 void (i32*, i8*)*
            (TYPE_POINTER, [8, 0]),  # 10 void (i8*, i32*)*
            (TYPE_FUNCTION, [0, 0, 3]),  # 11 i32 (i32*)
            (TYPE_POINTER, [11, 0]),  # 12 i32 (i32*)*
        ])
        define(w, 9)  # @0 = @f(i32* %a, i8* %b)
        w.enter(CONSTANTS_BLOCK, 4)
        w.record(CST_SETTYPE, [9])
        asm(w, b"=*m,=*m")  # 1: asm of void (i32*, i8*)
        w.record(CST_SETTYPE, [10])
        asm(w, b"=*m,=*m")  # 2: asm of void (i8*, i32*)
        w.record(CST_SETTYPE, [12])
        asm(w, b"=r,*m")  # 3: asm of i32 (i32*)
        w.end()
        w.enter(FUNCTION_BLOCK, 4)  # %a = 4, %b = 5; IDs below relative to 6
        w.record(INST_DECLAREBLOCKS, [1])
        # CALL: [paramattrs, cc, fnty, callee, args]: call 1 (%a, %b)
        w.record(INST_CALL, [0, CALL_EXPLICIT_TYPE, 7, 5, 2, 1])
        # CALL: [paramattrs, cc, callee, args]: call 2 (%b, %a)
        w.record(INST_CALL, [0, 0, 4, 1, 2])
        # CALL: call 3 (%a)
        w.record(INST_CALL, [0, CALL_EXPLICIT_TYPE, 11, 3, 2])
        w.record(INST_RET, [])
        w.end()

    return module(body)


def phi_repeat_unresolved() -> bytes:
    def body(w):
        w.types([
            (TYPE_INTEGER, [32]),  # 0 i32
            (TYPE_INTEGER, [1]),  # 1 i1
            (TYPE_FUNCTION, [0, 0, 1]),  # 2 i32 (i1)
            (TYPE_POINTER, [2, 0]),  # 3 i32 (i1)*
        ])
        define(w, 3)  # @0 = @f(i1 %c)
        w.enter(CONSTANTS_BLOCK, 4)
        w.record(CST_SETTYPE, [0])
        w.record(CST_INTEGER, [10 << 1])  # 1: i32 10 (sign-rotated)
        w.end()
        w.enter(FUNCTION_BLOCK, 4)  # %c = 2; the first instruction is value 3
        w.record(INST_DECLAREBLOCKS, [2])
        w.record(INST_BR, [1, 1, 3 - 2])  # br i1 %c, label %1, label %1
        # PHI: [ty, val0, bb0, val1, bb1], values relative and sign-rotated:
        # 3 - 2 is value 1 (i32 10); -1000 is value 1003.
        w.record(INST_PHI, [0, 2 << 1, 0, (1000 << 1) | 1, 0])
        w.record(INST_RET, [4 - 3])  # ret i32 the phi
        w.end()

    return module(body)


def forward_vector_bitcasts(n) -> bytes:
    """@0 = global i32 -1, and in the module constants block: c0 = i32 -1,
    c1 = <n x i32> <c0, ..., c0, late>, n bitcasts of c1 to <n x float>, and
    late = i32 -1 after them. Each bitcast asks whether c1 is all ones while
    `late` is not filled yet: the answer is provisional, and must not cost a
    walk of c1 per bitcast."""
    def body(w):
        # 0 i32, 1 <n x i32>, 2 float, 3 <n x float>, 4 i32*
        w.types([
            (TYPE_INTEGER, [32]),
            (TYPE_VECTOR, [n, 0]),
            (TYPE_FLOAT, []),
            (TYPE_VECTOR, [n, 2]),
            (TYPE_POINTER, [0, 0]),
        ])
        late = n + 3  # value IDs: @0 = 0, then constant k is k + 1
        # GLOBALVAR: [pointer type, isconst, initid + 1, linkage, align, section]
        w.record(MODULE_GLOBALVAR, [4, 0, late + 1, 0, 0, 0])
        w.enter(CONSTANTS_BLOCK, 4)
        w.record(CST_SETTYPE, [0])
        w.record(CST_INTEGER, [3])  # -1, as a signed VBR
        w.record(CST_SETTYPE, [1])
        w.record(CST_AGGREGATE, [1] * (n - 1) + [late])
        w.record(CST_SETTYPE, [3])
        for _ in range(n):
            w.record(CST_CE_CAST, [CAST_BITCAST, 1, 2])
        w.record(CST_SETTYPE, [0])
        w.record(CST_INTEGER, [3])
        w.end()

    return module(body)


def chained_deferred_bitcasts(n) -> bytes:
    """@0 = global <2 x i16> c0, and in the module constants block: n
    bitcasts where ck casts c(k+1), alternating <2 x i16> and <4 x i8>, the
    last casting `late` = i32 -1 defined after them. Every bitcast waits on
    the one after it, and each must still fold to all ones when the block
    ends, without a walk of the chain per bitcast."""
    def body(w):
        # 0 i32, 1 i16, 2 i8, 3 <2 x i16>, 4 <4 x i8>, 5 <2 x i16>*
        w.types([
            (TYPE_INTEGER, [32]),
            (TYPE_INTEGER, [16]),
            (TYPE_INTEGER, [8]),
            (TYPE_VECTOR, [2, 1]),
            (TYPE_VECTOR, [4, 2]),
            (TYPE_POINTER, [3, 0]),
        ])
        # Value IDs: @0 = 0, then constant k is k + 1; late is constant n.
        w.record(MODULE_GLOBALVAR, [5, 0, 1 + 1, 0, 0, 0])
        w.enter(CONSTANTS_BLOCK, 4)
        for k in range(n):
            w.record(CST_SETTYPE, [3 if k % 2 == 0 else 4])
            last = k == n - 1
            source_ty = 0 if last else (4 if k % 2 == 0 else 3)
            w.record(CST_CE_CAST, [CAST_BITCAST, source_ty, k + 2])
        w.record(CST_SETTYPE, [0])
        w.record(CST_INTEGER, [3])  # -1, as a signed VBR
        w.end()

    return module(body)


def insertelement_extracts(n) -> bytes:
    """@0 = global [n x i32] of n extracts, each of lane 2 of one chain of n
    insertelements that set lane 1 of a scalable vector. The answer is the
    poison at its end, and the walk down the chain must happen once."""
    def body(w):
        # 0 i32, 1 i64, 2 <vscale x 4 x i32>, 3 [n x i32]
        w.types([
            (TYPE_INTEGER, [32]),
            (TYPE_INTEGER, [64]),
            (TYPE_VECTOR, [4, 0, 1]),
            (TYPE_ARRAY, [n, 0]),
        ])
        # Value IDs: @0 = 0, then constant k is k + 1.
        w.record(MODULE_GLOBALVAR, [3, 2, 5 + 2 * n + 1, 0, 0, 0])
        w.enter(CONSTANTS_BLOCK, 4)
        w.record(CST_SETTYPE, [1])
        w.record(CST_INTEGER, [2])  # 1: i64 1, as a signed VBR
        w.record(CST_INTEGER, [4])  # 2: i64 2
        w.record(CST_SETTYPE, [0])
        w.record(CST_INTEGER, [14])  # 3: i32 7
        w.record(CST_SETTYPE, [2])
        w.record(CST_POISON, [])  # 4
        for k in range(n):
            w.record(CST_CE_INSERTELT, [4 + k, 3, 1, 1])
        w.record(CST_SETTYPE, [0])
        for _ in range(n):
            w.record(CST_CE_EXTRACTELT, [2, 4 + n, 1, 2])
        w.record(CST_SETTYPE, [3])
        w.record(CST_AGGREGATE, [5 + n + k for k in range(n)])
        w.end()

    return module(body)


def legacy_struct_access(n) -> bytes:
    """N named structs %struct.sK = { i32 }, each with a declaration
    i32* @llvm.preserve.struct.access.index.p0i32.p0s_struct.sKs(
    %struct.sK*, i32, i32). Both pointer suffixes must be remangled away:
    the parameter's from the parameter's pointee, the result's from the
    result's."""
    def body(w):
        # Slots: 0 i32, 1 i32*, then per struct K at 2 + 4K: the struct,
        # its pointer, the function type and its pointer. A STRUCT_NAME
        # record names the next named struct and takes no slot.
        w.enter(TYPE_BLOCK_NEW, 4)
        w.record(TYPE_NUMENTRY, [2 + 4 * n])
        w.record(TYPE_INTEGER, [32])
        w.record(TYPE_POINTER, [0, 0])
        for k in range(n):
            struct = 2 + 4 * k
            w.record(TYPE_STRUCT_NAME, list(f"struct.s{k}".encode()))
            w.record(TYPE_STRUCT_NAMED, [0, 0])  # { i32 }
            w.record(TYPE_POINTER, [struct, 0])
            w.record(TYPE_FUNCTION, [0, 1, struct + 1, 0, 0])  # i32* (%struct.sK*, i32, i32)
            w.record(TYPE_POINTER, [struct + 2, 0])
        w.end()
        for k in range(n):
            # FUNCTION: [type, cc, isproto, linkage, paramattr, ...]
            w.record(MODULE_FUNCTION, [2 + 4 * k + 3, 0, 1, 0, 0, 0, 0, 0])
        w.enter(VALUE_SYMTAB_BLOCK, 4)
        for k in range(n):
            name = f"llvm.preserve.struct.access.index.p0i32.p0s_struct.s{k}s"
            w.record(VST_ENTRY, [k, *name.encode()])
        w.end()

    return module(body)


def implicit_section_shared_list(n) -> bytes:
    """N declarations void @fK() sharing one function attribute list:
    "implicit-section-name"="sec" and N string attributes "kJ"="vJ". The
    reader moves the section out of the list; it must do that once per
    list, not once per function. Text IR cannot carry the attribute: both
    parsers turn it into a section when they read it."""
    def string_attr(key, value):
        return [ATTR_STRING_VALUE, *key.encode(), 0, *value.encode(), 0]

    def body(w):
        group = [1, FUNCTION_INDEX, *string_attr("implicit-section-name", "sec")]
        for k in range(n):
            group += string_attr(f"k{k}", f"v{k}")
        w.enter(PARAMATTR_GROUP_BLOCK, 3)
        w.record(PARAMATTR_GRP_ENTRY, group)
        w.end()
        w.enter(PARAMATTR_BLOCK, 3)
        w.record(PARAMATTR_ENTRY, [1])
        w.end()
        # Slots: 0 void, 1 void (), 2 void ()*.
        w.types([(TYPE_VOID, []), (TYPE_FUNCTION, [0, 0]), (TYPE_POINTER, [1, 0])])
        for _ in range(n):
            # FUNCTION: [type, cc, isproto, linkage, paramattr, ...]
            w.record(MODULE_FUNCTION, [2, 0, 1, 0, 1, 0, 0, 0])
        w.enter(VALUE_SYMTAB_BLOCK, 4)
        for k in range(n):
            w.record(VST_ENTRY, [k, *f"f{k}".encode()])
        w.end()

    return module(body)


def removed_constexprs(w, first, count, address):
    """The constants i32 1 to `count`, with value IDs from `first` on, then `or`
    of `address` and each of these."""
    w.enter(CONSTANTS_BLOCK, 4)
    w.record(CST_SETTYPE, [0])
    for value in range(1, count + 1):
        w.record(CST_INTEGER, [value << 1])  # sign-rotated
    for index in range(count):
        w.record(CST_CE_BINOP, [BINOP_OR, address, first + index])
    w.end()


def foo_and_functions(w, count, params):
    """`@foo = global i32 0` is value 0, then come `count` functions that return
    an i32. Returns the value ID of `ptrtoint (@foo to i32)`, the last one."""
    w.types([
        (TYPE_INTEGER, [32]),  # 0 i32
        (TYPE_POINTER, [0, 0]),  # 1 i32*
        (TYPE_FUNCTION, [0, 0] + [0] * params),  # 2 i32 (i32 ...)
        (TYPE_POINTER, [2, 0]),  # 3 a pointer to it
    ])
    w.record(MODULE_GLOBALVAR, [1, 0, count + 2, 0, 0, 0])
    for _ in range(count):
        define(w, 3)
    w.enter(CONSTANTS_BLOCK, 4)
    w.record(CST_SETTYPE, [0])
    w.record(CST_NULL, [])  # i32 0
    w.record(CST_CE_CAST, [CAST_PTRTOINT, 1, 0])
    w.end()
    return count + 2


def removed_constexpr_per_function(n) -> bytes:
    def body(w):
        address = foo_and_functions(w, n, 0)
        for _ in range(n):
            w.enter(FUNCTION_BLOCK, 4)
            w.record(INST_DECLAREBLOCKS, [1])
            removed_constexprs(w, address + 1, 1, address)
            w.record(INST_RET, [1])
            w.end()

    return module(body)


def switch_phi_constexprs(n) -> bytes:
    def body(w):
        address = foo_and_functions(w, 1, 1)
        argument, first = address + 1, address + 2
        w.enter(FUNCTION_BLOCK, 4)
        w.record(INST_DECLAREBLOCKS, [n + 1])
        removed_constexprs(w, first, n, address)
        next_value = first + 2 * n
        # SWITCH: [type, condition, default block, (case value, block)...]
        cases = [part for k in range(1, n) for part in (first + k - 1, k + 1)]
        w.record(INST_SWITCH, [0, next_value - argument, 1] + cases)
        for _ in range(n):
            # The phi and its constant expression have the same distance in each.
            w.record(INST_PHI, [0, n << 1, 0])
            w.record(INST_RET, [1])
        w.end()

    return module(body)


def phi_removed_constexprs(n) -> bytes:
    def body(w):
        address = foo_and_functions(w, 1, 1)
        zero, argument, first = address - 1, address + 1, address + 2
        w.enter(FUNCTION_BLOCK, 4)
        w.record(INST_DECLAREBLOCKS, [n + 2])
        removed_constexprs(w, first, n, address)
        phi = first + 2 * n
        # Case k goes to block k + 1, which goes to the last one.
        cases = [part for k in range(n) for part in (first + k - 1 if k else zero, k + 1)]
        w.record(INST_SWITCH, [0, phi - argument, n + 1] + cases)
        for _ in range(n):
            w.record(INST_BR, [n + 1])
        edges = [part for k in range(n) for part in ((phi - (first + n + k)) << 1, k + 1)]
        w.record(INST_PHI, [0, (phi - zero) << 1, 0] + edges)
        w.record(INST_RET, [1])
        w.end()

    return module(body)


def removed_constexprs_in_order() -> bytes:
    def body(w):
        address = foo_and_functions(w, 1, 1)
        argument, first = address + 1, address + 2
        w.enter(FUNCTION_BLOCK, 4)
        w.record(INST_DECLAREBLOCKS, [2])
        removed_constexprs(w, first, 6, address)
        start = first + 12  # the first instruction
        expr = [first + 6 + k for k in range(6)]
        # %a = add %x, expr 0; switch i32 %x, label %1 [ i32 1, label %1 ]
        w.record(INST_BINOP, [start - argument, start - expr[0], BINOP_ADD])
        w.record(INST_SWITCH, [0, start + 1 - argument, 1, first, 1])
        # Two phis of one constant expression each, for both edges.
        for phi, value in ((start + 1, expr[1]), (start + 2, expr[2])):
            w.record(INST_PHI, [0, (phi - value) << 1, 0, (phi - value) << 1, 0])
        # %b = add of the first phi and expr 3; %c = add expr 4, expr 5
        w.record(INST_BINOP, [2, start + 3 - expr[3], BINOP_ADD])
        w.record(INST_BINOP, [start + 4 - expr[4], start + 4 - expr[5], BINOP_ADD])
        w.record(INST_RET, [1])
        w.end()

    return module(body)


# Types of `constants_module` by name: (code, operands), where a name in the
# operands stands for its number.
CONSTANT_TYPES = {
    "void": (TYPE_VOID, []),
    "metadata": (TYPE_METADATA, []),
    "i1": (TYPE_INTEGER, [1]),
    "i8": (TYPE_INTEGER, [8]),
    "i32": (TYPE_INTEGER, [32]),
    "i64": (TYPE_INTEGER, [64]),
    "float": (TYPE_FLOAT, []),
    "ptr": (TYPE_OPAQUE_POINTER, [0]),
    "2 x i32": (TYPE_VECTOR, [2, "i32"]),
    "2 x i64": (TYPE_VECTOR, [2, "i64"]),
    "2 x float": (TYPE_VECTOR, [2, "float"]),
    "2 x ptr": (TYPE_VECTOR, [2, "ptr"]),
    "vscale x 2 x i64": (TYPE_VECTOR, [2, "i64", 1]),
    "[2 x i32]": (TYPE_ARRAY, [2, "i32"]),
    "{ i32, ptr }": (TYPE_STRUCT_ANON, [0, "i32", "ptr"]),
}


def constants_module(constants, returned=(), initializer=None, node=None, local=(), array=2) -> bytes:
    """@0, a variable of i8, then one function for each constant in `returned`,
    or a variable with `initializer`. Constants are (name, type, code, operands):
    a name in the operands stands for that constant or type, or for @0. The
    last function has the constants in `local` for itself and returns the last
    of them. Metadata !0 is a node of the constant `node`. The type
    [`array` x i32] is there, too."""
    constant_types = CONSTANT_TYPES | {f"[{array} x i32]": (TYPE_ARRAY, [array, "i32"])}
    names = list(constant_types)
    type_of = {name: ty for name, ty, _, _ in [*constants, *local]}
    types = [(code, [names.index(op) if isinstance(op, str) else op for op in ops])
             for code, ops in constant_types.values()]
    returned = [*returned, *([local[-1][0]] if local else [])]
    first_function_type = len(types)
    types += [(TYPE_FUNCTION, [0, names.index(type_of[name])]) for name in returned]
    values = {"@0": 0}
    first = 1 + len(returned) + (initializer is not None)
    values |= {constant[0]: first + k for k, constant in enumerate([*constants, *local])}

    def write_constants(w, constants):
        w.enter(CONSTANTS_BLOCK, 3)
        for _, ty, code, ops in constants:
            w.record(CST_SETTYPE, [names.index(ty)])
            w.record(code, [values[op] if op in values else names.index(op) if isinstance(op, str) else op
                            for op in ops])
        w.end()

    def body(w):
        w.types(types)
        # GLOBALVAR: [type, isconst | explicit type << 1, initid, linkage, align, section]
        w.record(MODULE_GLOBALVAR, [names.index("i8"), 2, 0, 0, 0, 0])
        if initializer is not None:
            w.record(MODULE_GLOBALVAR, [names.index(type_of[initializer]), 2, values[initializer] + 1, 0, 0, 0])
        for k in range(len(returned)):
            define(w, first_function_type + k)
        write_constants(w, constants)
        if node is not None:
            w.enter(METADATA_BLOCK, 3)
            w.record(METADATA_VALUE, [names.index(type_of[node]), values[node]])
            w.record(METADATA_NODE, [1])
            w.record(METADATA_NAME, list(b"n"))
            w.record(METADATA_NAMED_NODE, [1])
            w.end()
        for k, name in enumerate(returned):
            w.enter(FUNCTION_BLOCK, 3)
            w.record(INST_DECLAREBLOCKS, [1])
            next_value = first + len(constants)
            if local and k == len(returned) - 1:
                write_constants(w, local)
                next_value += len(local)
            w.record(INST_RET, [next_value - values[name]])
            w.end()

    return module(body)


def old_constants() -> bytes:
    constants = [
        ("one", "i32", CST_INTEGER, [2]),
        ("two", "i32", CST_INTEGER, [4]),
        ("one wide", "i64", CST_INTEGER, [2]),
        ("2^32", "i64", CST_INTEGER, [2 << 32]),
        ("1.0", "float", CST_FLOAT, [0x3F800000]),
        # mul nsw i32 1, 2, defined after its users
        ("vector", "2 x i32", CST_AGGREGATE, ["mul", "sum"]),
        ("struct", "{ i32, ptr }", CST_AGGREGATE, ["mul", "@0"]),
        ("array", "[2 x i32]", CST_AGGREGATE, ["one", "mul"]),
        ("sum", "i32", CST_CE_BINOP, [BINOP_ADD, "mul", "one"]),
        ("mul", "i32", CST_CE_BINOP, [BINOP_MUL, "one", "two", 2]),
        # `or` never had flags in a constant expression.
        ("or", "i32", CST_CE_BINOP, [BINOP_OR, "one", "two", 1]),
        ("floats", "2 x float", CST_AGGREGATE, ["1.0", "1.0"]),
        ("fadd", "2 x float", CST_CE_BINOP, [BINOP_ADD, "floats", "floats"]),
        # A cast that does not exist is poison, and an offset of poison none.
        ("poison", "i64", CST_CE_CAST, [40, "i64", "one wide"]),
        ("pointers", "2 x ptr", CST_AGGREGATE, ["@0", "@0"]),
        ("no offset", "2 x ptr", CST_CE_GEP, ["i8", 0, "2 x ptr", "pointers", "i64", "poison"]),
        ("inbounds", "2 x ptr", CST_CE_INBOUNDS_GEP, ["i8", "2 x ptr", "pointers", "i64", "one wide"]),
        ("scalable", "2 x ptr", CST_CE_GEP,
         ["vscale x 2 x i64", 0, "2 x ptr", "pointers", "i64", "one wide"]),
        ("zeros", "vscale x 2 x i64", CST_NULL, []),
        ("lane", "i64", CST_CE_EXTRACTELT, ["vscale x 2 x i64", "zeros", "i64", "2^32"]),
        # Without a user, these are no errors.
        ("cycle", "i32", CST_CE_BINOP, [BINOP_XOR, "cycle", "one"]),
        ("short", "2 x i32", CST_AGGREGATE, ["one"]),
    ]
    predicates = [(f"fcmp {k}", "i1", CST_CE_CMP, ["float", "1.0", "1.0", k]) for k in range(16)]
    returned = ["vector", "struct", "array", "or", "fadd", "no offset", "inbounds", "scalable", "lane"]
    returned += [name for name, *_ in predicates]
    # insertelement (<2 x i32> <i32 0, i32 0>, i32 0, i32 2)
    local = [
        ("data", "2 x i32", CST_DATA, [0, 0]),
        ("zero", "i32", CST_NULL, []),
        ("inserted", "2 x i32", CST_CE_INSERTELT, ["data", "zero", "i32", "two"]),
    ]
    return constants_module([*constants, *predicates], returned, node="mul", local=local)


def nested_removed_constexprs(n) -> bytes:
    constants = [("0", "i32", CST_INTEGER, [2])]
    constants += [(str(k), "i32", CST_CE_BINOP, [BINOP_MUL, str(k - 1), "0"]) for k in range(1, n + 1)]
    constants += [("array", f"[{n} x i32]", CST_AGGREGATE, [str(k) for k in range(1, n + 1)])]
    return constants_module(constants, ["array"], array=n)


def old_constant_in_initializer() -> bytes:
    return constants_module([
        ("one", "i32", CST_INTEGER, [2]),
        ("mul", "i32", CST_CE_BINOP, [BINOP_MUL, "one", "one"]),
        ("array", "[2 x i32]", CST_AGGREGATE, ["one", "mul"]),
    ], initializer="array")


def short_vector_in_initializer() -> bytes:
    return constants_module([
        ("one", "i32", CST_INTEGER, [2]),
        ("vector", "2 x i32", CST_AGGREGATE, ["one"]),
    ], initializer="vector")


def x86_intrcc_declaration(param) -> bytes:
    """declare x86_intrcc void @f(PARAM...), PARAM i32* or i32."""
    def body(w):
        # Slots: 0 void, 1 i32, 2 i32*, 3 the function type, 4 its pointer.
        params = [2, 2] if param == "pointers" else [1]
        w.types([
            (TYPE_VOID, []),
            (TYPE_INTEGER, [32]),
            (TYPE_POINTER, [1, 0]),
            (TYPE_FUNCTION, [0, 0, *params]),
            (TYPE_POINTER, [3, 0]),
        ])
        # FUNCTION: [type, cc, isproto, linkage, paramattr, ...]; 83 is x86_intrcc.
        w.record(MODULE_FUNCTION, [4, 83, 1, 0, 0, 0, 0, 0])
        w.enter(VALUE_SYMTAB_BLOCK, 4)
        w.record(VST_ENTRY, [0, *b"f"])
        w.end()

    return module(body)


def old_global_variables(elements) -> bytes:
    """A list of global variables of a compile unit; element 5 is "a", which
    describes @g, 6 is "b", the constant 7, and 0 is null. The reader puts each variable
    into a DIGlobalVariableExpression and must keep its place in the list."""
    def body(w):
        w.types([(TYPE_INTEGER, [32]), (TYPE_POINTER, [0, 0])])
        w.record(MODULE_GLOBALVAR, [1, 0, 2, 0, 0, 0])  # initialized with value 1
        w.enter(CONSTANTS_BLOCK, 4)
        w.record(CST_SETTYPE, [0])
        for value in (7, 2, 3):  # values 1 to 3
            w.record(CST_INTEGER, [value << 1])
        w.end()
        w.enter(METADATA_BLOCK, 3)
        w.record(METADATA_VALUE, [1, 0])  # !0, @g
        w.record(METADATA_VALUE, [0, 1])  # !1, i32 7
        w.record(METADATA_STRING_OLD, list(b"a"))  # !2
        w.record(METADATA_STRING_OLD, list(b"b"))  # !3
        # [distinct, scope, name, linkage name, file, line, type, local,
        # definition, value, declaration]; references are the number plus 1.
        w.record(METADATA_GLOBAL_VAR, [1, 0, 3, 0, 0, 0, 14, 0, 1, 1, 0])  # !4
        w.record(METADATA_GLOBAL_VAR, [1, 0, 4, 0, 0, 0, 14, 0, 1, 2, 0])  # !5
        w.record(METADATA_NODE, elements)  # !6
        w.record(METADATA_FILE, [0, 3, 4])  # !7
        w.record(METADATA_COMPILE_UNIT, [1, 12, 8, 0, 0, 0, 0, 0, 1, 0, 0, 0, 7, 0])  # !8
        w.record(METADATA_NAME, list(b"llvm.dbg.cu"))
        w.record(METADATA_NAMED_NODE, [8])
        w.record(METADATA_VALUE, [0, 2])  # !9
        w.record(METADATA_STRING_OLD, list(b"Debug Info Version"))  # !10
        w.record(METADATA_VALUE, [0, 3])  # !11
        w.record(METADATA_NODE, [10, 11, 12])  # !12
        w.record(METADATA_BASIC_TYPE, [0, 0x24, 3, 32, 0, 5])  # !13, a DW_ATE_signed
        w.record(METADATA_NAME, list(b"llvm.module.flags"))
        w.record(METADATA_NAMED_NODE, [12])
        w.end()
        w.enter(VALUE_SYMTAB_BLOCK, 4)
        w.record(VST_ENTRY, [0, *b"g"])
        w.end()

    return module(body)


def shared_unit_lists() -> bytes:
    """Two compile units with the same lists of subprograms and of imports.
    The last unit gets the subprogram, and the import, which is local to it,
    leaves both units' lists for its retained nodes, once per unit."""
    def body(w):
        w.types([(TYPE_INTEGER, [32])])
        w.enter(CONSTANTS_BLOCK, 4)
        w.record(CST_SETTYPE, [0])
        w.record(CST_INTEGER, [2 << 1])
        w.record(CST_INTEGER, [3 << 1])
        w.end()
        w.enter(METADATA_BLOCK, 3)
        w.record(METADATA_STRING_OLD, list(b"f"))  # !0
        w.record(METADATA_STRING_OLD, list(b"Debug Info Version"))  # !1
        w.record(METADATA_VALUE, [0, 0])  # !2
        w.record(METADATA_VALUE, [0, 1])  # !3
        w.record(METADATA_NODE, [3, 2, 4])  # !4
        w.record(METADATA_FILE, [0, 1, 1])  # !5
        w.record(METADATA_NODE, [0])  # !6
        w.record(METADATA_SUBROUTINE_TYPE, [0, 0, 7])  # !7
        # [distinct, scope, name, linkage name, file, line, type, local,
        # definition, scope line, ...]; no unit.
        w.record(METADATA_SUBPROGRAM, [1, 6, 1, 0, 6, 1, 8, 0, 1, 1] + [0] * 9)  # !8
        w.record(METADATA_NODE, [9])  # !9
        # [distinct, tag, scope, entity, line, name, file]
        w.record(METADATA_IMPORTED_ENTITY, [1, 8, 9, 9, 1, 1, 6])  # !10
        w.record(METADATA_NODE, [11])  # !11
        for _ in range(2):  # !12 and !13
            w.record(METADATA_COMPILE_UNIT, [1, 12, 6, 0, 0, 0, 0, 0, 1, 0, 0, 10, 0, 12])
        for name, nodes in [
            (b"llvm.module.flags", [4]),
            (b"llvm.dbg.cu", [12, 13]),
            (b"subprogram", [8]),
            (b"list", [11]),
        ]:
            w.record(METADATA_NAME, list(name))
            w.record(METADATA_NAMED_NODE, nodes)
        w.end()

    return module(body)


def forward_struct_in_signature() -> bytes:
    def body(w):
        w.enter(TYPE_BLOCK_NEW, 4)
        w.record(TYPE_NUMENTRY, [6])
        w.record(TYPE_VOID, [])
        w.record(TYPE_POINTER, [4, 0])  # %a*
        w.record(TYPE_FUNCTION, [0, 0, 1])
        w.record(TYPE_POINTER, [2, 0])
        w.record(TYPE_STRUCT_NAME, list(b"a"))
        w.record(TYPE_STRUCT_NAMED, [0, 3])
        w.record(TYPE_POINTER, [4, 0])
        w.end()
        w.record(MODULE_GLOBALVAR, [5, 0, 0, 0, 0, 0])

    return module(body)


FIXTURES = {
    "store": lambda: pointer_fixture("store"),
    "load": lambda: pointer_fixture("load"),
    **{name: (lambda index=index: vector_gep(index)) for name, index in VECTOR_INDEX.items()},
    "zero_dag": zero_dag,
    **{
        name: (lambda name=name: metadata_fixture(name))
        for name in (
            "metadata_fwd_ref_block",
            "metadata_fwd_ref_call",
            "metadata_fwd_ref_call_then_block",
        )
    },
    "inline_asm_elementtype": inline_asm_elementtype,
    "phi_repeat_unresolved": phi_repeat_unresolved,
    "x86_intrcc_two_pointers": lambda: x86_intrcc_declaration("pointers"),
    "x86_intrcc_int_arg": lambda: x86_intrcc_declaration("int"),
    "implicit_section": lambda: implicit_section_shared_list(3),
    "shared_unit_lists": shared_unit_lists,
    "forward_struct_in_signature": forward_struct_in_signature,
    "removed_constexprs_in_order": removed_constexprs_in_order,
    "old_constants": old_constants,
    "old_constant_in_initializer": old_constant_in_initializer,
    "short_vector_in_initializer": short_vector_in_initializer,
    "old_global_variables": lambda: old_global_variables([5, 6, 5]),
    "old_global_variables_null": lambda: old_global_variables([0, 5, 0, 6, 5]),
}
SHAPES = {
    "shared_vector_index": shared_vector_index,
    "shared_splat_elements": shared_splat_elements,
    "shared_zero_elements": shared_zero_elements,
    "shared_zero_dag": zero_dag,
    "legacy_struct_access": legacy_struct_access,
    "forward_vector_bitcasts": forward_vector_bitcasts,
    "chained_deferred_bitcasts": chained_deferred_bitcasts,
    "insertelement_extracts": insertelement_extracts,
    "implicit_section_shared_list": implicit_section_shared_list,
    "removed_constexpr_per_function": removed_constexpr_per_function,
    "switch_phi_constexprs": switch_phi_constexprs,
    "phi_removed_constexprs": phi_removed_constexprs,
    "nested_removed_constexprs": nested_removed_constexprs,
}


def main():
    if len(sys.argv) == 3 and sys.argv[2] in FIXTURES:
        data = FIXTURES[sys.argv[2]]()
    elif len(sys.argv) == 4 and sys.argv[2] in SHAPES:
        data = SHAPES[sys.argv[2]](int(sys.argv[3]))
    else:
        sys.exit(__doc__)
    with open(sys.argv[1], "wb") as f:
        f.write(data)


if __name__ == "__main__":
    main()
