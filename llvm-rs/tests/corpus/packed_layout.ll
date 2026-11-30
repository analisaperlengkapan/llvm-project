target datalayout = "e-a:64:64"
define void @f(ptr %p) {
  %v = load <{ i32, i8 }>, ptr %p
  store <{ i32, i8 }> zeroinitializer, ptr %p
  ret void
}
