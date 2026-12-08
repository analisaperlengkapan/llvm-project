target datalayout = "e-p:64:128"

define void @rmw(ptr %slot, ptr %value) {
entry:
  %old = atomicrmw xchg ptr %slot, ptr %value seq_cst
  ret void
}

define void @cmpxchg_ptr(ptr %slot, ptr %compare, ptr %new) {
entry:
  %r = cmpxchg ptr %slot, ptr %compare, ptr %new seq_cst seq_cst
  ret void
}
