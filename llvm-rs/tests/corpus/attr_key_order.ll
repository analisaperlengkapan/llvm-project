; String attributes are in the order of their keys, not of what follows them.

define void @f() "b" "b c"="d e" "b!"="q" "bz" #0 {
  ret void
}

define void @g(ptr "z" "b c" "b" %p) #0 {
  call void @g(ptr "b!" "b" "b c" %p) "b-c" "b!" "b"
  ret void
}

; Both are the same group.
define void @m() #3 {
  ret void
}

define void @n() "b!" "b" {
  ret void
}

; Each has an attribute of its own that the group overrides.
declare void @h() "b"="1" nounwind #0
declare void @i() "b!"="1" #0
declare void @j() "b!"="1" #0 #1
declare void @k() memory(read) #1
declare void @l() align 8 #2

@v = global i32 0 "b!"="z" #0
@w = global i32 0 "c"="z" #0 #1

attributes #0 = { "b!"="x" "b c"="d e" "b" nounwind }
attributes #1 = { memory(none) "c"="1" }
attributes #2 = { align=16 nounwind }
attributes #3 = { "b!" "b" }
