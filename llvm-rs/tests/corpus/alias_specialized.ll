define void @f(ptr %p) {
entry:
  %v = load i64, ptr %p, !alias.scope !0
  ret void
}

!0 = !{!1}
!1 = !GenericDINode(tag: DW_TAG_namespace, header: "scope", operands: {!2})
!2 = !GenericDINode(tag: DW_TAG_namespace, header: "domain")
