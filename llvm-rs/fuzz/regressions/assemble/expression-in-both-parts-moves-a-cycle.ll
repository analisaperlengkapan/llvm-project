define void @f(i32 %x) !dbg !20 {
    #dbg_value(i32 %x, !21, !DIExpression(DW_OP_plus_uconst, 2), !22)
    #dbg_value(i32 %x, !21, !DIExpression(DW_OP_plus_uconst, 0), !22)
  ret void
}
!0 = !{!DIExpression(DW_OP_plus_uconst, 2), !{!2}}
!20 = distinct !DISubprogram(name: "f", unit: !23, file: !24, type: !25, spFlags: DISPFlagDefinition)
!21 = !DILocalVariable(name: "x", scope: !20, type: !26)
!22 = !DILocation(line: 1, scope: !20)
!4 = !{!3, !3}
!23 = distinct !DICompileUnit(language: DW_LANG_C, file: !24, emissionKind: FullDebug)
!1 = !{!0}
!24 = !DIFile(filename: "a", directory: "b")
!25 = !DISubroutineType(types: !27)
!26 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!2 = !{!2}
!27 = !{null}
!3 = !{!3}
!llvm.dbg.cu = !{!23}
!llvm.module.flags = !{!30}
!30 = !{i32 2, !"Debug Info Version", i32 3}
!z = !{!0, !2}
