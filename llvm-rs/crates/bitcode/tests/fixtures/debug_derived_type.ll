!named = !{!0, !1, !2, !3, !6}
!0 = !DIBasicType(name: "int", size: 32, align: 32, encoding: DW_ATE_signed)
!1 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "ptr", scope: !4, file: !4, line: 1, baseType: !0, size: 64, align: 64, offset: 0, dwarfAddressSpace: 3)
!2 = !DIDerivedType(tag: DW_TAG_typedef, name: "T", baseType: !1)
!3 = !DIDerivedType(tag: DW_TAG_member, name: "m", baseType: !0, size: 32, align: 32, offset: 8, flags: DIFlagPublic, extraData: !5)
!4 = !DIFile(filename: "a.c", directory: "/")
!5 = !DIExpression(DW_OP_plus_uconst, 4)
!6 = !DIDerivedType(tag: DW_TAG_member, name: "dyn", baseType: !0, size: !5, align: 8, offset: !5)
