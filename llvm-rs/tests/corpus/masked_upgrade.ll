; Masked memory intrinsics with the alignment as an argument.
; The new call keeps `tail`, the fast-math flags and the metadata, and has no
; attribute but the alignment.

define <4 x float> @load(ptr %p, <4 x i1> %m, <4 x float> %q) {
  %a = tail call fast <4 x float> @llvm.masked.load.v4f32.p0(ptr nonnull %p, i32 4, <4 x i1> %m, <4 x float> %q) nounwind, !foo !0
  %b = call noundef <4 x float> @llvm.masked.load.v4f32.p0(ptr %p, i32 16, <4 x i1> %m, <4 x float> %a) #0
  ret <4 x float> %b
}

define void @store(ptr %p, <4 x i1> %m, <4 x float> %q) {
  musttail call void @llvm.masked.store.v4f32.p0(<4 x float> %q, ptr %p, i32 1, <4 x i1> %m)
  ret void
}

; An alignment of 0 is that of the element.
define <4 x i64> @gather(<4 x ptr> %p, <4 x i1> %m, <4 x i64> %q) {
  %a = call <4 x i64> @llvm.masked.gather.v4i64.v4p0(<4 x ptr> %p, i32 0, <4 x i1> %m, <4 x i64> %q)
  ret <4 x i64> %a
}

define void @scatter(<4 x ptr> %p, <4 x i1> %m, <4 x i16> %q) {
  call void @llvm.masked.scatter.v4i16.v4p0(<4 x i16> %q, <4 x ptr> %p, i32 0, <4 x i1> %m)
  ret void
}

; A call without a declaration, whose name does not fit its type.
define <4 x i32> @undeclared(<4 x ptr> %p, <4 x i1> %m, <4 x i32> %q) {
  %a = call <4 x i32> @llvm.masked.gather.v8i32.v4p0(<4 x ptr> %p, i32 16, <4 x i1> %m, <4 x i32> %q)
  ret <4 x i32> %a
}

declare <4 x float> @llvm.masked.load.v4f32.p0(ptr, i32, <4 x i1>, <4 x float>)
declare void @llvm.masked.store.v4f32.p0(<4 x float>, ptr, i32, <4 x i1>)
declare <4 x i64> @llvm.masked.gather.v4i64.v4p0(<4 x ptr>, i32, <4 x i1>, <4 x i64>)
declare void @llvm.masked.scatter.v4i16.v4p0(<4 x i16>, <4 x ptr>, i32, <4 x i1>)
; Nothing calls these two.
declare <4 x i32> @llvm.masked.gather.v4i32.v4p0(<4 x ptr>, i32, <4 x i1>, <4 x i32>)
declare <2 x i8> @llvm.masked.load.v2i8.p0(ptr, i32, <2 x i1>, <2 x i8>)

attributes #0 = { nounwind }

!0 = !{}
