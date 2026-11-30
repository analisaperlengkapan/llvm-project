target datalayout = "e-p:64:64-p1:32:32-ve"

define <1 x float> @float_load(ptr %p) {
entry:
  %v = load <1 x float>, ptr %p
  ret <1 x float> %v
}

define <1 x ptr addrspace(1)> @pointer_load(ptr %p) {
entry:
  %v = load <1 x ptr addrspace(1)>, ptr %p
  ret <1 x ptr addrspace(1)> %v
}
