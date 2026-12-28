define void @f() nounwind "k"="place" #0 {
  call void @f() cold #0 #1
  ret void
}

attributes #0 = { "k"="zero" }
attributes #1 = { noinline }
