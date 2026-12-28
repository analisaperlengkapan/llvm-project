; The attributes written at a function, call or variable and those of its
; groups are one list: groups override what is written in place, in order.

@v = global i32 0 "place"="1" #0 #1
@w = global i32 0 #5 #5
@x = global i32 0 #9

define void @both() nounwind "k"="place" #0 {
  ret void
}

define void @groups() #0 #1 {
  ret void
}

define void @reversed() #1 #0 {
  ret void
}

define void @same() nounwind #1 {
  ret void
}

define void @same_in_group() #2 {
  ret void
}

; A group that nothing defines adds nothing.
define void @undefined_group() #9 {
  ret void
}

define void @undefined_group_and_place() #9 noinline {
  ret void
}

define void @calls(ptr %p) personality ptr null {
  call void @both() nounwind
  call void @both() nounwind #1
  call void @both() #1 nounwind
  call void @both() #0 #1
  call void @both() #9
  call void @both() memory(none) #3
  %r = call ptr @make(i64 8) #4 allocsize(0)
  invoke void @both() cold #0
          to label %done unwind label %lpad

done:
  ret void

lpad:
  %l = landingpad { ptr, i32 }
          cleanup
  resume { ptr, i32 } %l
}

declare ptr @make(i64) allockind("alloc") #4

attributes #0 = { "k"="zero" "only-zero" }
attributes #1 = { nounwind "k"="one" }
attributes #2 = { "k"="one" nounwind }
attributes #3 = { memory(read) }
attributes #4 = { nofree "z"="1" }
attributes #5 = { "k"="five" }
