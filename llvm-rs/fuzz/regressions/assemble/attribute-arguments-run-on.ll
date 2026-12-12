; An argument list that does not follow its grammar: C++ stops at `i32`
; (expected denormal behavior kind). Rust took any balanced tokens, so the
; list ran into the rest of the file, and the verifier then expanded the
; group for every reference: 1.5 s on 18 KB and 40 s on 76 KB.
define void @f() #0 {
  call void @f() #0
  ret void
}

attributes #0 = { nounwind denormal_fpenv(preservesign| i32, ptrread_local(localdynamic) alias ii32
define void @g() #0 {
  ret void
}
attributes #1 = { uwtable(sync) }
