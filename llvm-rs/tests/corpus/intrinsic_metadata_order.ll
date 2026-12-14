; Intrinsic metadata operands are numbered before attachments.
declare void @llvm.experimental.noalias.scope.decl(metadata)
declare void @llvm.assume(i1)

define void @f(ptr %p) !dbg !4 {
entry:
  call void @llvm.experimental.noalias.scope.decl(metadata !7), !dbg !10
  %v = load i64, ptr %p, !alias.scope !7, !noalias !8, !dbg !11
  %c = icmp eq i64 %v, 0
  br i1 %c, label %bb_with_a_very_long_name_to_force_the_predecessor_comment_past_column_fifty, label %exit

bb_with_a_very_long_name_to_force_the_predecessor_comment_past_column_fifty: ; preds = %entry
  call void @llvm.assume(i1 true) [ "nonnull"(ptr %p) ]
  br label %exit

exit:                                             ; preds = %bb_with_a_very_long_name_to_force_the_predecessor_comment_past_column_fifty, %entry
  ret void
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1)
!1 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, type: !5, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubroutineType(types: !6)
!6 = !{}
!7 = !{!9}
!8 = !{!12}
!9 = distinct !{!9, !13, !"f: %p"}
!10 = !DILocation(line: 1, scope: !4)
!11 = !DILocation(line: 2, scope: !4)
!12 = distinct !{!12, !14, !"f: %v"}
!13 = distinct !{!13, i1 false, !"f"}
!14 = distinct !{!14, i1 false, !"f"}
