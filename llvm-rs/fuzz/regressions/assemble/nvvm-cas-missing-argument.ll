declare i32 @llvm.nvvm.atomic.cas.gen.i.sys.i32(ptr, i32)

define i32 @f(ptr %p) {
  %r = call i32 @llvm.nvvm.atomic.cas.gen.i.sys.i32(ptr %p, i32 1)
  ret i32 %r
}
