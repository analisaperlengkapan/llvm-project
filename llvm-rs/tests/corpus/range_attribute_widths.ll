; `range` for types wider than a machine integer, and the ranges that the
; three-way comparisons have for a narrow result.

define range(i128 -170141183460469231731687303715884105728, 5) i128 @i128() {
  ret i128 1
}

define range(i129 -5, 5) i129 @i129(i129 %a) {
  ret i129 %a
}

define range(i200 0, 170141183460469231731687303715884105727) i200 @i200(i200 range(i200 -3, 7) %a) {
  ret i200 %a
}

; The last width whose unsigned numbers do not all fit in 127 bits, and the
; one before it.
declare range(i127 0, 5) i127 @i127(i127 range(i127 -85070591730234615865843651857942052864, 85070591730234615865843651857942052863), i126 range(i126 -3, 7), i64 range(i64 0, 18446744073709551615))

define void @three_way(i8 %a, i8 %b, <2 x i8> %c) {
  %s2 = call i2 @llvm.scmp.i2.i8(i8 %a, i8 %b)
  %u2 = call i2 @llvm.ucmp.i2.i8(i8 %a, i8 %b)
  %s8 = call i8 @llvm.scmp.i8.i8(i8 %a, i8 %b)
  %v = call <2 x i3> @llvm.ucmp.v2i3.v2i8(<2 x i8> %c, <2 x i8> %c)
  ret void
}

declare i2 @llvm.scmp.i2.i8(i8, i8)
declare i2 @llvm.ucmp.i2.i8(i8, i8)
declare i8 @llvm.scmp.i8.i8(i8, i8)
declare <2 x i3> @llvm.ucmp.v2i3.v2i8(<2 x i8>, <2 x i8>)
