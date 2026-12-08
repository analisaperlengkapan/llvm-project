define i32 @f(ptr %p) {
  %x = load i32, ptr %p, !foo !0, !foo !1
  ret i32 %x
}

!0 = !{i32 1}
!1 = !{i32 2}
