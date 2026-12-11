; The atomic upgrade aligned to the size of i1 in whole bytes, 0, and
; panicked. C++ aligns to the store size: align 1.
declare i1 @llvm.nvvm.atomic.load.inc.32.p0(ptr, i1)
define i1 @f(ptr %p) {
  %r = call i1 @llvm.nvvm.atomic.load.inc.32.p0(ptr %p, i1 true)
  ret i1 %r
}
