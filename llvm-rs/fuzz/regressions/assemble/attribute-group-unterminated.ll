; A word that is not an attribute ends the group: C++ reports an
; unterminated attribute group. Rust read on into the rest of the file, and
; the verifier then expanded the group for every reference: over 10 s on
; inputs of 10 to 40 KB.
define void @f() #0 {
  call void @f() #0
  ret void
}

attributes #0 = { noinline nounwind "a"="b" noi!   nline
define void @g() #0 {
  ret void
}
attributes #1 = { uwtable }
