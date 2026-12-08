define void @f() !dbg !4 {
  ret void
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, retainedTypes: !{!5})
!1 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, type: !6, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubprogram(name: "decl", scope: !1, file: !1, type: !6, containingType: !8, spFlags: 0)
!6 = !DISubroutineType(types: !7)
!7 = !{}
!8 = !DICompositeType(tag: DW_TAG_structure_type, name: "S", scope: !1, file: !1, size: 32)
