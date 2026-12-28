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
declare void @d() #3 #1
declare void @e() align 2 #1 #3
declare void @o() align 4 align 2

; The attribute comes before the alignment after the section.
define void @fi() unnamed_addr align 2 section "s" align 4 {
  ret void
}

define void @fj() section "s" align 4 {
  ret void
}

define void @fk() #1 section "s" align 4 {
  ret void
}

@m = global i32 0 #4

attributes #0 = { align=8 "k" }
attributes #1 = { align=16 }
attributes #2 = { "align=4" "x"="align=2" }
attributes #3 = { nounwind align=32 }
attributes #4 = { align=8 alignstack=16 "a" }
