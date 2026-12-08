; Real rustc output: atomics.rs (LLVM 23 oracle).
; ModuleID = 'atomics.5c91e6a457273fe9-cgu.0'
source_filename = "atomics.5c91e6a457273fe9-cgu.0"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

; <atomics::Counter>::load
; Function Attrs: mustprogress norecurse nounwind nonlazybind willreturn uwtable
define noundef i64 @_RNvMCs7WKly6qDaBx_7atomicsNtB2_7Counter4load(ptr nofree noundef nonnull align 8 captures(none) %self) unnamed_addr #0 !dbg !21 !guid !67 {
start:
    #dbg_value(ptr %self, !66, !DIExpression(), !68)
    #dbg_value(i8 4, !69, !DIExpression(), !78)
    #dbg_value(ptr %self, !77, !DIExpression(), !80)
    #dbg_value(ptr %self, !81, !DIExpression(), !88)
    #dbg_value(i8 4, !87, !DIExpression(), !88)
  %0 = load atomic i64, ptr %self seq_cst, align 8, !dbg !90
  ret i64 %0, !dbg !91
}

; <atomics::Counter>::unlock
; Function Attrs: mustprogress norecurse nounwind nonlazybind willreturn uwtable
define void @_RNvMCs7WKly6qDaBx_7atomicsNtB2_7Counter6unlock(ptr nofree noundef nonnull align 8 captures(none) %self) unnamed_addr #0 !dbg !92 !guid !98 {
start:
    #dbg_value(ptr %self, !97, !DIExpression(), !99)
    #dbg_value(i8 0, !100, !DIExpression(), !109)
    #dbg_value(i8 1, !108, !DIExpression(), !109)
    #dbg_value(ptr %self, !107, !DIExpression(DW_OP_plus_uconst, 8, DW_OP_stack_value), !111)
    #dbg_value(ptr %self, !112, !DIExpression(DW_OP_plus_uconst, 8, DW_OP_stack_value), !121)
  %_7 = getelementptr inbounds nuw i8, ptr %self, i64 8, !dbg !123
    #dbg_value(ptr %_7, !124, !DIExpression(), !132)
    #dbg_value(i8 0, !130, !DIExpression(), !132)
    #dbg_value(i8 1, !131, !DIExpression(), !132)
  store atomic i8 0, ptr %_7 release, align 8, !dbg !134
  ret void, !dbg !135
}

; <atomics::Counter>::try_lock
; Function Attrs: mustprogress norecurse nounwind nonlazybind willreturn uwtable
define noundef zeroext i1 @_RNvMCs7WKly6qDaBx_7atomicsNtB2_7Counter8try_lock(ptr nofree noundef nonnull align 8 captures(none) %self) unnamed_addr #0 !dbg !136 !guid !142 {
start:
    #dbg_value(ptr %self, !141, !DIExpression(), !143)
    #dbg_value(i8 0, !144, !DIExpression(), !178)
    #dbg_value(i8 1, !167, !DIExpression(), !178)
    #dbg_value(i8 2, !168, !DIExpression(), !178)
    #dbg_value(i8 0, !169, !DIExpression(), !178)
    #dbg_value(ptr %self, !166, !DIExpression(DW_OP_plus_uconst, 8, DW_OP_stack_value), !180)
    #dbg_value(ptr %self, !181, !DIExpression(DW_OP_plus_uconst, 8, DW_OP_stack_value), !184)
  %_44 = getelementptr inbounds nuw i8, ptr %self, i64 8, !dbg !186
    #dbg_value(ptr %_44, !187, !DIExpression(), !214)
    #dbg_value(i8 0, !207, !DIExpression(), !214)
    #dbg_value(i8 1, !208, !DIExpression(), !214)
    #dbg_value(i8 2, !209, !DIExpression(), !214)
    #dbg_value(i8 0, !210, !DIExpression(), !214)
  %0 = cmpxchg ptr %_44, i8 0, i8 1 acquire monotonic, align 1, !dbg !216
  %1 = extractvalue { i8, i1 } %0, 1, !dbg !216
  ret i1 %1, !dbg !217
}

attributes #0 = { mustprogress norecurse nounwind nonlazybind willreturn uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}
!llvm.dbg.cu = !{!6}

