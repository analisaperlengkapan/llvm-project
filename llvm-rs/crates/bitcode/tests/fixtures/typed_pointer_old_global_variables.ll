; ModuleID = 'typed_pointer_old_global_variables.bc'
source_filename = "typed_pointer_old_global_variables.bc"

@g = global i32 7, !dbg !0, !guid !3

!llvm.dbg.cu = !{!4}
!llvm.module.flags = !{!9}

!0 = distinct !DIGlobalVariableExpression(var: !1, expr: !DIExpression())
!1 = distinct !DIGlobalVariable(name: "a", scope: null, type: !2, isLocal: false, isDefinition: true)
!2 = !DIBasicType(name: "a", size: 32, encoding: DW_ATE_signed)
!3 = !{i64 -5300342847281564238}
!4 = distinct !DICompileUnit(language: DW_LANG_C99, file: !5, isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug, globals: !6)
!5 = !DIFile(filename: "a", directory: "b")
!6 = !{!0, !7, !0}
!7 = distinct !DIGlobalVariableExpression(var: !8, expr: !DIExpression(DW_OP_constu, 7, DW_OP_stack_value))
!8 = distinct !DIGlobalVariable(name: "b", scope: null, type: !2, isLocal: false, isDefinition: true)
!9 = !{i32 2, !"Debug Info Version", i32 3}
