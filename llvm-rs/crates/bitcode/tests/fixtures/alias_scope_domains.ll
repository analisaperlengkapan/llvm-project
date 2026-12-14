; alias_scope_domains.bc is this file assembled by LLVM 18 `llvm-as`, which
; still wrote alias-scope domains without the `i1` disjoint flag.
define void @f(ptr %p, ptr %q) {
  call void @llvm.experimental.noalias.scope.decl(metadata !0)
  %v = load i8, ptr %p, !alias.scope !0, !noalias !3
  store i8 %v, ptr %q, !alias.scope !3, !noalias !0
  ret void
}

declare void @llvm.experimental.noalias.scope.decl(metadata)

!0 = !{!1}
!1 = distinct !{!1, !2, !"self-referential scope"}
!2 = distinct !{!2, !"self-referential domain"}
!3 = !{!4}
!4 = !{!"named scope", !5}
!5 = !{!"named domain"}
