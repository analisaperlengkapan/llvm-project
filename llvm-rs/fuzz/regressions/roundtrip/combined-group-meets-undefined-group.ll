define void @f() nounwind "k"="place" {
  call void @f() #1
  ret void
}

declare void @g() cold #0

attributes #0 = { "k"="zero" }
