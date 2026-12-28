; The ptest intrinsics with their old arguments. The new call has the place in
; the source of the old one alone; a constant argument is cast at once.

define i32 @f(<4 x float> %v) {
cast2:
  %cast5 = add i32 1, 2
  %a = tail call noundef i32 @llvm.x86.sse41.ptestc(<4 x float> %v, <4 x float> %v) nounwind, !foo !0
  %b = call i32 @llvm.x86.sse41.ptestc(<4 x float> zeroinitializer, <4 x float> %v)
  %c = call i32 @llvm.x86.sse41.ptestnzc(<2 x i64> zeroinitializer, <2 x i64> splat (i64 3))
  %d = call i32 @llvm.x86.sse41.ptestc(<4 x float> %v, <4 x float> splat (float 1.0))
  ret i32 %a
}

define i32 @g(<4 x float> %v, i32 %cast) {
  %a = call i32 @llvm.x86.sse41.ptestc(<4 x float> %v, <4 x float> %v)
  ret i32 %a
}

; One argument of this has the new type already.
define i32 @half(<4 x float> %v, <2 x i64> %w) {
  %a = call i32 @llvm.x86.sse41.ptestz(<4 x float> %v, <2 x i64> %w)
  ret i32 %a
}

; This one is new.
define i32 @h(<2 x i64> %v) {
  %a = tail call noundef i32 @llvm.x86.sse41.ptestnzc(<2 x i64> %v, <2 x i64> %v), !foo !0
  ret i32 %a
}

declare i32 @llvm.x86.sse41.ptestc(<4 x float>, <4 x float>)
declare i32 @llvm.x86.sse41.ptestz(<4 x float>, <2 x i64>)
declare i32 @llvm.x86.sse41.ptestnzc(<2 x i64>, <2 x i64>)

!0 = !{}
