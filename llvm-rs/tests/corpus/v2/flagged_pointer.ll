target datalayout = "e-p0:32:32-pe200:64:64:64:32"

define ptr addrspace(200) @f(ptr %p) {
entry:
  %v = load ptr addrspace(200), ptr %p
  ret ptr addrspace(200) %v
}
