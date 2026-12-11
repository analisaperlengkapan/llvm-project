"""Writes the typed-pointer bitcode fixtures that LLVM 18 and later can no
longer produce: LLVM 3.x records that take a value's type from a pointer.

usage: typed_pointer_bitcode.py OUT VARIANT
VARIANT store: an atomic store of a forward value through a loaded i32*.
VARIANT load:  an old-form load through a loaded i32*.

In both, the lowest pointer slot of the type table is an unrelated i64*, so
a reader that takes the element type from the opaque pointer type instead of
the pointer's own type slot reads i64. The expected `.ll` files are
`llvm-dis` output from the C++ oracle.
"""
import sys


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


def main():
    out, variant = sys.argv[1], sys.argv[2]
    w = Writer()
    for byte in b"BC\xc0\xde":
        w.emit(byte, 8)
    w.enter(8, 3)  # MODULE_BLOCK
    w.record(1, [1])  # VERSION 1: relative value ids
    w.enter(17, 4)  # TYPE_BLOCK_NEW
    types = [
        (7, [32]),  # 0 i32
        (7, [64]),  # 1 i64
        (8, [1, 0]),  # 2 i64*   (the lowest pointer slot)
        (8, [0, 0]),  # 3 i32*
        (8, [3, 0]),  # 4 i32**
        (2, []),  # 5 void
        (21, [0, 5, 2, 4]),  # 6 void (i64*, i32**)
        (8, [6, 0]),  # 7 void (i64*, i32**)*
    ]
    w.record(1, [len(types)])  # NUMENTRY
    for code, ops in types:
        w.record(code, ops)
    w.end()
    # FUNCTION: [type, cc, isproto, linkage, paramattr, align, section, visibility]
    w.record(8, [7, 0, 0, 0, 0, 0, 0, 0])
    w.enter(12, 4)  # FUNCTION_BLOCK; @0 = 0, %a = 1 (i64*), %pp = 2 (i32**)
    w.record(1, [3])  # DECLAREBLOCKS
    # entry: %q = load i32** %pp (value 3, an i32*); br bb2
    w.record(20, [1, 3, 0])
    w.record(11, [2])
    if variant == "store":
        # bb1: store atomic i32 %v, i32* %q seq_cst, %v (value 4) defined later
        w.record(42, [1, 0, 3, 0, 6, 1])
        w.record(10, [])
        # bb2: %v = ptrtoint i64* %a to i32; br bb1
        w.record(3, [3, 0, 9])
        w.record(11, [1])
    else:
        # bb1: ret void
        w.record(10, [])
        # bb2: %v = load i32* %q; br bb1
        w.record(20, [1, 3, 0])
        w.record(11, [1])
    w.end()
    w.end()
    w.align32()
    with open(out, "wb") as f:
        f.write(bytes(w.out))


main()
