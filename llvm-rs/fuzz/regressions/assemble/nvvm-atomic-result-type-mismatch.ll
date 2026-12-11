; The fuzz input: the upgrade produces an i1 atomicrmw for a call that
; returns double (C++ fails an assertion in replaceAllUsesWith; D-0005).
declare double @llvm.nvvm.atomic.load.add.f64.p0(ptr, i1)
define double @f(ptr %p) {
  %r = call double @llvm.nvvm.atomic.load.add.f64.p0(ptr %p, i1 false)
  ret double %r
}
