# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Scaling shapes (rn_scale.py) in bitcode that `llvm-as` does not write:
records of old LLVM versions, and blocks repeated or constants shared in ways
only a crafted file has. Each function takes N and returns the file."""
import rn_typed_bitcode as tb

MODULE_BLOCK, BLOCKINFO_BLOCK, VST_BLOCK = 8, 0, 14
SUMMARY_BLOCK, STRTAB_BLOCK, UNKNOWN_BLOCK = 20, 23, 99
TYPE_OPAQUE_POINTER, FUNC_SHUFFLEVECTOR = 25, 8
MD_STRING_OLD, MD_VALUE, MD_NODE, MD_NAME, MD_DISTINCT_NODE = 1, 2, 3, 4, 5
MD_NAMED_NODE, MD_DERIVED_TYPE, MD_COMPOSITE_TYPE, MD_COMPILE_UNIT = 10, 17, 18, 20
MD_SUBPROGRAM, MD_GLOBAL_VAR, MD_GLOBAL_VAR_EXPR = 21, 27, 37


def chars(text):
    return list(text.encode())


def module(body, strtab=b""):
    """A version 2 module: absolute names in `strtab`, relative value IDs."""
    w = tb.Writer()
    for byte in b"BC\xc0\xde":
        w.emit(byte, 8)
    w.enter(MODULE_BLOCK, 3)
    w.record(tb.MODULE_VERSION, [2])
    body(w)
    w.end()
    if strtab:
        w.enter(STRTAB_BLOCK, 3)
        # An abbreviation of the code 1 and a blob, and the one record.
        w.emit(2, w.width)
        w.vbr(2, 5)
        w.emit(1, 1)
        w.vbr(1, 8)
        w.emit(0, 1)
        w.emit(5, 3)
        w.emit(4, w.width)
        w.vbr(len(strtab), 6)
        w.align32()
        for byte in strtab:
            w.emit(byte, 8)
        w.align32()
        w.end()
    w.align32()
    return bytes(w.out)


def forward_struct_pointers(n):
    """N typed pointers, each to the named struct right after it: finding
    that struct must not start at the first type again."""
    def body(w):
        w.enter(tb.TYPE_BLOCK_NEW, 4)
        w.record(tb.TYPE_NUMENTRY, [1 + 2 * n])
        w.record(tb.TYPE_INTEGER, [32])
        for k in range(n):
            w.record(tb.TYPE_POINTER, [2 + 2 * k, 0])
            w.record(tb.TYPE_STRUCT_NAME, chars(f"s{k}"))
            w.record(tb.TYPE_STRUCT_NAMED, [0, 0])
        w.end()

    return tb.module(body)


def summary_blocks(n):
    """N named globals and N summary blocks without records."""
    def body(w):
        w.types([(tb.TYPE_INTEGER, [32]), (TYPE_OPAQUE_POINTER, [0])])
        for k in range(n):
            # GLOBALVAR: [strtab offset, size, type, explicit, no init, ...]
            w.record(tb.MODULE_GLOBALVAR, [8 * k, 8, 0, 2, 0, 0, 0, 0])
        for _ in range(n):
            w.enter(SUMMARY_BLOCK, 3)
            w.record(10, [8])  # FS_VERSION
            w.end()

    return module(body, b"".join(b"g%07d" % k for k in range(n)))


def old_global_variables(n):
    """N version 0 DIGlobalVariable records that attach to one global."""
    def body(w):
        w.types([(tb.TYPE_INTEGER, [32]), (TYPE_OPAQUE_POINTER, [0])])
        w.record(tb.MODULE_GLOBALVAR, [0, 0, 0, 2, 0, 0, 0, 0])
        w.enter(tb.METADATA_BLOCK, 3)
        w.record(MD_VALUE, [1, 0])
        for _ in range(n):
            w.record(MD_GLOBAL_VAR, [1, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0])
        w.end()

    return module(body)


def frame_pointer_strings(n):
    """One attribute group with N old frame pointer attributes, which all
    become the same new one."""
    def body(w):
        group = [1, tb.FUNCTION_INDEX]
        for k in range(n):
            name = chars("no-frame-pointer-elim-non-leaf")
            group += [tb.ATTR_STRING_VALUE, *name, 0, *chars(str(k)), 0]
        w.enter(tb.PARAMATTR_GROUP_BLOCK, 3)
        w.record(tb.PARAMATTR_GRP_ENTRY, group)
        w.end()

    return module(body)


def long_type_reference(n):
    """N derived types whose scope is one string of 8N characters, in a
    module that names a type by a string."""
    def body(w):
        w.enter(tb.METADATA_BLOCK, 3)
        w.record(MD_STRING_OLD, [120] * (8 * n))  # !0
        w.record(MD_STRING_OLD, chars("id"))  # !1
        fields = [0] * 16
        fields[1], fields[15] = 19, 2  # DW_TAG_structure_type, identifier: !1
        w.record(MD_COMPOSITE_TYPE, fields)
        for _ in range(n):
            fields = [0] * 12
            fields[1], fields[5] = 13, 1  # DW_TAG_member, scope: !0
            w.record(MD_DERIVED_TYPE, fields)
        w.end()

    return module(body)


def constant_symbol_names(n):
    """N globals and a module symbol table whose N entries name a constant."""
    def body(w):
        w.types([(tb.TYPE_INTEGER, [32]), (tb.TYPE_POINTER, [0, 0])])
        for _ in range(n):
            w.record(tb.MODULE_GLOBALVAR, [1, 0, n + 1, 0, 0, 0])
        w.enter(tb.CONSTANTS_BLOCK, 4)
        w.record(tb.CST_SETTYPE, [0])
        w.record(tb.CST_INTEGER, [2])
        w.end()
        w.enter(VST_BLOCK, 4)
        for k in range(n):
            w.record(tb.VST_ENTRY, [n, *chars(f"c{k}")])
        w.end()

    return tb.module(body)


def _compile_units(w, first, count, globals_list, subprograms=0):
    """`count` units with the same lists, the first of them node `first`."""
    fields = [1, 12, 0, 0, 0, 0, 0, 0, 1, 0, 0, subprograms, globals_list, 0]
    for _ in range(count):
        w.record(MD_COMPILE_UNIT, fields)
    w.record(MD_NAME, chars("llvm.dbg.cu"))
    w.record(MD_NAMED_NODE, list(range(first, first + count)))


def units_that_share_lists(n):
    """N compile units with one list of N old global variables and one of N
    subprograms without a unit."""
    def body(w):
        w.enter(tb.METADATA_BLOCK, 3)
        for _ in range(n):
            w.record(MD_GLOBAL_VAR, [1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0])
        w.record(MD_NODE, list(range(1, n + 1)))
        for _ in range(n):
            w.record(MD_SUBPROGRAM, [1, 0, 0, 0, 0, 0, 0, 0, 1] + [0] * 10)
        w.record(MD_NODE, list(range(n + 2, 2 * n + 2)))
        _compile_units(w, 2 * n + 2, n, n + 1, 2 * n + 2)
        w.end()

    return tb.module(body)


def nested_variable_expressions(n):
    """N expressions, each around the next, whose first one the globals of a
    compile unit name N times."""
    def body(w):
        w.enter(tb.METADATA_BLOCK, 3)
        for k in range(n):
            w.record(MD_GLOBAL_VAR_EXPR, [1, k + 2 if k + 1 < n else 0, 0])
        w.record(MD_NODE, [1] * n)
        _compile_units(w, n + 1, 1, n + 1)
        w.end()

    return tb.module(body)


def shared_block_abbreviations(n):
    """N abbreviations in BLOCKINFO and N blocks that use its list, each with
    an abbreviation of its own."""
    def abbreviation(w):
        # The code 1 and a fixed(8) operand.
        w.emit(2, w.width)
        w.vbr(2, 5)
        w.emit(1, 1)
        w.vbr(1, 8)
        w.emit(0, 1)
        w.emit(1, 3)
        w.vbr(8, 5)

    def body(w):
        w.enter(BLOCKINFO_BLOCK, 2)
        w.record(1, [UNKNOWN_BLOCK])
        for _ in range(n):
            abbreviation(w)
        w.end()
        for _ in range(n):
            w.enter(UNKNOWN_BLOCK, 2)
            abbreviation(w)
            w.end()

    return module(body)


def _start_zeros(w, aggregate_type):
    """Defines i32 0 as the next value, then starts `aggregate_type`."""
    w.record(tb.CST_SETTYPE, [0])
    w.record(tb.CST_NULL, [])
    w.record(tb.CST_SETTYPE, [aggregate_type])


def shared_zero_metadata(n):
    """N nodes that share one [N x i32] of zeros."""
    def body(w):
        w.types([
            (tb.TYPE_INTEGER, [32]),
            (tb.TYPE_ARRAY, [n, 0]),
            (tb.TYPE_POINTER, [1, 0]),
        ])
        w.enter(tb.CONSTANTS_BLOCK, 4)
        _start_zeros(w, 1)
        w.record(tb.CST_AGGREGATE, [0] * n)
        w.end()
        w.enter(tb.METADATA_BLOCK, 3)
        w.record(MD_VALUE, [1, 1])
        for _ in range(n):
            w.record(MD_DISTINCT_NODE, [1])
        w.record(MD_NAME, chars("named"))
        w.record(MD_NAMED_NODE, list(range(1, n + 1)))
        w.end()

    return tb.module(body)


def shared_zero_shuffle_mask(n):
    """N shuffles that share one <N x i32> mask of zeros."""
    def body(w):
        w.types([
            (tb.TYPE_INTEGER, [32]),
            (tb.TYPE_VECTOR, [n, 0]),
            (tb.TYPE_VECTOR, [1, 0]),
            (tb.TYPE_VOID, []),
            (tb.TYPE_FUNCTION, [0, 3, 2]),
            (tb.TYPE_POINTER, [4, 0]),
        ])
        tb.define(w, 5)
        w.enter(tb.CONSTANTS_BLOCK, 4)
        _start_zeros(w, 1)
        w.record(tb.CST_AGGREGATE, [1] * n)
        w.end()
        # Values: 0 the function, 1 the zero, 2 the mask, 3 the argument.
        w.enter(tb.FUNCTION_BLOCK, 4)
        w.record(tb.INST_DECLAREBLOCKS, [1])
        for k in range(n):
            w.record(FUNC_SHUFFLEVECTOR, [k + 1, k + 1, k + 2])
        w.record(tb.INST_RET, [])
        w.end()

    return tb.module(body)


def shared_long_attribute_names(n):
    """N calls that take turns at 64 lists of one parameter attribute, whose
    name has 2N bytes: a check may read a list once, not once per call. The
    text has the name at every call."""
    lists = 64

    def body(w):
        w.enter(tb.PARAMATTR_GROUP_BLOCK, 3)
        for k in range(lists):
            # [group, parameter 1, a string attribute without a value]
            name = f"{k:02}".ljust(2 * n, "k")
            w.record(tb.PARAMATTR_GRP_ENTRY, [k + 1, 1, 3] + chars(name) + [0])
        w.end()
        w.enter(tb.PARAMATTR_BLOCK, 3)
        for k in range(lists):
            w.record(tb.PARAMATTR_ENTRY, [k + 1])
        w.end()
        w.types([
            (tb.TYPE_VOID, []),
            (TYPE_OPAQUE_POINTER, [0]),
            (tb.TYPE_FUNCTION, [0, 0, 1]),
        ])
        # FUNCTION: [strtab offset, size, type, cc, isproto, linkage, ...]
        w.record(tb.MODULE_FUNCTION, [0, 1, 2, 0, 0, 0, 0, 0, 0, 0])
        w.enter(tb.FUNCTION_BLOCK, 4)
        w.record(tb.INST_DECLAREBLOCKS, [1])
        for k in range(n):
            # CALL: [paramattrs, explicit type, fnty, callee, args], IDs
            # relative to 2: the function itself and its parameter.
            w.record(tb.INST_CALL, [k % lists + 1, 1 << 15, 2, 2, 1])
        w.record(tb.INST_RET, [])
        w.end()

    return module(body, b"f")


# Generator, base N, and True if the text repeats what the file shares, so that
# only reading can be linear.
SHAPES = [
    (forward_struct_pointers, 2000),
    (summary_blocks, 1000),
    (old_global_variables, 2000),
    (frame_pointer_strings, 2000),
    (long_type_reference, 2000),
    (constant_symbol_names, 2000),
    (nested_variable_expressions, 2000),
    (units_that_share_lists, 1000),
    (shared_block_abbreviations, 1000),
    (shared_zero_metadata, 1000),
    (shared_zero_shuffle_mask, 1000),
    (shared_long_attribute_names, 2000, True),
]
