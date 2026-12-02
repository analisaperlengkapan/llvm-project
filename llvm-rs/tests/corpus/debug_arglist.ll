define i64 @f(i32 %a, i32 %b, i64 %w) !dbg !4 {
entry:
    #dbg_value(!DIArgList(i32 %a, i32 %b, i32 7), !7, !DIExpression(), !8)
    #dbg_value(!DIArgList(i64 %w), !9, !DIExpression(), !8)
  %s = add i32 %a, %b
  %t = add i64 %w, 1
  ret i64 %t, !dbg !8
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2, !3}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "x", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 7, !"Dwarf Version", i32 5}
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, type: !5, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubroutineType(types: !6)
!6 = !{null, !10, !10, !11}
!7 = !DILocalVariable(name: "s", scope: !4, file: !1, line: 1, type: !10)
!8 = !DILocation(line: 1, column: 1, scope: !4)
!9 = !DILocalVariable(name: "t", scope: !4, file: !1, line: 2, type: !11)
!10 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!11 = !DIBasicType(name: "long", size: 64, encoding: DW_ATE_signed)
