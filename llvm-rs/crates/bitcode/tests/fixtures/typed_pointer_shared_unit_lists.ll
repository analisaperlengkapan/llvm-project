; ModuleID = 'typed_pointer_shared_unit_lists.bc'
source_filename = "typed_pointer_shared_unit_lists.bc"

!llvm.module.flags = !{!0}
!llvm.dbg.cu = !{!1, !4}
!subprogram = !{!5}
!list = !{!10}

!0 = !{i32 2, !"Debug Info Version", i32 3}
!1 = distinct !DICompileUnit(language: DW_LANG_C99, file: !2, isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug, imports: !3)
!2 = !DIFile(filename: "f", directory: "f")
!3 = !{}
!4 = distinct !DICompileUnit(language: DW_LANG_C99, file: !2, isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug, imports: !3)
!5 = distinct !DISubprogram(name: "f", scope: !2, file: !2, line: 1, type: !6, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !4, retainedNodes: !8)
!6 = !DISubroutineType(types: !7)
!7 = !{null}
!8 = !{!9, !9}
!9 = distinct !DIImportedEntity(tag: DW_TAG_imported_declaration, name: "f", scope: !5, entity: !5, file: !2, line: 1)
!10 = !{!9}
