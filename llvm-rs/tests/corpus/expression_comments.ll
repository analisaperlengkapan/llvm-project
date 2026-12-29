; A bracket in a comment does not end an expression.
define void @f(i32 %x) !dbg !5 {
  #dbg_value(i32 %x, !8, !DIExpression(DW_OP_deref /* ) */), !9)
  #dbg_value(i32 %x, !8, !DIExpression(DW_OP_deref /* ) */, DW_OP_stack_value), !9)
  ret void, !dbg !9
}

!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!n = !{!10, !11, !12, !13}

!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!5 = distinct !DISubprogram(name: "f", scope: !1, file: !1, type: !6, unit: !0, spFlags: DISPFlagDefinition)
!6 = !DISubroutineType(types: !{null})
!7 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!8 = !DILocalVariable(name: "x", scope: !5, type: !7)
!9 = !DILocation(line: 1, scope: !5)
!10 = !{!DIExpression(DW_OP_deref /* ) */), !DIExpression(DW_OP_deref /* ) */, DW_OP_stack_value)}
!11 = !{!DIExpression(/* ) */ DW_OP_deref), !DIExpression(/* ) */ DW_OP_plus_uconst, 8)}
!12 = !{!DIExpression(/* ) */), !DIExpression(/* ) */ DW_OP_stack_value)}
!13 = !{!DIExpression(DW_OP_deref ; )
), !DIExpression(DW_OP_deref ; )
, DW_OP_stack_value)}
