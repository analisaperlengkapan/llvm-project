declare void @llvm.experimental.noalias.scope.decl(metadata)

define void @f() {
entry:
  call void @llvm.experimental.noalias.scope.decl(metadata !0)
  ret void
}

!0 = !{!1}
!1 = !GenericDINode(tag: DW_TAG_namespace, header: "scope", operands: {!2})
!2 = !GenericDINode(tag: DW_TAG_namespace, header: "domain")
