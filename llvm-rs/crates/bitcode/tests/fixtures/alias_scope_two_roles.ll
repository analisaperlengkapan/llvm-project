; alias_scope_two_roles.bc is this file assembled by LLVM 18
; `llvm-as -disable-verify`. !1 is a scope in the list !0 and, through !5,
; an old domain. C++ reads !0 again for %c and then finds !1 upgraded.
define void @f(ptr %p) {
  %a = load i8, ptr %p, !alias.scope !0
  %b = load i8, ptr %p, !alias.scope !4
  %c = load i8, ptr %p, !alias.scope !0
  ret void
}

!0 = !{!1}
!1 = distinct !{!1, !2}
!2 = distinct !{!2, i1 false}
!4 = !{!5}
!5 = distinct !{!5, !1}
