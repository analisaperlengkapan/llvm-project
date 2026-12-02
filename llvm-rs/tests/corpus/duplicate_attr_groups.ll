define void @a() #0 {
entry:
  ret void
}

define void @b() #0 {
entry:
  unreachable
}

attributes #0 = { nounwind }
attributes #0 = { noreturn }
