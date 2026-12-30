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
  old_constant_users
                    functions whose instructions have such constants as
                    operands: the new instructions are in the order in which
                    LLVM reads the operands, not in that of the text
  old_constant_edges
                    phis with such constants after indirectbr, catchret and
                    cleanupret
  old_constant_names
                    locals that have the names of the new instructions, and
                    phis that take a name each for a block on an edge
  old_inline_asm    calls of inline assembly in each of its old records
  old_constant_debug_value
                    #dbg_value records of such constants
  old_constant_repeated_edge
                    two phis in the target of both edges of a branch, one of
                    them with such a constant (divergence D-0056)
  old_constant_debug_value_and_phi
                    a #dbg_value record of such a constant on the branch to a
                    block with a phi (divergence D-0057)
  old_constant_cycle, old_constant_in_WRAPPER
                    a function that returns a constant which holds itself, or
                    `no_cfi`, `dso_local_equivalent`, `ptrauth` or an array of
                    another element type that holds one which LLVM reads as an
                    instruction (divergence D-0055)
  unusable_constant_CASE
                    a function with one instruction that cannot have the
                    constant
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
  initializers_and_constants_blocks
                        N variables, each with an initializer in a constants
                        block of its own
"""
import sys

# Block IDs, record codes and type codes from LLVMBitCodes.h.
MODULE_BLOCK, CONSTANTS_BLOCK, FUNCTION_BLOCK, TYPE_BLOCK_NEW = 8, 11, 12, 17
METADATA_BLOCK, METADATA_NODE, TYPE_METADATA, INST_CALL = 15, 3, 16, 34
METADATA_STRING_OLD, METADATA_VALUE, METADATA_NAME, METADATA_NAMED_NODE = 1, 2, 4, 10
METADATA_BASIC_TYPE, METADATA_FILE = 15, 16
METADATA_SUBROUTINE_TYPE, METADATA_COMPILE_UNIT, METADATA_SUBPROGRAM = 19, 20, 21
METADATA_GLOBAL_VAR, METADATA_IMPORTED_ENTITY = 27, 31
METADATA_LOCATION, METADATA_LOCAL_VAR, METADATA_EXPRESSION = 7, 28, 29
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
CAST_INTTOPTR, ICMP_SLT = 10, 40
INST_BINOP, BINOP_ADD = 2, 0
INST_DECLAREBLOCKS, INST_CAST, INST_EXTRACTELT, INST_RET, INST_BR = 1, 3, 6, 10, 11
INST_SWITCH = 12
INST_PHI, INST_LOAD, INST_STOREATOMIC, INST_GEP = 16, 20, 42, 43
INST_VSELECT, INST_INDIRECTBR, INST_STORE, INST_FREEZE = 29, 31, 44, 58
INST_INVOKE, INST_LANDINGPAD, INST_CLEANUPRET, INST_CATCHRET = 13, 47, 48, 49
INST_CATCHPAD, INST_CLEANUPPAD, INST_CATCHSWITCH = 50, 51, 52
INST_OPERAND_BUNDLE, INST_DEBUG_RECORD_VALUE_SIMPLE = 55, 64
OPERAND_BUNDLE_TAGS_BLOCK, METADATA_KIND_BLOCK, METADATA_ATTACHMENT = 21, 22, 16
CST_BLOCKADDRESS, CST_NO_CFI, TYPE_TOKEN = 21, 29, 22
CST_DSO_LOCAL_EQUIVALENT, CST_PTRAUTH = 27, 33
CST_INLINEASM_OLD, CST_INLINEASM_OLD3 = 18, 28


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


# Types of `users_module`, which has those of CONSTANT_TYPES, too.
USER_TYPES = CONSTANT_TYPES | {
    "token": (TYPE_TOKEN, []),
    "{ ptr, i32 }": (TYPE_STRUCT_ANON, [0, "ptr", "i32"]),
    "void ()": (TYPE_FUNCTION, [0, "void"]),
    "void (i32)": (TYPE_FUNCTION, [0, "void", "i32"]),
    "void (i1)": (TYPE_FUNCTION, [0, "void", "i1"]),
    "i32 ()": (TYPE_FUNCTION, [0, "i32"]),
    "i32 (...)": (TYPE_FUNCTION, [1, "i32"]),
}

# i32 1 and 2, constants of them that LLVM reads as instructions, and a token.
USED_CONSTANTS = [
    ("one", "i32", CST_INTEGER, [2]),
    ("two", "i32", CST_INTEGER, [4]),
    ("mul", "i32", CST_CE_BINOP, [BINOP_MUL, "one", "two"]),
    ("or", "i32", CST_CE_BINOP, [BINOP_OR, "one", "two"]),
    ("xor", "i32", CST_CE_BINOP, [BINOP_XOR, "one", "two"]),
    ("pointer", "ptr", CST_CE_CAST, [CAST_INTTOPTR, "i32", "mul"]),
    ("less", "i1", CST_CE_CMP, ["i32", "one", "two", ICMP_SLT]),
    ("none", "token", CST_NULL, []),
]


def users_module(functions, constants=(), before=None, personality=False) -> bytes:
    """@0, a variable of i8, the `functions`, then `declare i32 @f(...)` and
    USED_CONSTANTS with `constants`. A function is (type, names of the
    parameters, number of blocks, instructions, blocks after them), and an
    instruction (name, code, operands), with None as the name of one without a
    result. A name in the operands is a relative value ID; the tags "type",
    "signed" and "value" stand for a type, a signed relative value ID, and an
    absolute one. `before` writes blocks before the functions."""
    type_names = list(USER_TYPES)
    constants = [*USED_CONSTANTS, *constants]
    declared = 1 + len(functions)
    values = {"@0": 0, "f": declared}
    values |= {f"@{1 + k}": 1 + k for k in range(len(functions))}
    first_constant = declared + 1
    values |= {name: first_constant + k for k, (name, *_) in enumerate(constants)}

    def absolute(op, values):
        if isinstance(op, str):
            return values[op] if op in values else type_names.index(op)
        return op

    def body(w):
        w.types([(code, [type_names.index(op) if isinstance(op, str) else op for op in ops])
                 for code, ops in USER_TYPES.values()])
        w.record(MODULE_GLOBALVAR, [type_names.index("i8"), 2, 0, 0, 0, 0])
        for ty, *_ in functions:
            # [type, cc, isproto, ..., personality] as in `define`
            tail = [0] * 6 + [values["f"] + 1] if personality else []
            w.record(MODULE_FUNCTION, [type_names.index(ty), 0, 0, 0, 0, 0, 0, 0, *tail])
        w.record(MODULE_FUNCTION, [type_names.index("i32 (...)"), 0, 1, 0, 0, 0, 0, 0])
        w.enter(CONSTANTS_BLOCK, 3)
        for _, ty, code, ops in constants:
            w.record(CST_SETTYPE, [type_names.index(ty)])
            w.record(code, [absolute(op, values) for op in ops])
        w.end()
        if before is not None:
            before(w, values)
        for _, parameters, blocks, instructions, after in functions:
            local = dict(values)
            next_value = first_constant + len(constants)
            for name in parameters:
                local[name] = next_value
                next_value += 1
            w.enter(FUNCTION_BLOCK, 4)
            w.record(INST_DECLAREBLOCKS, [blocks])
            for name, code, ops in instructions:
                record = []
                for op in ops:
                    tag, op = op if isinstance(op, tuple) else ("relative", op)
                    if isinstance(op, int):
                        record.append(op)
                    elif tag == "type":
                        record.append(type_names.index(op))
                    elif tag == "value":
                        record.append(local[op])
                    elif tag == "signed":
                        record.append((next_value - local[op]) << 1)
                    else:
                        record.append(next_value - local[op])
                w.record(code, record)
                if name is not None:
                    local[name] = next_value
                    next_value += 1
            if after is not None:
                after(w, local)
            w.end()

    return module(body)


def phi(*incoming):
    """The operands of a phi of i32: (value, block)..."""
    return [("type", "i32"), *(op for value, block in incoming for op in (("signed", value), block))]


INVOKE = [0, 1 << 13, 1, 2, ("type", "i32 (...)"), "f"]  # to label 1, unwind label 2
RETURN = (None, INST_RET, [])


def old_constant_users() -> bytes:
    def tags(w, values):
        w.enter(OPERAND_BUNDLE_TAGS_BLOCK, 3)
        w.record(1, list(b"deopt"))
        w.end()

    return users_module([
        ("void ()", [], 1, [(None, INST_STORE, ["pointer", "or", 0, 0]), RETURN], None),
        ("i32 ()", [], 1, [("r", INST_VSELECT, ["mul", "or", "less"]), (None, INST_RET, ["r"])], None),
        ("void ()", [], 1, [
            (None, INST_OPERAND_BUNDLE, [0, "mul", "or"]),
            ("r", INST_CALL, [0, CALL_EXPLICIT_TYPE, ("type", "i32 (...)"), "f", "xor"]),
            RETURN,
        ], None),
    ], before=tags)


def old_constant_edges() -> bytes:
    unwind = ("i", INST_INVOKE, INVOKE)
    return users_module([
        # indirectbr ptr %target, [label 1, label 2]
        ("void ()", [], 3, [
            (None, INST_INDIRECTBR, [("type", "ptr"), "target", 1, 2]),
            ("p", INST_PHI, phi(("mul", 0))), RETURN,
            ("q", INST_PHI, phi(("or", 0))), RETURN,
        ], None),
        # 2: catchswitch within none [label 3]; 3: catchret to label 1
        ("void ()", [], 4, [
            unwind,
            ("p", INST_PHI, phi(("one", 0), ("mul", 3))), RETURN,
            ("s", INST_CATCHSWITCH, ["none", 1, 3]),
            ("c", INST_CATCHPAD, ["s", 0]), (None, INST_CATCHRET, ["c", 1]),
        ], None),
        # 2: cleanupret unwind label 3
        ("void ()", [], 4, [
            unwind, RETURN,
            ("c", INST_CLEANUPPAD, ["none", 0]), (None, INST_CLEANUPRET, ["c", 3]),
            ("p", INST_PHI, phi(("mul", 2))),
            ("d", INST_CLEANUPPAD, ["none", 0]), (None, INST_CLEANUPRET, ["d"]),
        ], None),
    ], constants=[("target", "ptr", CST_BLOCKADDRESS, ["ptr", "@1", 1])], personality=True)


def old_constant_names() -> bytes:
    def symbols(w, local):
        w.enter(VALUE_SYMTAB_BLOCK, 3)
        for name, symbol in (("a", b"constexpr"), ("x", b"constexpr1"), ("y", b"y")):
            w.record(VST_ENTRY, [local[name], *symbol])
        w.end()

    return users_module([
        ("void (i32)", ["a"], 1, [
            ("x", INST_FREEZE, ["mul"]), ("y", INST_FREEZE, ["or"]), RETURN,
        ], symbols),
        # The second phi has a block for its edge, which nothing is put into.
        ("void ()", [], 2, [
            (None, INST_BR, [1]),
            ("p", INST_PHI, phi(("mul", 0))), ("q", INST_PHI, phi(("one", 0))),
            ("r", INST_FREEZE, ["or"]), RETURN,
        ], None),
        ("void ()", [], 3, [
            (None, INST_BR, [1]),
            ("p", INST_PHI, phi(("mul", 0))), (None, INST_BR, [2]),
            ("q", INST_PHI, phi(("one", 1))), ("r", INST_FREEZE, ["or"]), RETURN,
        ], None),
        # A loop: the new block is the last one that branches to the phi.
        ("void ()", [], 2, [
            (None, INST_BR, [1]),
            ("p", INST_PHI, phi(("mul", 0), ("one", 1))), (None, INST_BR, [1]),
        ], None),
    ])


def debug_value(value):
    # [DILocation, DILocalVariable, DIExpression, value]
    return (None, INST_DEBUG_RECORD_VALUE_SIMPLE, [13, 11, 12, value])


def debug_values_module(blocks, instructions) -> bytes:
    def metadata(w, values):
        w.enter(METADATA_KIND_BLOCK, 3)
        w.record(6, [0, *b"dbg"])
        w.end()
        w.enter(METADATA_BLOCK, 3)
        i32 = list(USER_TYPES).index("i32")
        w.record(METADATA_STRING_OLD, list(b"x"))  # ID 0; operands are IDs + 1
        w.record(METADATA_VALUE, [i32, values["three"]])
        w.record(METADATA_STRING_OLD, list(b"Debug Info Version"))
        w.record(METADATA_VALUE, [i32, values["two"]])
        w.record(METADATA_NODE, [4, 3, 2])  # 4
        w.record(METADATA_FILE, [0, 1, 1])  # 5
        w.record(METADATA_NODE, [0])  # 6
        w.record(METADATA_SUBROUTINE_TYPE, [0, 0, 7])  # 7
        w.record(METADATA_COMPILE_UNIT, [1, 12, 6, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0])  # 8
        w.record(METADATA_SUBPROGRAM, [7, 6, 1, 0, 6, 1, 8, 1, 0, 8, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0])  # 9
        w.record(METADATA_BASIC_TYPE, [0, 0x24, 1, 32, 0, 5])  # 10
        w.record(METADATA_LOCAL_VAR, [2, 10, 1, 6, 1, 11, 0, 0, 0, 0])  # 11
        w.record(METADATA_EXPRESSION, [6])  # 12
        w.record(METADATA_LOCATION, [0, 1, 1, 9, 0, 0])  # 13
        for name, node in ((b"llvm.module.flags", 4), (b"llvm.dbg.cu", 8)):
            w.record(METADATA_NAME, list(name))
            w.record(METADATA_NAMED_NODE, [node])
        w.end()

    def subprogram(w, local):
        w.enter(METADATA_ATTACHMENT, 3)
        w.record(11, [0, 9])
        w.end()

    return users_module([("void ()", [], blocks, instructions, subprogram)], constants=[
        ("three", "i32", CST_INTEGER, [6]),
        ("vector", "2 x i32", CST_AGGREGATE, ["mul", "one"]),
    ], before=metadata)


def old_constant_debug_value() -> bytes:
    return debug_values_module(2, [
        ("x", INST_FREEZE, ["or"]), debug_value("mul"), debug_value("one"),
        ("y", INST_FREEZE, ["xor"]), debug_value("vector"),
        # The records of a terminator, read when the next block is the current one.
        (None, INST_BR, [1]), debug_value("one"), debug_value("mul"), debug_value("one"),
        RETURN,
    ])


def old_constant_debug_value_and_phi() -> bytes:
    return debug_values_module(2, [
        (None, INST_BR, [1]), debug_value("mul"),
        ("p", INST_PHI, phi(("one", 0))), RETURN,
    ])


def old_constant_repeated_edge() -> bytes:
    return users_module([
        ("void (i1)", ["c"], 2, [
            (None, INST_BR, [1, 1, "c"]),
            ("p", INST_PHI, phi(("one", 0), ("one", 0))),
            ("q", INST_PHI, phi(("mul", 0), ("mul", 0))),
            RETURN,
        ], None),
    ])


def old_constant_cycle() -> bytes:
    return constants_module([
        ("one", "i32", CST_INTEGER, [2]),
        ("cycle", "i32", CST_CE_BINOP, [BINOP_XOR, "cycle", "one"]),
    ], returned=["cycle"])


WRAPPERS = {
    "no_cfi": ("ptr", CST_NO_CFI, ["ptr", "pointer"]),
    "dso_local_equivalent": ("ptr", CST_DSO_LOCAL_EQUIVALENT, ["ptr", "pointer"]),
    "ptrauth": ("ptr", CST_PTRAUTH, ["pointer", "one", "wide", "null"]),
    "wrong_array": ("[2 x i32]", CST_AGGREGATE, ["pointer", "one"]),
}


def old_constant_in(wrapper) -> bytes:
    return constants_module([
        ("one", "i32", CST_INTEGER, [2]),
        ("wide", "i64", CST_INTEGER, [2]),
        ("null", "ptr", CST_NULL, []),
        ("mul", "i32", CST_CE_BINOP, [BINOP_MUL, "one", "one"]),
        ("pointer", "ptr", CST_CE_CAST, [CAST_INTTOPTR, "i32", "mul"]),
        ("wrapper", *WRAPPERS[wrapper]),
    ], returned=["wrapper"])


def old_inline_asm() -> bytes:
    def string(text):
        return [len(text), *text]

    calls = [
        # [flags: 1 side effect, 2 align stack, 4 Intel dialect, 8 unwind; two strings]
        (CST_INLINEASM_OLD, 1), (CST_INLINEASM_OLD, 2), (CST_INLINEASM_OLD, 4),
        (CST_INLINEASM_OLD2, 1), (CST_INLINEASM_OLD2, 7),
        (CST_INLINEASM_OLD3, 1), (CST_INLINEASM_OLD3, 15),
    ]

    def body(w):
        w.types([
            (TYPE_VOID, []),  # 0 void
            (TYPE_FUNCTION, [0, 0]),  # 1 void ()
            (TYPE_POINTER, [1, 0]),  # 2 void ()*
        ])
        define(w, 2)
        w.enter(CONSTANTS_BLOCK, 3)
        w.record(CST_SETTYPE, [2])
        for code, flags in calls:
            w.record(code, [flags, *string(b"nop"), *string(b"")])
        w.end()
        w.enter(FUNCTION_BLOCK, 3)
        w.record(INST_DECLAREBLOCKS, [1])
        for k in range(len(calls)):
            w.record(INST_CALL, [0, CALL_EXPLICIT_TYPE, 1, len(calls) - k])
        w.record(INST_RET, [])
        w.end()

    return module(body)


UNUSABLE_CONSTANTS = {
    "switch_case": (3, [
        (None, INST_SWITCH, [("type", "i32"), "one", 1, ("value", "mul"), 2]), RETURN, RETURN,
    ]),
    "landingpad": (3, [
        ("i", INST_INVOKE, INVOKE), RETURN,
        ("l", INST_LANDINGPAD, [("type", "{ ptr, i32 }"), 0, 1, 0, "pointer"]), RETURN,
    ]),
    "cleanuppad": (3, [
        ("i", INST_INVOKE, INVOKE), RETURN,
        ("c", INST_CLEANUPPAD, ["none", 1, "mul"]), (None, INST_CLEANUPRET, ["c"]),
    ]),
    "catchpad": (4, [
        ("i", INST_INVOKE, INVOKE), RETURN,
        ("s", INST_CATCHSWITCH, ["none", 1, 3]),
        ("c", INST_CATCHPAD, ["s", 1, "mul"]), (None, INST_CATCHRET, ["c", 1]),
    ]),
}


def unusable_constant(case) -> bytes:
    blocks, instructions = UNUSABLE_CONSTANTS[case]
    return users_module([("void ()", [], blocks, instructions, None)], personality=True)


def initializers_and_constants_blocks(n) -> bytes:
    """N variables of i32, each with an initializer in a constants block of its
    own. The first block has a `mul`, too, without which no initializer needs a
    check."""
    def body(w):
        w.types([(TYPE_INTEGER, [32])])
        for k in range(n):
            w.record(MODULE_GLOBALVAR, [0, 2, n + k + 1 + (k > 0), 0, 0, 0])
        for k in range(n):
            w.enter(CONSTANTS_BLOCK, 3)
            w.record(CST_SETTYPE, [0])
            w.record(CST_INTEGER, [k << 1])
            if k == 0:
                w.record(CST_CE_BINOP, [BINOP_MUL, n, n])
            w.end()

    return module(body)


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
    "old_constant_users": old_constant_users,
    "old_constant_edges": old_constant_edges,
    "old_constant_names": old_constant_names,
    "old_constant_debug_value": old_constant_debug_value,
    "old_constant_repeated_edge": old_constant_repeated_edge,
    "old_constant_cycle": old_constant_cycle,
    "old_constant_debug_value_and_phi": old_constant_debug_value_and_phi,
    **{
        f"old_constant_in_{wrapper}": (lambda wrapper=wrapper: old_constant_in(wrapper))
        for wrapper in WRAPPERS
    },
    "old_inline_asm": old_inline_asm,
    **{
        f"unusable_constant_{case}": (lambda case=case: unusable_constant(case))
        for case in UNUSABLE_CONSTANTS
    },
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
    "initializers_and_constants_blocks": initializers_and_constants_blocks,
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
