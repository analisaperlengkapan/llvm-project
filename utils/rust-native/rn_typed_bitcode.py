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
  legacy_struct_access  N named structs, each with one typed-pointer
                        declaration of llvm.preserve.struct.access.index
                        that returns i32*
  implicit_section_shared_list
                        N declarations sharing one function attribute list
                        of "implicit-section-name" and N string attributes
"""
import sys

# Block IDs, record codes and type codes from LLVMBitCodes.h.
MODULE_BLOCK, CONSTANTS_BLOCK, FUNCTION_BLOCK, TYPE_BLOCK_NEW = 8, 11, 12, 17
METADATA_BLOCK, METADATA_NODE, TYPE_METADATA, INST_CALL = 15, 3, 16, 34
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
INST_DECLAREBLOCKS, INST_CAST, INST_EXTRACTELT, INST_RET, INST_BR = 1, 3, 6, 10, 11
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
}
SHAPES = {
    "shared_vector_index": shared_vector_index,
    "shared_splat_elements": shared_splat_elements,
    "shared_zero_elements": shared_zero_elements,
    "shared_zero_dag": zero_dag,
    "legacy_struct_access": legacy_struct_access,
    "forward_vector_bitcasts": forward_vector_bitcasts,
    "chained_deferred_bitcasts": chained_deferred_bitcasts,
    "implicit_section_shared_list": implicit_section_shared_list,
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
