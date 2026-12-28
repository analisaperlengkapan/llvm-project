; `align` in an attribute group becomes the alignment of a function, and stays
; an attribute of a variable. The last group that has one gives it.

@g = global i32 0 #0
@h = global i32 0, align 4 #0
@i = global i32 0 #0 #1
@j = global i32 0 #1
@k = global i32 0 #1
@l = global i32 0 "in"="place" #1 #0

define void @f() #0 {
  ret void
}

define void @a() align 2 #1 {
  ret void
}

declare void @b() nounwind #1 #0
declare void @c() #2

attributes #0 = { align=8 "k" }
attributes #1 = { align=16 }
attributes #2 = { "align=4" "x"="align=2" }
