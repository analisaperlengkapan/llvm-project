declare float @llvm.nvvm.atomic.add.gen.f.sys.f32(ptr)

define float @f(ptr %p) {
  %r = call float @llvm.nvvm.atomic.add.gen.f.sys.f32(ptr %p)
  ret float %r
}
