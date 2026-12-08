define void @f() {
entry:
  ret void, !dbg !0
}
!0 = distinct !DILocation(line: 1, column: 1, scope: !1)
!1 = distinct !DISubprogram(name: "f", scope: !2, file: !2, line: 1, type: !3, unit: !4, spFlags: DISPFlagDefinition)
!2 = !DIFile(filename: "a.c", directory: "/")
!3 = !DISubroutineType(types: !5)
!4 = distinct !DICompileUnit(language: DW_LANG_C99, file: !2, producer: "x", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!5 = !{}
!llvm.module.flags = !{!6}
!6 = !{i32 2, !"Debug Info Version", i32 3}
!llvm.dbg.cu = !{!4}
!keep = !{!0}
