define i32 @f(i32 %a) !dbg !4 {
  %1 = call i32 @llvm.nvvm.abs.i(i32 %a), !dbg !7
  %2 = call i32 @llvm.nvvm.max.i(i32 %1, i32 %a), !dbg !8
  ret i32 %2, !dbg !6
}

declare i32 @llvm.nvvm.abs.i(i32)
declare i32 @llvm.nvvm.max.i(i32, i32)

!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2}

!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 2, !"Debug Info Version", i32 3}
!3 = !DISubroutineType(types: !5)
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, type: !3, unit: !0, spFlags: DISPFlagDefinition)
!5 = !{}
!6 = !DILocation(line: 1, scope: !4)
!7 = !DILocation(line: 2, scope: !4)
!8 = !DILocation(line: 3, scope: !4)
