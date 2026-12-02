; LLVM 19 debug metadata layouts. Keep every field representable by 19.1.
define void @f() !dbg !5 {
  call void @llvm.dbg.label(metadata !7), !dbg !10
  ret void, !dbg !10
}

declare void @llvm.dbg.label(metadata)

!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!llvm.meta = !{!4, !9, !7}

!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, producer: "rust", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !DIBasicType(name: "int", size: 32, align: 32, encoding: DW_ATE_signed)
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "p", baseType: !2, size: 64, align: 64, offset: 0, dwarfAddressSpace: 2)
!5 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, type: !6, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !0)
!6 = !DISubroutineType(types: !8)
!7 = !DILabel(scope: !5, name: "l", file: !1, line: 2)
!8 = !{null}
!9 = !DICompositeType(tag: DW_TAG_structure_type, name: "S", scope: !1, file: !1, line: 1, size: 128, align: 64, offset: 8, flags: DIFlagPublic|DIFlagFwdDecl)
!10 = !DILocation(line: 2, column: 3, scope: !5)
