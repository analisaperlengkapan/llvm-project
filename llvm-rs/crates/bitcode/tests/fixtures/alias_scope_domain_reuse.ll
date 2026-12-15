; alias_scope_domain_reuse.bc is this file assembled by LLVM 18 `llvm-as`.
; The load's domain has no `i1` disjoint flag; the named metadata holds the
; same domain with the flag, which the upgrade must reuse (`MDNode::get`).
define void @f(ptr %p) {
  %v = load i8, ptr %p, !alias.scope !0
  ret void
}

!named = !{!3}

!0 = !{!1}
!1 = !{!"scope", !2}
!2 = !{!"domain"}
!3 = !{!"domain", i1 false}
