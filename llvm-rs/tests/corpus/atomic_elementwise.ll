define void @elementwise(ptr %p, <2 x half> %v) {
  %r = atomicrmw elementwise fadd ptr %p, <2 x half> %v monotonic, align 4
  ret void
}

define void @volatile_elementwise(ptr %p, <2 x half> %v) {
  %r = atomicrmw volatile elementwise fadd ptr %p, <2 x half> %v acq_rel, align 4
  ret void
}
