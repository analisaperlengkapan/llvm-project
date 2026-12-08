define void @f() {
entry:
  %p = alloca target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0), align 8
  ret void
}
