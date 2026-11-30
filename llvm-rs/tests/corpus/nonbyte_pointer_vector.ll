target datalayout = "e-p0:36:32-v64:256"
define void @f(ptr %p) {
entry:
  %v = load <2 x ptr addrspace(2)>, ptr %p
  ret void
}
