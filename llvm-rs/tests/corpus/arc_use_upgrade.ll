declare void @clang.arc.use(ptr)

define void @f(ptr %p) {
  call void @clang.arc.use(ptr %p)
  ret void
}
