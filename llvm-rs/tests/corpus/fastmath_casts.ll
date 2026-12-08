define double @fpext_flags(float %x) {
  %a = fpext nnan ninf float %x to double
  ret double %a
}

define float @fptrunc_flags(double %x) {
  %a = fptrunc contract afn double %x to float
  ret float %a
}

define float @int_to_fp_flags(i32 %n, i64 %m) {
  %a = uitofp nsz nneg i32 %n to float
  %b = sitofp nnan i64 %m to float
  %c = fadd reassoc float %a, %b
  ret float %c
}
