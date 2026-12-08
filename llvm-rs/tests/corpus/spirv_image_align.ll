target datalayout = "e-p:32:32"

define void @f(ptr %p) {
entry:
  %v = load target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0), ptr %p
  store target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0) %v, ptr %p
  ret void
}
