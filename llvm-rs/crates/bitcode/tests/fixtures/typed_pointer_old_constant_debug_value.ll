; ModuleID = 'typed_pointer_old_constant_debug_value.bc'
source_filename = "typed_pointer_old_constant_debug_value.bc"

@0 = external global i8

define void @1() !dbg !3 {
  %constexpr = or i32 1, 2
    #dbg_value(i32 %constexpr1, !6, !DIExpression(), !8)
  %1 = freeze i32 %constexpr
    #dbg_value(i32 1, !6, !DIExpression(), !8)
  %constexpr1 = mul i32 1, 2
    #dbg_value(<2 x i32> %constexpr.ins3, !6, !DIExpression(), !8)
  %2 = freeze i32 3
  %constexpr2 = mul i32 1, 2
  %constexpr.ins = insertelement <2 x i32> poison, i32 %constexpr2, i32 0
  %constexpr.ins3 = insertelement <2 x i32> %constexpr.ins, i32 1, i32 1
    #dbg_value(i32 1, !6, !DIExpression(), !8)
    #dbg_value(i32 %constexpr4, !6, !DIExpression(), !8)
  br label %3

3:                                                ; preds = %0
    #dbg_value(i32 1, !6, !DIExpression(), !8)
  %constexpr4 = mul i32 1, 2
  ret void
}

declare i32 @2(...)

!llvm.module.flags = !{!0}
!llvm.dbg.cu = !{!1}

!0 = !{i32 2, !"Debug Info Version", i32 3}
!1 = distinct !DICompileUnit(language: DW_LANG_C99, file: !2, isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!2 = !DIFile(filename: "x", directory: "x")
!3 = distinct !DISubprogram(name: "x", scope: !2, file: !2, line: 1, type: !4, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !1)
!4 = !DISubroutineType(types: !5)
!5 = !{null}
!6 = !DILocalVariable(name: "x", scope: !3, file: !2, line: 1, type: !7)
!7 = !DIBasicType(name: "x", size: 32, encoding: DW_ATE_signed)
!8 = !DILocation(line: 1, column: 1, scope: !3)
