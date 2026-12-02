source_filename = "/tmp/dbgrec2.ll"

define i32 @f(i32 %x) !dbg !4 {
entry:
  %p = alloca i32, align 4
    #dbg_declare(ptr %p, !8, !DIExpression(), !9)
    #dbg_value(i32 %x, !8, !DIExpression(), !9)
    #dbg_assign(i32 %x, !8, !DIExpression(), !10, ptr %p, !DIExpression(), !9)
    #dbg_label(!11, !9)
  ret i32 %x, !dbg !9
}

!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2, !3}

!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "x", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 7, !"Dwarf Version", i32 5}
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, type: !5, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubroutineType(types: !6)
!6 = !{null, !7}
!7 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!8 = !DILocalVariable(name: "x", arg: 1, scope: !4, file: !1, line: 1, type: !7)
!9 = !DILocation(line: 1, column: 1, scope: !4)
!10 = distinct !DIAssignID()
!11 = !DILabel(scope: !4, name: "l", file: !1, line: 1, column: 4, isArtificial: true, coroSuspendIdx: 7)
