; i64 constants adjacent to MININT exercise LLVM sign-rotated bitcode encoding.
define i64 @f(ptr %p) {
  %a = load i64, ptr %p, !range !0
  %b = load i64, ptr %p, !range !1
  %c = add i64 %a, %b
  ret i64 %c
}
!0 = !{i64 0, i64 -9223372036854775807}
!1 = !{i64 0, i64 -9223372036854775808}
