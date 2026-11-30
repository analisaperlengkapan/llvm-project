target datalayout = "e-i32:64-ve"

define void @f(ptr %p) {
entry:
  %v = load target("amdgcn.named.barrier", 1), ptr %p
  store target("amdgcn.named.barrier", 1) %v, ptr %p
  ret void
}
