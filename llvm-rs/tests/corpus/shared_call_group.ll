declare void @g() #0

define void @f() #0 {
entry:
  call void @g() #0
  ret void
}

attributes #0 = { nounwind }
