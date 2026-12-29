; Named members and declared functions of a type with an identifier are one if
; their names are, whatever the rest is. Other fields of a fixed point type than
; its encoding make it another type.

!llvm.module.flags = !{!100}
!n = !{!0, !2, !3, !4, !5, !6, !7, !8, !9}
!f = !{!20, !21, !22, !23, !24, !25}
!p = !{!30, !31, !32}

!0 = !DICompositeType(tag: DW_TAG_structure_type, name: "S", file: !50, line: 1, identifier: "_ZTS1S")
!1 = !DICompositeType(tag: DW_TAG_structure_type, name: "T", file: !50, line: 1)
!2 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !0, file: !50, line: 2, baseType: !60, size: 32)
!3 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !0, file: !51, line: 3, baseType: !61, size: 64)
!4 = !DIDerivedType(tag: DW_TAG_member, scope: !0, file: !50, line: 2, baseType: !60, size: 32)
!5 = !DIDerivedType(tag: DW_TAG_member, scope: !0, file: !51, line: 3, baseType: !60, size: 32)
!6 = !DIDerivedType(tag: DW_TAG_typedef, name: "m", scope: !0, file: !50, line: 2, baseType: !60)
!7 = !DIDerivedType(tag: DW_TAG_typedef, name: "m", scope: !0, file: !51, line: 3, baseType: !60)
!8 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !1, file: !50, line: 2, baseType: !60, size: 32)
!9 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !1, file: !51, line: 3, baseType: !60, size: 32)

!20 = !DISubprogram(name: "f", linkageName: "_ZN1S1fEv", scope: !0, file: !50, line: 4, type: !62, flags: DIFlagPrototyped, spFlags: 0)
!21 = !DISubprogram(name: "g", linkageName: "_ZN1S1fEv", scope: !0, file: !51, line: 5, type: !63, spFlags: 0)
!22 = !DISubprogram(name: "f", linkageName: "_ZN1S1fEv", scope: !0, file: !50, line: 4, type: !62, spFlags: 0, templateParams: !64)
!23 = !DISubprogram(name: "f", scope: !0, file: !50, line: 4, type: !62, spFlags: 0)
!24 = !DISubprogram(name: "f", scope: !0, file: !51, line: 5, type: !62, spFlags: 0)
!25 = !DISubprogram(name: "f", linkageName: "_ZN1S1fEv", scope: !1, file: !50, line: 4, type: !62, spFlags: 0)

!30 = !DIFixedPointType(name: "x", size: 32, encoding: DW_ATE_signed_fixed, kind: Binary, factor: -4)
!31 = !DIFixedPointType(name: "x", size: 32, encoding: DW_ATE_unsigned_fixed, kind: Binary, factor: -4)
!32 = !DIFixedPointType(name: "x", size: 32, encoding: DW_ATE_signed_fixed, kind: Binary, factor: -5)

!50 = !DIFile(filename: "a.h", directory: "")
!51 = !DIFile(filename: "b.h", directory: "")
!60 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!61 = !DIBasicType(name: "long", size: 64, encoding: DW_ATE_signed)
!62 = !DISubroutineType(types: !65)
!63 = !DISubroutineType(types: !66)
!64 = !{}
!65 = !{null}
!66 = !{!60}
!100 = !{i32 2, !"Debug Info Version", i32 3}