!0 = !{i32 8, !"PIC Level", i32 2}
!1 = !{i32 2, !"RtLibUseGOT", i32 1}
!2 = !{i32 7, !"uwtable", i32 2}
!3 = !{i32 7, !"Dwarf Version", i32 4}
!4 = !{i32 2, !"Debug Info Version", i32 3}
!5 = !{!"rustc version 1.100.0 (0ef1bc386 2026-11-09)"}
!6 = distinct !DICompileUnit(language: DW_LANG_Rust, file: !7, producer: "clang LLVM (rustc version 1.100.0 (0ef1bc386 2026-11-09))", isOptimized: true, runtimeVersion: 0, emissionKind: FullDebug, enums: !8, splitDebugInlining: false, nameTableKind: None)
!7 = !DIFile(filename: "atomics.rs/@/atomics.5c91e6a457273fe9-cgu.0", directory: "/tmp/trackb_programs")
!8 = !{!9}
!9 = !DICompositeType(tag: DW_TAG_enumeration_type, name: "Ordering", scope: !11, file: !10, baseType: !14, size: 8, align: 8, flags: DIFlagEnumClass, elements: !15)
!10 = !DIFile(filename: "<unknown>", directory: "")
!11 = !DINamespace(name: "atomic", scope: !12)
!12 = !DINamespace(name: "sync", scope: !13)
!13 = !DINamespace(name: "core", scope: null)
!14 = !DIBasicType(name: "u8", size: 8, encoding: DW_ATE_unsigned)
!15 = !{!16, !17, !18, !19, !20}
!16 = !DIEnumerator(name: "Relaxed", value: 0, isUnsigned: true)
!17 = !DIEnumerator(name: "Release", value: 1, isUnsigned: true)
!18 = !DIEnumerator(name: "Acquire", value: 2, isUnsigned: true)
!19 = !DIEnumerator(name: "AcqRel", value: 3, isUnsigned: true)
!20 = !DIEnumerator(name: "SeqCst", value: 4, isUnsigned: true)
!21 = distinct !DISubprogram(name: "load", linkageName: "_RNvMCs7WKly6qDaBx_7atomicsNtB2_7Counter4load", scope: !23, file: !22, line: 8, type: !61, scopeLine: 8, flags: DIFlagPrototyped, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !60, declaration: !64, retainedNodes: !65)
!22 = !DIFile(filename: "atomics.rs", directory: "/tmp/trackb_programs", checksumkind: CSK_MD5, checksum: "35e18598597bca8bd77be062862025ea")
!23 = !DICompositeType(tag: DW_TAG_structure_type, name: "Counter", scope: !24, file: !10, size: 128, align: 64, flags: DIFlagPublic, elements: !25, templateParams: !60, identifier: "fd791403f421c236e4074a7d3808ddff")
!24 = !DINamespace(name: "atomics", scope: null)
!25 = !{!26, !43}
!26 = !DIDerivedType(tag: DW_TAG_member, name: "value", scope: !23, file: !10, baseType: !27, size: 64, align: 64, flags: DIFlagPrivate)
!27 = !DICompositeType(tag: DW_TAG_structure_type, name: "Atomic<u64>", scope: !11, file: !10, size: 64, align: 64, flags: DIFlagPublic, elements: !28, templateParams: !39, identifier: "647479492c84876c74dee26dfd0df396")
!28 = !{!29}
!29 = !DIDerivedType(tag: DW_TAG_member, name: "v", scope: !27, file: !10, baseType: !30, size: 64, align: 64, flags: DIFlagPrivate)
!30 = !DICompositeType(tag: DW_TAG_structure_type, name: "UnsafeCell<core::sync::atomic::private::Align8<u64>>", scope: !31, file: !10, size: 64, align: 64, flags: DIFlagPublic, elements: !32, templateParams: !41, identifier: "f9dd3349422b417276d646cd5091fba")
!31 = !DINamespace(name: "cell", scope: !13)
!32 = !{!33}
!33 = !DIDerivedType(tag: DW_TAG_member, name: "value", scope: !30, file: !10, baseType: !34, size: 64, align: 64, flags: DIFlagPrivate)
!34 = !DICompositeType(tag: DW_TAG_structure_type, name: "Align8<u64>", scope: !35, file: !10, size: 64, align: 64, flags: DIFlagPublic, elements: !36, templateParams: !39, identifier: "2a1436848c42bff79f7d23b85df664e9")
!35 = !DINamespace(name: "private", scope: !11)
!36 = !{!37}
!37 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !34, file: !10, baseType: !38, size: 64, align: 64, flags: DIFlagPrivate)
!38 = !DIBasicType(name: "u64", size: 64, encoding: DW_ATE_unsigned)
!39 = !{!40}
!40 = !DITemplateTypeParameter(name: "T", type: !38)
!41 = !{!42}
!42 = !DITemplateTypeParameter(name: "T", type: !34)
!43 = !DIDerivedType(tag: DW_TAG_member, name: "locked", scope: !23, file: !10, baseType: !44, size: 8, align: 8, offset: 64, flags: DIFlagPrivate)
!44 = !DICompositeType(tag: DW_TAG_structure_type, name: "Atomic<bool>", scope: !11, file: !10, size: 8, align: 8, flags: DIFlagPublic, elements: !45, templateParams: !57, identifier: "ac0510edc648fcc6d0dc8bf1f342503c")
!45 = !{!46}
!46 = !DIDerivedType(tag: DW_TAG_member, name: "v", scope: !44, file: !10, baseType: !47, size: 8, align: 8, flags: DIFlagPrivate)
!47 = !DICompositeType(tag: DW_TAG_structure_type, name: "UnsafeCell<core::sync::atomic::private::Align1<u8>>", scope: !31, file: !10, size: 8, align: 8, flags: DIFlagPublic, elements: !48, templateParams: !55, identifier: "39e9a6120898485462589cc90f30ddef")
!48 = !{!49}
!49 = !DIDerivedType(tag: DW_TAG_member, name: "value", scope: !47, file: !10, baseType: !50, size: 8, align: 8, flags: DIFlagPrivate)
!50 = !DICompositeType(tag: DW_TAG_structure_type, name: "Align1<u8>", scope: !35, file: !10, size: 8, align: 8, flags: DIFlagPublic, elements: !51, templateParams: !53, identifier: "5ff6e95e40761b5bf04f2b72cf879c52")
!51 = !{!52}
!52 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !50, file: !10, baseType: !14, size: 8, align: 8, flags: DIFlagPrivate)
!53 = !{!54}
!54 = !DITemplateTypeParameter(name: "T", type: !14)
!55 = !{!56}
!56 = !DITemplateTypeParameter(name: "T", type: !50)
!57 = !{!58}
!58 = !DITemplateTypeParameter(name: "T", type: !59)
!59 = !DIBasicType(name: "bool", size: 8, encoding: DW_ATE_boolean)
!60 = !{}
!61 = !DISubroutineType(types: !62)
!62 = !{!38, !63}
!63 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&atomics::Counter", baseType: !23, size: 64, align: 64, dwarfAddressSpace: 0)
!64 = !DISubprogram(name: "load", linkageName: "_RNvMCs7WKly6qDaBx_7atomicsNtB2_7Counter4load", scope: !23, file: !22, line: 8, type: !61, scopeLine: 8, flags: DIFlagPrototyped, spFlags: DISPFlagOptimized, templateParams: !60)
!65 = !{!66}
!66 = !DILocalVariable(name: "self", arg: 1, scope: !21, file: !22, line: 8, type: !63)
!67 = !{i64 217639100694074791}
!68 = !DILocation(line: 0, scope: !21)
!69 = !DILocalVariable(name: "order", scope: !70, file: !71, line: 3141, type: !9, align: 8)
!70 = distinct !DISubprogram(name: "load", linkageName: "_RNvMsY_NtNtCs8uuN1nrGffB_4core4sync6atomicINtB5_6AtomicyE4load", scope: !27, file: !71, line: 3141, type: !72, scopeLine: 3141, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !60, declaration: !75, retainedNodes: !76)
!71 = !DIFile(filename: "library/core/src/sync/atomic.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "fdefdde8abe8e586cf2a6e25b9352fe4")
!72 = !DISubroutineType(types: !73)
!73 = !{!38, !74, !9}
!74 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&core::sync::atomic::Atomic<u64>", baseType: !27, size: 64, align: 64, dwarfAddressSpace: 0)
!75 = !DISubprogram(name: "load", linkageName: "_RNvMsY_NtNtCs8uuN1nrGffB_4core4sync6atomicINtB5_6AtomicyE4load", scope: !27, file: !71, line: 3141, type: !72, scopeLine: 3141, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !60)
!76 = !{!77, !69}
!77 = !DILocalVariable(name: "self", arg: 1, scope: !70, file: !71, line: 3141, type: !74)
!78 = !DILocation(line: 0, scope: !70, inlinedAt: !79)
!79 = !DILocation(line: 8, column: 44, scope: !21)
!80 = !DILocation(line: 3141, column: 31, scope: !70, inlinedAt: !79)
!81 = !DILocalVariable(name: "dst", arg: 1, scope: !82, file: !71, line: 4315, type: !85)
!82 = distinct !DISubprogram(name: "atomic_load<u64, false>", linkageName: "_RINvNtNtCs8uuN1nrGffB_4core4sync6atomic11atomic_loadyKb0_ECs7WKly6qDaBx_7atomics", scope: !11, file: !71, line: 4315, type: !83, scopeLine: 4315, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !39, retainedNodes: !86)
!83 = !DISubroutineType(types: !84)
!84 = !{!38, !85, !9}
!85 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*const u64", baseType: !38, size: 64, align: 64, dwarfAddressSpace: 0)
!86 = !{!81, !87}
!87 = !DILocalVariable(name: "order", arg: 2, scope: !82, file: !71, line: 4315, type: !9)
!88 = !DILocation(line: 0, scope: !82, inlinedAt: !89)
!89 = distinct !DILocation(line: 3143, column: 26, scope: !70, inlinedAt: !79)
!90 = !DILocation(line: 4321, column: 23, scope: !82, inlinedAt: !89)
!91 = !DILocation(line: 8, column: 68, scope: !21)
!92 = distinct !DISubprogram(name: "unlock", linkageName: "_RNvMCs7WKly6qDaBx_7atomicsNtB2_7Counter6unlock", scope: !23, file: !22, line: 7, type: !93, scopeLine: 7, flags: DIFlagPrototyped, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !60, declaration: !95, retainedNodes: !96)
!93 = !DISubroutineType(types: !94)
!94 = !{null, !63}
!95 = !DISubprogram(name: "unlock", linkageName: "_RNvMCs7WKly6qDaBx_7atomicsNtB2_7Counter6unlock", scope: !23, file: !22, line: 7, type: !93, scopeLine: 7, flags: DIFlagPrototyped, spFlags: DISPFlagOptimized, templateParams: !60)
!96 = !{!97}
!97 = !DILocalVariable(name: "self", arg: 1, scope: !92, file: !22, line: 7, type: !63)
!98 = !{i64 -358323623279501807}
!99 = !DILocation(line: 0, scope: !92)
!100 = !DILocalVariable(name: "val", scope: !101, file: !71, line: 835, type: !59, align: 8)
!101 = distinct !DISubprogram(name: "store", linkageName: "_RNvMs2_NtNtCs8uuN1nrGffB_4core4sync6atomicINtB5_6AtomicbE5store", scope: !44, file: !71, line: 835, type: !102, scopeLine: 835, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !60, declaration: !105, retainedNodes: !106)
!102 = !DISubroutineType(types: !103)
!103 = !{null, !104, !59, !9}
!104 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&core::sync::atomic::Atomic<bool>", baseType: !44, size: 64, align: 64, dwarfAddressSpace: 0)
!105 = !DISubprogram(name: "store", linkageName: "_RNvMs2_NtNtCs8uuN1nrGffB_4core4sync6atomicINtB5_6AtomicbE5store", scope: !44, file: !71, line: 835, type: !102, scopeLine: 835, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !60)
!106 = !{!107, !100, !108}
!107 = !DILocalVariable(name: "self", arg: 1, scope: !101, file: !71, line: 835, type: !104)
!108 = !DILocalVariable(name: "order", scope: !101, file: !71, line: 835, type: !9, align: 8)
!109 = !DILocation(line: 0, scope: !101, inlinedAt: !110)
!110 = !DILocation(line: 7, column: 40, scope: !92)
!111 = !DILocation(line: 835, column: 24, scope: !101, inlinedAt: !110)
!112 = !DILocalVariable(name: "self", arg: 1, scope: !113, file: !114, line: 2434, type: !118)
!113 = distinct !DISubprogram(name: "get<core::sync::atomic::private::Align1<u8>>", linkageName: "_RNvMsX_NtCs8uuN1nrGffB_4core4cellINtB5_10UnsafeCellINtNtNtNtB7_4sync6atomic7private6Align1hEE3getCs7WKly6qDaBx_7atomics", scope: !47, file: !114, line: 2434, type: !115, scopeLine: 2434, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !55, declaration: !119, retainedNodes: !120)
!114 = !DIFile(filename: "library/core/src/cell.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "d881cc8310d2bd79287ee09b1c7935bc")
!115 = !DISubroutineType(types: !116)
!116 = !{!117, !118}
!117 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*mut core::sync::atomic::private::Align1<u8>", baseType: !50, size: 64, align: 64, dwarfAddressSpace: 0)
!118 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&core::cell::UnsafeCell<core::sync::atomic::private::Align1<u8>>", baseType: !47, size: 64, align: 64, dwarfAddressSpace: 0)
!119 = !DISubprogram(name: "get<core::sync::atomic::private::Align1<u8>>", linkageName: "_RNvMsX_NtCs8uuN1nrGffB_4core4cellINtB5_10UnsafeCellINtNtNtNtB7_4sync6atomic7private6Align1hEE3getCs7WKly6qDaBx_7atomics", scope: !47, file: !114, line: 2434, type: !115, scopeLine: 2434, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !55)
!120 = !{!112}
!121 = !DILocation(line: 2434, column: 22, scope: !113, inlinedAt: !122)
!122 = !DILocation(line: 839, column: 60, scope: !101, inlinedAt: !110)
!123 = !DILocation(line: 2437, column: 9, scope: !113, inlinedAt: !122)
!124 = !DILocalVariable(name: "dst", arg: 1, scope: !125, file: !71, line: 4299, type: !128)
!125 = distinct !DISubprogram(name: "atomic_store<u8, false>", linkageName: "_RINvNtNtCs8uuN1nrGffB_4core4sync6atomic12atomic_storehKb0_ECs7WKly6qDaBx_7atomics", scope: !11, file: !71, line: 4299, type: !126, scopeLine: 4299, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !53, retainedNodes: !129)
!126 = !DISubroutineType(types: !127)
!127 = !{null, !128, !14, !9}
!128 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*mut u8", baseType: !14, size: 64, align: 64, dwarfAddressSpace: 0)
!129 = !{!124, !130, !131}
!130 = !DILocalVariable(name: "val", arg: 2, scope: !125, file: !71, line: 4299, type: !14)
!131 = !DILocalVariable(name: "order", arg: 3, scope: !125, file: !71, line: 4299, type: !9)
!132 = !DILocation(line: 0, scope: !125, inlinedAt: !133)
!133 = distinct !DILocation(line: 839, column: 13, scope: !101, inlinedAt: !110)
!134 = !DILocation(line: 4304, column: 24, scope: !125, inlinedAt: !133)
!135 = !DILocation(line: 7, column: 73, scope: !92)
!136 = distinct !DISubprogram(name: "try_lock", linkageName: "_RNvMCs7WKly6qDaBx_7atomicsNtB2_7Counter8try_lock", scope: !23, file: !22, line: 6, type: !137, scopeLine: 6, flags: DIFlagPrototyped, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !60, declaration: !139, retainedNodes: !140)
!137 = !DISubroutineType(types: !138)
!138 = !{!59, !63}
!139 = !DISubprogram(name: "try_lock", linkageName: "_RNvMCs7WKly6qDaBx_7atomicsNtB2_7Counter8try_lock", scope: !23, file: !22, line: 6, type: !137, scopeLine: 6, flags: DIFlagPrototyped, spFlags: DISPFlagOptimized, templateParams: !60)
!140 = !{!141}
!141 = !DILocalVariable(name: "self", arg: 1, scope: !136, file: !22, line: 6, type: !63)
!142 = !{i64 2418128759459476161}
!143 = !DILocation(line: 0, scope: !136)
!144 = !DILocalVariable(name: "current", scope: !145, file: !71, line: 1036, type: !59, align: 8)
!145 = distinct !DISubprogram(name: "compare_exchange", linkageName: "_RNvMs2_NtNtCs8uuN1nrGffB_4core4sync6atomicINtB5_6AtomicbE16compare_exchange", scope: !44, file: !71, line: 1034, type: !146, scopeLine: 1034, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !60, declaration: !164, retainedNodes: !165)
!146 = !DISubroutineType(types: !147)
!147 = !{!148, !104, !59, !59, !9, !9}
!148 = !DICompositeType(tag: DW_TAG_structure_type, name: "Result<bool, bool>", scope: !149, file: !10, size: 16, align: 8, flags: DIFlagPublic, elements: !150, templateParams: !60, identifier: "2878a313f52ce9a681d5708e3df5e591")
!149 = !DINamespace(name: "result", scope: !13)
!150 = !{!151}
!151 = !DICompositeType(tag: DW_TAG_variant_part, scope: !148, file: !10, size: 16, align: 8, elements: !152, templateParams: !60, identifier: "75c9d881d39a8bf5d3e438382fa076c", discriminator: !163)
!152 = !{!153, !159}
!153 = !DIDerivedType(tag: DW_TAG_member, name: "Ok", scope: !151, file: !10, baseType: !154, size: 16, align: 8, extraData: i8 0)
!154 = !DICompositeType(tag: DW_TAG_structure_type, name: "Ok", scope: !148, file: !10, size: 16, align: 8, flags: DIFlagPublic, elements: !155, templateParams: !157, identifier: "f5f9377c429c179e5c735254d7cbc05a")
!155 = !{!156}
!156 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !154, file: !10, baseType: !59, size: 8, align: 8, offset: 8, flags: DIFlagPublic)
!157 = !{!58, !158}
!158 = !DITemplateTypeParameter(name: "E", type: !59)
!159 = !DIDerivedType(tag: DW_TAG_member, name: "Err", scope: !151, file: !10, baseType: !160, size: 16, align: 8, extraData: i8 1)
!160 = !DICompositeType(tag: DW_TAG_structure_type, name: "Err", scope: !148, file: !10, size: 16, align: 8, flags: DIFlagPublic, elements: !161, templateParams: !157, identifier: "8b2f4a572ac398fb3441f90ad69a1f9d")
!161 = !{!162}
!162 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !160, file: !10, baseType: !59, size: 8, align: 8, offset: 8, flags: DIFlagPublic)
!163 = !DIDerivedType(tag: DW_TAG_member, scope: !148, file: !10, baseType: !14, size: 8, align: 8, flags: DIFlagArtificial)
!164 = !DISubprogram(name: "compare_exchange", linkageName: "_RNvMs2_NtNtCs8uuN1nrGffB_4core4sync6atomicINtB5_6AtomicbE16compare_exchange", scope: !44, file: !71, line: 1034, type: !146, scopeLine: 1034, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !60)
!165 = !{!166, !144, !167, !168, !169, !170, !172, !174, !176}
!166 = !DILocalVariable(name: "self", arg: 1, scope: !145, file: !71, line: 1035, type: !104)
!167 = !DILocalVariable(name: "new", scope: !145, file: !71, line: 1037, type: !59, align: 8)
!168 = !DILocalVariable(name: "success", scope: !145, file: !71, line: 1038, type: !9, align: 8)
!169 = !DILocalVariable(name: "failure", scope: !145, file: !71, line: 1039, type: !9, align: 8)
!170 = !DILocalVariable(name: "order", scope: !171, file: !71, line: 1043, type: !9, align: 8)
!171 = distinct !DILexicalBlock(scope: !145, file: !71, line: 1043, column: 13)
!172 = !DILocalVariable(name: "old", scope: !173, file: !71, line: 1057, type: !59, align: 8)
!173 = distinct !DILexicalBlock(scope: !171, file: !71, line: 1057, column: 13)
!174 = !DILocalVariable(name: "x", scope: !175, file: !71, line: 1077, type: !14, align: 8)
!175 = distinct !DILexicalBlock(scope: !145, file: !71, line: 1077, column: 17)
!176 = !DILocalVariable(name: "x", scope: !177, file: !71, line: 1078, type: !14, align: 8)
!177 = distinct !DILexicalBlock(scope: !145, file: !71, line: 1078, column: 17)
!178 = !DILocation(line: 0, scope: !145, inlinedAt: !179)
!179 = !DILocation(line: 6, column: 50, scope: !136)
!180 = !DILocation(line: 1035, column: 9, scope: !145, inlinedAt: !179)
!181 = !DILocalVariable(name: "self", arg: 1, scope: !182, file: !114, line: 2434, type: !118)
!182 = distinct !DISubprogram(name: "get<core::sync::atomic::private::Align1<u8>>", linkageName: "_RNvMsX_NtCs8uuN1nrGffB_4core4cellINtB5_10UnsafeCellINtNtNtNtB7_4sync6atomic7private6Align1hEE3getCs7WKly6qDaBx_7atomics", scope: !47, file: !114, line: 2434, type: !115, scopeLine: 2434, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !55, declaration: !119, retainedNodes: !183)
!183 = !{!181}
!184 = !DILocation(line: 2434, column: 22, scope: !182, inlinedAt: !185)
!185 = !DILocation(line: 1070, column: 28, scope: !145, inlinedAt: !179)
!186 = !DILocation(line: 2437, column: 9, scope: !182, inlinedAt: !185)
!187 = !DILocalVariable(name: "dst", arg: 1, scope: !188, file: !71, line: 4389, type: !128)
!188 = distinct !DISubprogram(name: "atomic_compare_exchange<u8>", linkageName: "_RINvNtNtCs8uuN1nrGffB_4core4sync6atomic23atomic_compare_exchangehECs7WKly6qDaBx_7atomics", scope: !11, file: !71, line: 4388, type: !189, scopeLine: 4388, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !6, templateParams: !53, retainedNodes: !206)
!189 = !DISubroutineType(types: !190)
!190 = !{!191, !128, !14, !14, !9, !9}
!191 = !DICompositeType(tag: DW_TAG_structure_type, name: "Result<u8, u8>", scope: !149, file: !10, size: 16, align: 8, flags: DIFlagPublic, elements: !192, templateParams: !60, identifier: "9646d6fa2e51ade7ddb83af77dc650b5")
!192 = !{!193}
!193 = !DICompositeType(tag: DW_TAG_variant_part, scope: !191, file: !10, size: 16, align: 8, elements: !194, templateParams: !60, identifier: "ce92b58077a23af0f1e496a3d97633ba", discriminator: !205)
!194 = !{!195, !201}
!195 = !DIDerivedType(tag: DW_TAG_member, name: "Ok", scope: !193, file: !10, baseType: !196, size: 16, align: 8, extraData: i8 0)
!196 = !DICompositeType(tag: DW_TAG_structure_type, name: "Ok", scope: !191, file: !10, size: 16, align: 8, flags: DIFlagPublic, elements: !197, templateParams: !199, identifier: "889bff33973cbc24111a26c03c4036f3")
!197 = !{!198}
!198 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !196, file: !10, baseType: !14, size: 8, align: 8, offset: 8, flags: DIFlagPublic)
!199 = !{!54, !200}
!200 = !DITemplateTypeParameter(name: "E", type: !14)
!201 = !DIDerivedType(tag: DW_TAG_member, name: "Err", scope: !193, file: !10, baseType: !202, size: 16, align: 8, extraData: i8 1)
!202 = !DICompositeType(tag: DW_TAG_structure_type, name: "Err", scope: !191, file: !10, size: 16, align: 8, flags: DIFlagPublic, elements: !203, templateParams: !199, identifier: "5f4fd636f8df902fcf8d6f985976744a")
!203 = !{!204}
!204 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !202, file: !10, baseType: !14, size: 8, align: 8, offset: 8, flags: DIFlagPublic)
!205 = !DIDerivedType(tag: DW_TAG_member, scope: !191, file: !10, baseType: !14, size: 8, align: 8, flags: DIFlagArtificial)
!206 = !{!187, !207, !208, !209, !210, !211, !213}
!207 = !DILocalVariable(name: "old", arg: 2, scope: !188, file: !71, line: 4390, type: !14)
!208 = !DILocalVariable(name: "new", arg: 3, scope: !188, file: !71, line: 4391, type: !14)
!209 = !DILocalVariable(name: "success", arg: 4, scope: !188, file: !71, line: 4392, type: !9)
!210 = !DILocalVariable(name: "failure", arg: 5, scope: !188, file: !71, line: 4393, type: !9)
!211 = !DILocalVariable(name: "val", scope: !212, file: !71, line: 4396, type: !14, align: 8)
!212 = distinct !DILexicalBlock(scope: !188, file: !71, line: 4396, column: 5)
!213 = !DILocalVariable(name: "ok", scope: !212, file: !71, line: 4396, type: !59, align: 8)
!214 = !DILocation(line: 0, scope: !188, inlinedAt: !215)
!215 = distinct !DILocation(line: 1069, column: 17, scope: !145, inlinedAt: !179)
!216 = !DILocation(line: 4408, column: 17, scope: !188, inlinedAt: !215)
!217 = !DILocation(line: 6, column: 127, scope: !136)
