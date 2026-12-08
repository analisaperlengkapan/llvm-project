; ModuleID = 'semantic.ll'
source_filename = "semantic.ll"

define void @callee() !dbg !4 {
entry:
  ret void
}

define void @caller() !dbg !6 {
entry:
  call void @callee()
  ret void
}

!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2, !3, !8}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "clang", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 7, !"Dwarf Version", i32 5}
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "callee", scope: !1, file: !1, line: 1, type: !5, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubroutineType(types: !7)
!6 = distinct !DISubprogram(name: "caller", scope: !1, file: !1, line: 2, type: !5, spFlags: DISPFlagDefinition, unit: !0)
!7 = !{null}
!8 = !{i32 1, !"SemanticInterposition", i32 1}
