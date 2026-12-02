declare void @llvm.dbg.declare(metadata, metadata, metadata)
declare void @llvm.dbg.value(metadata, metadata, metadata)
declare void @llvm.dbg.addr(metadata, metadata, metadata)
declare void @llvm.dbg.assign(metadata, metadata, metadata, metadata, metadata, metadata)
declare void @llvm.dbg.label(metadata)

define i32 @f(i32 %x) !dbg !4 {
entry:
  %p = alloca i32, align 4
  call void @llvm.dbg.declare(metadata ptr %p, metadata !7, metadata !DIExpression()), !dbg !8
  call void @llvm.dbg.value(metadata i32 %x, metadata !7, metadata !DIExpression()), !dbg !8
  call void @llvm.dbg.addr(metadata ptr %p, metadata !7, metadata !DIExpression()), !dbg !8
  call void @llvm.dbg.assign(metadata i32 %x, metadata !7, metadata !DIExpression(), metadata !9, metadata ptr %p, metadata !DIExpression()), !dbg !8
  call void @llvm.dbg.label(metadata !10), !dbg !8
  ret i32 %x, !dbg !8
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2, !3}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "x", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 7, !"Dwarf Version", i32 5}
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, type: !5, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubroutineType(types: !6)
!6 = !{null, !11}
!7 = !DILocalVariable(name: "x", arg: 1, scope: !4, file: !1, line: 1, type: !11)
!8 = !DILocation(line: 2, column: 3, scope: !4)
!9 = distinct !DIAssignID()
!10 = !DILabel(scope: !4, name: "l", file: !1, line: 2)
!11 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
