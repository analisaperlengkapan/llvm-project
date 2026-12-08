; ModuleID = 'entry.ll'
source_filename = "entry.ll"

define void @f() !dbg !4 {
entry:
  #dbg_value(i32 poison, !7, !DIExpression(DW_OP_LLVM_entry_value, 1), !5)
  ret void
}

!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2, !3}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "clang", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 7, !"Dwarf Version", i32 5}
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, type: !6, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DILocation(line: 1, column: 1, scope: !4)
!6 = !DISubroutineType(types: !8)
!7 = !DILocalVariable(name: "x", scope: !4, file: !1, line: 1, type: !9)
!8 = !{null}
!9 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
