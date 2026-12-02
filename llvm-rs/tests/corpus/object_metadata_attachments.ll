@g = global i32 0, !custom !0, !other !1

declare !decl !3 void @h()

define i32 @f() !function !2 {
entry:
  %x = load i32, ptr @g, !inst !2
  ret i32 %x, !ret !1
}

!0 = !{!"g"}
!1 = !{!"one"}
!2 = !{!"two"}
!3 = !{!"decl"}
