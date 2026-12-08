define i32 @f(i32 %a) {
entry:
  %x = load i32, ptr null, !range !{i32 0, i32 10}, !custom !0
  call void @g(), !foo !1
  ret i32 %x, !bar !2
}

declare void @g()

!0 = !{!"custom"}
!1 = !{!"foo"}
!2 = !{!"bar"}
