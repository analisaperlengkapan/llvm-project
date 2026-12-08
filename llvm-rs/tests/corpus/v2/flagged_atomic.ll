target datalayout = "e-p0:64:64-pe200:64:128"

define void @f(ptr addrspace(200) %slot, ptr addrspace(200) %value) {
entry:
  %old = atomicrmw xchg ptr addrspace(200) %slot, ptr addrspace(200) %value seq_cst
  ret void
}
