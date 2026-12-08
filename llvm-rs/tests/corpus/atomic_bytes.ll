define b8 @load_b8(ptr %p) {
entry:
  %v = load atomic b8, ptr %p monotonic, align 1
  ret b8 %v
}

define void @store_b8(ptr %p, b8 %v) {
entry:
  store atomic b8 %v, ptr %p monotonic, align 1
  ret void
}

define <2 x b8> @load_v2b8(ptr %p) {
entry:
  %v = load atomic <2 x b8>, ptr %p monotonic, align 2
  ret <2 x b8> %v
}
