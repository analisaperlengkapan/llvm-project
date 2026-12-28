define void @f(ptr %a, ptr %b) {
  tail call void @llvm.memcpy.p0.p0.i64(ptr align 4 %a, ptr nonnull align 2 %b, i64 9, i32 8, i1 false)
  ret void
}

declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i32, i1)
