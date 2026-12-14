; Real rustc output: traits.rs (LLVM 23 oracle).
; ModuleID = 'traits.d3984dc1998eb2c-cgu.0'
source_filename = "traits.d3984dc1998eb2c-cgu.0"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

@alloc_f652f955c94fff53fc832245e1aaac40 = private unnamed_addr constant [12 x i8] c"\C0\02: \C5 \00\00p\02\00\00", align 1, !guid !0

; traits::total
; Function Attrs: nonlazybind uwtable
define noundef double @_RNvCs18ot9jTmaZs_6traits5total(ptr noalias nofree noundef nonnull readonly align 8 captures(none) %shapes.0, i64 noundef range(i64 0, 576460752303423488) %shapes.1) unnamed_addr #0 personality ptr @rust_eh_personality !dbg !88 !guid !113 {
start:
    #dbg_value(ptr %shapes.0, !112, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !114)
    #dbg_value(i64 %shapes.1, !112, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !114)
    #dbg_value(double -0.000000e+00, !115, !DIExpression(), !165)
    #dbg_declare(ptr poison, !160, !DIExpression(), !186)
    #dbg_value(ptr %shapes.0, !181, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !187)
    #dbg_value(ptr %shapes.0, !172, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !188)
    #dbg_value(ptr %shapes.0, !159, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !165)
    #dbg_value(!DIArgList(ptr %shapes.0, i64 %shapes.1), !181, !DIExpression(DW_OP_LLVM_arg, 0, DW_OP_LLVM_arg, 1, DW_OP_constu, 4, DW_OP_shl, DW_OP_plus, DW_OP_stack_value, DW_OP_LLVM_fragment, 64, 64), !187)
    #dbg_value(!DIArgList(ptr %shapes.0, i64 %shapes.1), !172, !DIExpression(DW_OP_LLVM_arg, 0, DW_OP_LLVM_arg, 1, DW_OP_constu, 4, DW_OP_shl, DW_OP_plus, DW_OP_stack_value, DW_OP_LLVM_fragment, 64, 64), !188)
    #dbg_value(!DIArgList(ptr %shapes.0, i64 %shapes.1), !159, !DIExpression(DW_OP_LLVM_arg, 0, DW_OP_LLVM_arg, 1, DW_OP_constu, 4, DW_OP_shl, DW_OP_plus, DW_OP_stack_value, DW_OP_LLVM_fragment, 64, 64), !165)
    #dbg_value(ptr %shapes.0, !189, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !219)
    #dbg_value(!DIArgList(ptr %shapes.0, i64 %shapes.1), !189, !DIExpression(DW_OP_LLVM_arg, 0, DW_OP_LLVM_arg, 1, DW_OP_constu, 4, DW_OP_shl, DW_OP_plus, DW_OP_stack_value, DW_OP_LLVM_fragment, 64, 64), !219)
    #dbg_value(double -0.000000e+00, !201, !DIExpression(), !219)
    #dbg_declare(ptr poison, !202, !DIExpression(), !221)
    #dbg_value(i64 1, !222, !DIExpression(), !261)
    #dbg_value(!DIArgList(ptr %shapes.0, i64 %shapes.1), !205, !DIExpression(DW_OP_LLVM_arg, 0, DW_OP_LLVM_arg, 1, DW_OP_constu, 4, DW_OP_shl, DW_OP_plus, DW_OP_stack_value), !263)
    #dbg_value(ptr poison, !264, !DIExpression(), !274)
    #dbg_value(ptr poison, !273, !DIExpression(), !276)
  %0 = icmp eq i64 %shapes.1, 0, !dbg !277
  br i1 %0, label %_RINvXs2J_NtNtCs8uuN1nrGffB_4core5slice4iterINtB7_4IterINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EENtNtNtNtBb_4iter6traits8iterator8Iterator4folddNCINvNtNtB24_8adapters3map8map_foldRBQ_ddNCNvB1s_5total0NCINvXs26_NtB22_5accumdNtB3N_3Sum3sumINtB2O_3MapBF_B3o_EE0E0EB1s_.exit, label %bb8.i, !dbg !278

bb8.i:                                            ; preds = %start, %bb8.i
  %i.sroa.0.0.i = phi i64 [ %_27.i, %bb8.i ], [ 0, %start ], !dbg !279
  %acc.sroa.0.0.i = phi double [ %_0.i1.i.i, %bb8.i ], [ -0.000000e+00, %start ], !dbg !219
    #dbg_value(double %acc.sroa.0.0.i, !207, !DIExpression(), !279)
    #dbg_value(i64 %i.sroa.0.0.i, !260, !DIExpression(), !261)
    #dbg_value(i64 %i.sroa.0.0.i, !209, !DIExpression(), !280)
    #dbg_value(ptr %shapes.0, !281, !DIExpression(), !288)
    #dbg_value(i64 %i.sroa.0.0.i, !287, !DIExpression(), !288)
  %_45.i = getelementptr inbounds nuw [16 x i8], ptr %shapes.0, i64 %i.sroa.0.0.i, !dbg !290
  tail call void @llvm.experimental.noalias.scope.decl(metadata !291), !dbg !294
    #dbg_value(double %acc.sroa.0.0.i, !295, !DIExpression(), !307)
    #dbg_value(ptr %_45.i, !301, !DIExpression(), !307)
  tail call void @llvm.experimental.noalias.scope.decl(metadata !309), !dbg !312
    #dbg_value(ptr poison, !313, !DIExpression(), !320)
    #dbg_value(ptr %_45.i, !319, !DIExpression(), !320)
  %_5.0.i.i.i = load ptr, ptr %_45.i, align 8, !dbg !322, !alias.scope !323, !nonnull !103, !noundef !103
  %1 = getelementptr inbounds nuw i8, ptr %_45.i, i64 8, !dbg !322
  %_5.1.i.i.i = load ptr, ptr %1, align 8, !dbg !322, !alias.scope !323, !nonnull !103, !align !324, !noundef !103
  %2 = getelementptr inbounds nuw i8, ptr %_5.1.i.i.i, i64 24, !dbg !322
  %3 = load ptr, ptr %2, align 8, !dbg !322, !invariant.load !103, !noalias !323, !nonnull !103
  %_0.i.i.i = tail call noundef double %3(ptr noundef nonnull %_5.0.i.i.i), !dbg !325, !noalias !323, !inline_history !326
    #dbg_value(ptr poison, !327, !DIExpression(), !335)
    #dbg_value(double %acc.sroa.0.0.i, !333, !DIExpression(), !335)
    #dbg_value(double %_0.i.i.i, !334, !DIExpression(), !335)
  %_0.i1.i.i = fadd double %acc.sroa.0.0.i, %_0.i.i.i, !dbg !337
    #dbg_value(double %_0.i1.i.i, !207, !DIExpression(), !279)
  %_27.i = add nuw nsw i64 %i.sroa.0.0.i, 1, !dbg !338
    #dbg_value(i64 %_27.i, !209, !DIExpression(), !280)
    #dbg_value(i64 %_27.i, !260, !DIExpression(), !261)
  %_28.i = icmp eq i64 %_27.i, %shapes.1, !dbg !339
  br i1 %_28.i, label %_RINvXs2J_NtNtCs8uuN1nrGffB_4core5slice4iterINtB7_4IterINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EENtNtNtNtBb_4iter6traits8iterator8Iterator4folddNCINvNtNtB24_8adapters3map8map_foldRBQ_ddNCNvB1s_5total0NCINvXs26_NtB22_5accumdNtB3N_3Sum3sumINtB2O_3MapBF_B3o_EE0E0EB1s_.exit, label %bb8.i, !dbg !339

_RINvXs2J_NtNtCs8uuN1nrGffB_4core5slice4iterINtB7_4IterINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EENtNtNtNtBb_4iter6traits8iterator8Iterator4folddNCINvNtNtB24_8adapters3map8map_foldRBQ_ddNCNvB1s_5total0NCINvXs26_NtB22_5accumdNtB3N_3Sum3sumINtB2O_3MapBF_B3o_EE0E0EB1s_.exit: ; preds = %bb8.i, %start
  %_0.sroa.0.0.i = phi double [ -0.000000e+00, %start ], [ %_0.i1.i.i, %bb8.i ], !dbg !219
  ret double %_0.sroa.0.0.i, !dbg !340
}

; traits::describe
; Function Attrs: nonlazybind uwtable
define void @_RNvCs18ot9jTmaZs_6traits8describe(ptr dead_on_unwind noalias nofree noundef writable sret([24 x i8]) align 8 captures(none) dereferenceable(24) %value, ptr noundef nonnull %s.0, ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(40) %s.1) unnamed_addr #0 personality ptr @rust_eh_personality !dbg !341 !guid !472 {
start:
  %args1 = alloca [32 x i8], align 8
  %_6 = alloca [8 x i8], align 8
  %_4 = alloca [16 x i8], align 8
    #dbg_value(ptr poison, !473, !DIExpression(), !519)
    #dbg_value(ptr %s.0, !383, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !529)
    #dbg_value(ptr %s.1, !383, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !529)
  call void @llvm.lifetime.start.p0(ptr nonnull %_4), !dbg !530
  %0 = getelementptr inbounds nuw i8, ptr %s.1, i64 32, !dbg !530
  %1 = load ptr, ptr %0, align 8, !dbg !530, !invariant.load !103, !nonnull !103
  %2 = tail call { ptr, i64 } %1(ptr noundef nonnull %s.0), !dbg !531
  %3 = extractvalue { ptr, i64 } %2, 0, !dbg !531
  %4 = extractvalue { ptr, i64 } %2, 1, !dbg !531
  store ptr %3, ptr %_4, align 8, !dbg !531
  %5 = getelementptr inbounds nuw i8, ptr %_4, i64 8, !dbg !531
  store i64 %4, ptr %5, align 8, !dbg !531
    #dbg_value(ptr %_4, !384, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !532)
  call void @llvm.lifetime.start.p0(ptr nonnull %_6), !dbg !533
  %6 = getelementptr inbounds nuw i8, ptr %s.1, i64 24, !dbg !533
  %7 = load ptr, ptr %6, align 8, !dbg !533, !invariant.load !103, !nonnull !103
  %8 = tail call noundef double %7(ptr noundef nonnull %s.0), !dbg !534
  store double %8, ptr %_6, align 8, !dbg !534
    #dbg_value(ptr %_6, !384, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !532)
  call void @llvm.lifetime.start.p0(ptr nonnull %args1), !dbg !535
  store ptr %_4, ptr %args1, align 8, !dbg !535
  %_8.sroa.4.0..sroa_idx = getelementptr inbounds nuw i8, ptr %args1, i64 8, !dbg !535
  store ptr @_RNvXs1i_NtCs8uuN1nrGffB_4core3fmtReNtB6_7Display3fmtCs18ot9jTmaZs_6traits, ptr %_8.sroa.4.0..sroa_idx, align 8, !dbg !535
  %9 = getelementptr inbounds nuw i8, ptr %args1, i64 16, !dbg !535
  store ptr %_6, ptr %9, align 8, !dbg !535
  %_9.sroa.4.0..sroa_idx = getelementptr inbounds nuw i8, ptr %args1, i64 24, !dbg !535
  store ptr @_RNvXs7_NtNtCs8uuN1nrGffB_4core3fmt5floatdNtB7_7Display3fmt, ptr %_9.sroa.4.0..sroa_idx, align 8, !dbg !535
    #dbg_value(ptr @alloc_f652f955c94fff53fc832245e1aaac40, !526, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !536)
    #dbg_value(ptr %args1, !526, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !536)
    #dbg_value(ptr null, !515, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !519)
    #dbg_value(i64 undef, !515, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !519)
    #dbg_value(ptr undef, !473, !DIExpression(), !519)
    #dbg_declare(ptr poison, !516, !DIExpression(), !537)
    #dbg_value(ptr poison, !538, !DIExpression(DW_OP_deref, DW_OP_LLVM_fragment, 0, 64), !543)
; call alloc::fmt::format::format_inner
  call void @_RNvNvNtCs3BN1jqgSbDf_5alloc3fmt6format12format_inner(ptr noalias nofree noundef nonnull sret([24 x i8]) align 8 captures(none) dereferenceable(24) %value, ptr noundef nonnull @alloc_f652f955c94fff53fc832245e1aaac40, ptr noundef nonnull %args1), !dbg !545, !noalias !546
  call void @llvm.lifetime.end.p0(ptr nonnull %args1), !dbg !551
  call void @llvm.lifetime.end.p0(ptr nonnull %_6), !dbg !551
  call void @llvm.lifetime.end.p0(ptr nonnull %_4), !dbg !551
  ret void, !dbg !552
}

; <&str as core::fmt::Display>::fmt
; Function Attrs: nonlazybind uwtable
define internal noundef zeroext i1 @_RNvXs1i_NtCs8uuN1nrGffB_4core3fmtReNtB6_7Display3fmtCs18ot9jTmaZs_6traits(ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(16) %self, ptr noalias nofree noundef align 8 dereferenceable(24) %f) unnamed_addr #0 !dbg !553 !guid !561 {
start:
    #dbg_value(ptr %self, !559, !DIExpression(), !562)
    #dbg_value(ptr %f, !560, !DIExpression(), !562)
  %_3.0 = load ptr, ptr %self, align 8, !dbg !563, !nonnull !103, !noundef !103
  %0 = getelementptr inbounds nuw i8, ptr %self, i64 8, !dbg !563
  %_3.1 = load i64, ptr %0, align 8, !dbg !563, !noundef !103
; call <str as core::fmt::Display>::fmt
  %_0 = tail call noundef zeroext i1 @_RNvXsi_NtCs8uuN1nrGffB_4core3fmteNtB5_7Display3fmt(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) %_3.0, i64 noundef %_3.1, ptr noalias nofree noundef nonnull align 8 dereferenceable(24) %f), !dbg !564
  ret i1 %_0, !dbg !565
}

; Function Attrs: nounwind nonlazybind uwtable
declare noundef range(i32 0, 10) i32 @rust_eh_personality(i32 noundef, i32 noundef, i64 noundef, ptr noundef, ptr noundef) unnamed_addr #1

; Function Attrs: mustprogress nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.start.p0(ptr captures(none)) #2

; Function Attrs: mustprogress nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.end.p0(ptr captures(none)) #2

; alloc::fmt::format::format_inner
; Function Attrs: nonlazybind uwtable
declare void @_RNvNvNtCs3BN1jqgSbDf_5alloc3fmt6format12format_inner(ptr dead_on_unwind noalias nofree noundef writable sret([24 x i8]) align 8 captures(none) dereferenceable(24), ptr noundef nonnull, ptr noundef nonnull) unnamed_addr #0

; <f64 as core::fmt::Display>::fmt
; Function Attrs: nonlazybind uwtable
declare noundef zeroext i1 @_RNvXs7_NtNtCs8uuN1nrGffB_4core3fmt5floatdNtB7_7Display3fmt(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8), ptr noalias nofree noundef align 8 dereferenceable(24)) unnamed_addr #0

; <str as core::fmt::Display>::fmt
; Function Attrs: nonlazybind uwtable
declare noundef zeroext i1 @_RNvXsi_NtCs8uuN1nrGffB_4core3fmteNtB5_7Display3fmt(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance), i64 noundef, ptr noalias nofree noundef align 8 dereferenceable(24)) unnamed_addr #0

; Function Attrs: nocallback nofree nosync nounwind willreturn memory(inaccessiblemem: readwrite)
declare void @llvm.experimental.noalias.scope.decl(metadata) #3

attributes #0 = { nonlazybind uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #1 = { nounwind nonlazybind uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #2 = { mustprogress nocallback nofree nosync nounwind willreturn memory(argmem: readwrite) }
attributes #3 = { nocallback nofree nosync nounwind willreturn memory(inaccessiblemem: readwrite) }

!llvm.module.flags = !{!1, !2, !3, !4, !5}
!llvm.ident = !{!6}
!llvm.dbg.cu = !{!7}

!0 = !{i64 7081743439983278021}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{i32 2, !"RtLibUseGOT", i32 1}
!3 = !{i32 7, !"uwtable", i32 2}
!4 = !{i32 7, !"Dwarf Version", i32 4}
!5 = !{i32 2, !"Debug Info Version", i32 3}
!6 = !{!"rustc version 1.100.0 (0ef1bc386 2026-11-09)"}
!7 = distinct !DICompileUnit(language: DW_LANG_Rust, file: !8, producer: "clang LLVM (rustc version 1.100.0 (0ef1bc386 2026-11-09))", isOptimized: true, runtimeVersion: 0, emissionKind: FullDebug, enums: !9, splitDebugInlining: false, nameTableKind: None)
!8 = !DIFile(filename: "traits.rs/@/traits.d3984dc1998eb2c-cgu.0", directory: "/tmp/trackb_programs")
!9 = !{!10, !81}
!10 = !DICompositeType(tag: DW_TAG_enumeration_type, name: "AlignmentEnum", scope: !12, file: !11, baseType: !15, size: 64, align: 64, flags: DIFlagEnumClass, elements: !16)
!11 = !DIFile(filename: "<unknown>", directory: "")
!12 = !DINamespace(name: "alignment", scope: !13)
!13 = !DINamespace(name: "mem", scope: !14)
!14 = !DINamespace(name: "core", scope: null)
!15 = !DIBasicType(name: "u64", size: 64, encoding: DW_ATE_unsigned)
!16 = !{!17, !18, !19, !20, !21, !22, !23, !24, !25, !26, !27, !28, !29, !30, !31, !32, !33, !34, !35, !36, !37, !38, !39, !40, !41, !42, !43, !44, !45, !46, !47, !48, !49, !50, !51, !52, !53, !54, !55, !56, !57, !58, !59, !60, !61, !62, !63, !64, !65, !66, !67, !68, !69, !70, !71, !72, !73, !74, !75, !76, !77, !78, !79, !80}
!17 = !DIEnumerator(name: "_Align1Shl0", value: 1, isUnsigned: true)
!18 = !DIEnumerator(name: "_Align1Shl1", value: 2, isUnsigned: true)
!19 = !DIEnumerator(name: "_Align1Shl2", value: 4, isUnsigned: true)
!20 = !DIEnumerator(name: "_Align1Shl3", value: 8, isUnsigned: true)
!21 = !DIEnumerator(name: "_Align1Shl4", value: 16, isUnsigned: true)
!22 = !DIEnumerator(name: "_Align1Shl5", value: 32, isUnsigned: true)
!23 = !DIEnumerator(name: "_Align1Shl6", value: 64, isUnsigned: true)
!24 = !DIEnumerator(name: "_Align1Shl7", value: 128, isUnsigned: true)
!25 = !DIEnumerator(name: "_Align1Shl8", value: 256, isUnsigned: true)
!26 = !DIEnumerator(name: "_Align1Shl9", value: 512, isUnsigned: true)
!27 = !DIEnumerator(name: "_Align1Shl10", value: 1024, isUnsigned: true)
!28 = !DIEnumerator(name: "_Align1Shl11", value: 2048, isUnsigned: true)
!29 = !DIEnumerator(name: "_Align1Shl12", value: 4096, isUnsigned: true)
!30 = !DIEnumerator(name: "_Align1Shl13", value: 8192, isUnsigned: true)
!31 = !DIEnumerator(name: "_Align1Shl14", value: 16384, isUnsigned: true)
!32 = !DIEnumerator(name: "_Align1Shl15", value: 32768, isUnsigned: true)
!33 = !DIEnumerator(name: "_Align1Shl16", value: 65536, isUnsigned: true)
!34 = !DIEnumerator(name: "_Align1Shl17", value: 131072, isUnsigned: true)
!35 = !DIEnumerator(name: "_Align1Shl18", value: 262144, isUnsigned: true)
!36 = !DIEnumerator(name: "_Align1Shl19", value: 524288, isUnsigned: true)
!37 = !DIEnumerator(name: "_Align1Shl20", value: 1048576, isUnsigned: true)
!38 = !DIEnumerator(name: "_Align1Shl21", value: 2097152, isUnsigned: true)
!39 = !DIEnumerator(name: "_Align1Shl22", value: 4194304, isUnsigned: true)
!40 = !DIEnumerator(name: "_Align1Shl23", value: 8388608, isUnsigned: true)
!41 = !DIEnumerator(name: "_Align1Shl24", value: 16777216, isUnsigned: true)
!42 = !DIEnumerator(name: "_Align1Shl25", value: 33554432, isUnsigned: true)
!43 = !DIEnumerator(name: "_Align1Shl26", value: 67108864, isUnsigned: true)
!44 = !DIEnumerator(name: "_Align1Shl27", value: 134217728, isUnsigned: true)
!45 = !DIEnumerator(name: "_Align1Shl28", value: 268435456, isUnsigned: true)
!46 = !DIEnumerator(name: "_Align1Shl29", value: 536870912, isUnsigned: true)
!47 = !DIEnumerator(name: "_Align1Shl30", value: 1073741824, isUnsigned: true)
!48 = !DIEnumerator(name: "_Align1Shl31", value: 2147483648, isUnsigned: true)
!49 = !DIEnumerator(name: "_Align1Shl32", value: 4294967296, isUnsigned: true)
!50 = !DIEnumerator(name: "_Align1Shl33", value: 8589934592, isUnsigned: true)
!51 = !DIEnumerator(name: "_Align1Shl34", value: 17179869184, isUnsigned: true)
!52 = !DIEnumerator(name: "_Align1Shl35", value: 34359738368, isUnsigned: true)
!53 = !DIEnumerator(name: "_Align1Shl36", value: 68719476736, isUnsigned: true)
!54 = !DIEnumerator(name: "_Align1Shl37", value: 137438953472, isUnsigned: true)
!55 = !DIEnumerator(name: "_Align1Shl38", value: 274877906944, isUnsigned: true)
!56 = !DIEnumerator(name: "_Align1Shl39", value: 549755813888, isUnsigned: true)
!57 = !DIEnumerator(name: "_Align1Shl40", value: 1099511627776, isUnsigned: true)
!58 = !DIEnumerator(name: "_Align1Shl41", value: 2199023255552, isUnsigned: true)
!59 = !DIEnumerator(name: "_Align1Shl42", value: 4398046511104, isUnsigned: true)
!60 = !DIEnumerator(name: "_Align1Shl43", value: 8796093022208, isUnsigned: true)
!61 = !DIEnumerator(name: "_Align1Shl44", value: 17592186044416, isUnsigned: true)
!62 = !DIEnumerator(name: "_Align1Shl45", value: 35184372088832, isUnsigned: true)
!63 = !DIEnumerator(name: "_Align1Shl46", value: 70368744177664, isUnsigned: true)
!64 = !DIEnumerator(name: "_Align1Shl47", value: 140737488355328, isUnsigned: true)
!65 = !DIEnumerator(name: "_Align1Shl48", value: 281474976710656, isUnsigned: true)
!66 = !DIEnumerator(name: "_Align1Shl49", value: 562949953421312, isUnsigned: true)
!67 = !DIEnumerator(name: "_Align1Shl50", value: 1125899906842624, isUnsigned: true)
!68 = !DIEnumerator(name: "_Align1Shl51", value: 2251799813685248, isUnsigned: true)
!69 = !DIEnumerator(name: "_Align1Shl52", value: 4503599627370496, isUnsigned: true)
!70 = !DIEnumerator(name: "_Align1Shl53", value: 9007199254740992, isUnsigned: true)
!71 = !DIEnumerator(name: "_Align1Shl54", value: 18014398509481984, isUnsigned: true)
!72 = !DIEnumerator(name: "_Align1Shl55", value: 36028797018963968, isUnsigned: true)
!73 = !DIEnumerator(name: "_Align1Shl56", value: 72057594037927936, isUnsigned: true)
!74 = !DIEnumerator(name: "_Align1Shl57", value: 144115188075855872, isUnsigned: true)
!75 = !DIEnumerator(name: "_Align1Shl58", value: 288230376151711744, isUnsigned: true)
!76 = !DIEnumerator(name: "_Align1Shl59", value: 576460752303423488, isUnsigned: true)
!77 = !DIEnumerator(name: "_Align1Shl60", value: 1152921504606846976, isUnsigned: true)
!78 = !DIEnumerator(name: "_Align1Shl61", value: 2305843009213693952, isUnsigned: true)
!79 = !DIEnumerator(name: "_Align1Shl62", value: 4611686018427387904, isUnsigned: true)
!80 = !DIEnumerator(name: "_Align1Shl63", value: 9223372036854775808, isUnsigned: true)
!81 = !DICompositeType(tag: DW_TAG_enumeration_type, name: "AllocInit", scope: !82, file: !11, baseType: !84, size: 8, align: 8, flags: DIFlagEnumClass, elements: !85)
!82 = !DINamespace(name: "raw_vec", scope: !83)
!83 = !DINamespace(name: "alloc", scope: null)
!84 = !DIBasicType(name: "u8", size: 8, encoding: DW_ATE_unsigned)
!85 = !{!86, !87}
!86 = !DIEnumerator(name: "Uninitialized", value: 0, isUnsigned: true)
!87 = !DIEnumerator(name: "Zeroed", value: 1, isUnsigned: true)
!88 = distinct !DISubprogram(name: "total", linkageName: "_RNvCs18ot9jTmaZs_6traits5total", scope: !90, file: !89, line: 6, type: !91, scopeLine: 6, flags: DIFlagPrototyped, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !103, retainedNodes: !111)
!89 = !DIFile(filename: "traits.rs", directory: "/tmp/trackb_programs", checksumkind: CSK_MD5, checksum: "6c3a15973dd4af0d8ca18a04192df351")
!90 = !DINamespace(name: "traits", scope: null)
!91 = !DISubroutineType(types: !92)
!92 = !{!93, !94}
!93 = !DIBasicType(name: "f64", size: 64, encoding: DW_ATE_float)
!94 = !DICompositeType(tag: DW_TAG_structure_type, name: "&[alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>]", file: !11, size: 128, align: 64, elements: !95, templateParams: !103, identifier: "bf456c8e27d841093967b851e52114f5")
!95 = !{!96, !110}
!96 = !DIDerivedType(tag: DW_TAG_member, name: "data_ptr", scope: !94, file: !11, baseType: !97, size: 64, align: 64)
!97 = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: !98, size: 64, align: 64, dwarfAddressSpace: 0)
!98 = !DICompositeType(tag: DW_TAG_structure_type, name: "alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>", file: !11, size: 128, align: 64, elements: !99, templateParams: !103, identifier: "c5f174991360663b49e24ed2b4961cfb")
!99 = !{!100, !104}
!100 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !98, file: !11, baseType: !101, size: 64, align: 64)
!101 = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: !102, size: 64, align: 64, dwarfAddressSpace: 0)
!102 = !DICompositeType(tag: DW_TAG_structure_type, name: "dyn traits::Shape", file: !11, align: 8, elements: !103, identifier: "547c0da6ac34e713ed8202f924992bbe")
!103 = !{}
!104 = !DIDerivedType(tag: DW_TAG_member, name: "vtable", scope: !98, file: !11, baseType: !105, size: 64, align: 64, offset: 64)
!105 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&[usize; 5]", baseType: !106, size: 64, align: 64, dwarfAddressSpace: 0)
!106 = !DICompositeType(tag: DW_TAG_array_type, baseType: !107, size: 320, align: 64, elements: !108)
!107 = !DIBasicType(name: "usize", size: 64, encoding: DW_ATE_unsigned)
!108 = !{!109}
!109 = !DISubrange(count: 5, lowerBound: 0)
!110 = !DIDerivedType(tag: DW_TAG_member, name: "length", scope: !94, file: !11, baseType: !107, size: 64, align: 64, offset: 64)
!111 = !{!112}
!112 = !DILocalVariable(name: "shapes", arg: 1, scope: !88, file: !89, line: 6, type: !94)
!113 = !{i64 5542118285339085301}
!114 = !DILocation(line: 0, scope: !88)
!115 = !DILocalVariable(name: "init", scope: !116, file: !117, line: 124, type: !93, align: 64)
!116 = distinct !DISubprogram(name: "fold<f64, core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}, f64, core::iter::traits::accum::{impl#132}::sum::{closure_env#0}<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>>>", linkageName: "_RINvXs0_NtNtNtCs8uuN1nrGffB_4core4iter8adapters3mapINtB6_3MapINtNtNtBc_5slice4iter4IterINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EENCNvB1Z_5total0ENtNtNtBa_6traits8iterator8Iterator4folddNCINvXs26_NtB2P_5accumdNtB3z_3Sum3sumBN_E0EB1Z_", scope: !118, file: !117, line: 124, type: !122, scopeLine: 124, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !161, retainedNodes: !158)
!117 = !DIFile(filename: "library/core/src/iter/adapters/map.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "4c6778ae80de9d62520e12b61373153e")
!118 = !DINamespace(name: "{impl#2}", scope: !119)
!119 = !DINamespace(name: "map", scope: !120)
!120 = !DINamespace(name: "adapters", scope: !121)
!121 = !DINamespace(name: "iter", scope: !14)
!122 = !DISubroutineType(types: !123)
!123 = !{!93, !124, !93, !153}
!124 = !DICompositeType(tag: DW_TAG_structure_type, name: "Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>", scope: !119, file: !11, size: 128, align: 64, flags: DIFlagPublic, elements: !125, templateParams: !150, identifier: "e367a323e63ca519ae18ae783ffbe129")
!125 = !{!126, !147}
!126 = !DIDerivedType(tag: DW_TAG_member, name: "iter", scope: !124, file: !11, baseType: !127, size: 128, align: 64, flags: DIFlagProtected)
!127 = !DICompositeType(tag: DW_TAG_structure_type, name: "Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>", scope: !128, file: !11, size: 128, align: 64, flags: DIFlagPublic, elements: !130, templateParams: !138, identifier: "6ea82c746baa15deb40ee03254ed6d41")
!128 = !DINamespace(name: "iter", scope: !129)
!129 = !DINamespace(name: "slice", scope: !14)
!130 = !{!131, !140, !141}
!131 = !DIDerivedType(tag: DW_TAG_member, name: "ptr", scope: !127, file: !11, baseType: !132, size: 64, align: 64, flags: DIFlagPrivate)
!132 = !DICompositeType(tag: DW_TAG_structure_type, name: "NonNull<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>", scope: !133, file: !11, size: 64, align: 64, flags: DIFlagPublic, elements: !135, templateParams: !138, identifier: "f2b4039a1a58a0039449eeea6562f76f")
!133 = !DINamespace(name: "non_null", scope: !134)
!134 = !DINamespace(name: "ptr", scope: !14)
!135 = !{!136}
!136 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !132, file: !11, baseType: !137, size: 64, align: 64, flags: DIFlagPrivate)
!137 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*const alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>", baseType: !98, size: 64, align: 64, dwarfAddressSpace: 0)
!138 = !{!139}
!139 = !DITemplateTypeParameter(name: "T", type: !98)
!140 = !DIDerivedType(tag: DW_TAG_member, name: "end_or_len", scope: !127, file: !11, baseType: !137, size: 64, align: 64, offset: 64, flags: DIFlagPrivate)
!141 = !DIDerivedType(tag: DW_TAG_member, name: "_marker", scope: !127, file: !11, baseType: !142, align: 8, offset: 128, flags: DIFlagPrivate)
!142 = !DICompositeType(tag: DW_TAG_structure_type, name: "PhantomData<&alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>", scope: !143, file: !11, align: 8, flags: DIFlagPublic, elements: !103, templateParams: !144, identifier: "3d1bb3a337aba9b089b5352033732592")
!143 = !DINamespace(name: "marker", scope: !14)
!144 = !{!145}
!145 = !DITemplateTypeParameter(name: "T", type: !146)
!146 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>", baseType: !98, size: 64, align: 64, dwarfAddressSpace: 0)
!147 = !DIDerivedType(tag: DW_TAG_member, name: "f", scope: !124, file: !11, baseType: !148, align: 8, offset: 128, flags: DIFlagPrivate)
!148 = !DICompositeType(tag: DW_TAG_structure_type, name: "{closure_env#0}", scope: !149, file: !11, align: 8, elements: !103, identifier: "a951b37a376dc56a1592bda96732a4a4")
!149 = !DINamespace(name: "total", scope: !90)
!150 = !{!151, !152}
!151 = !DITemplateTypeParameter(name: "I", type: !127)
!152 = !DITemplateTypeParameter(name: "F", type: !148)
!153 = !DICompositeType(tag: DW_TAG_structure_type, name: "{closure_env#0}<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>>", scope: !154, file: !11, align: 8, elements: !103, identifier: "14803ba0eb5a0c7328aeb0bc436ef4ce")
!154 = !DINamespace(name: "sum", scope: !155)
!155 = !DINamespace(name: "{impl#132}", scope: !156)
!156 = !DINamespace(name: "accum", scope: !157)
!157 = !DINamespace(name: "traits", scope: !121)
!158 = !{!159, !115, !160}
!159 = !DILocalVariable(name: "self", scope: !116, file: !117, line: 124, type: !124, align: 64)
!160 = !DILocalVariable(name: "g", scope: !116, file: !117, line: 124, type: !153, align: 8)
!161 = !{!162, !151, !152, !163, !164}
!162 = !DITemplateTypeParameter(name: "B", type: !93)
!163 = !DITemplateTypeParameter(name: "Acc", type: !93)
!164 = !DITemplateTypeParameter(name: "G", type: !153)
!165 = !DILocation(line: 0, scope: !116, inlinedAt: !166)
!166 = !DILocation(line: 163, column: 22, scope: !167, inlinedAt: !175)
!167 = distinct !DISubprogram(name: "sum<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>>", linkageName: "_RINvXs26_NtNtNtCs8uuN1nrGffB_4core4iter6traits5accumdNtB7_3Sum3sumINtNtNtBb_8adapters3map3MapINtNtNtBd_5slice4iter4IterINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EENCNvB2v_5total0EEB2v_", scope: !155, file: !168, line: 162, type: !169, scopeLine: 162, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !173, retainedNodes: !171)
!168 = !DIFile(filename: "library/core/src/iter/traits/accum.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "feb1ff9fb1952daa0ee55a4414e2f66e")
!169 = !DISubroutineType(types: !170)
!170 = !{!93, !124}
!171 = !{!172}
!172 = !DILocalVariable(name: "iter", scope: !167, file: !168, line: 162, type: !124, align: 64)
!173 = !{!174}
!174 = !DITemplateTypeParameter(name: "I", type: !124)
!175 = !DILocation(line: 3694, column: 9, scope: !176, inlinedAt: !185)
!176 = distinct !DISubprogram(name: "sum<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>, f64>", linkageName: "_RINvYINtNtNtNtCs8uuN1nrGffB_4core4iter8adapters3map3MapINtNtNtBc_5slice4iter4IterINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EENCNvB1T_5total0ENtNtNtBa_6traits8iterator8Iterator3sumdEB1T_", scope: !178, file: !177, line: 3689, type: !169, scopeLine: 3689, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !182, retainedNodes: !180)
!177 = !DIFile(filename: "library/core/src/iter/traits/iterator.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "589c18f32a3c0560924c67e6c2380905")
!178 = !DINamespace(name: "Iterator", scope: !179)
!179 = !DINamespace(name: "iterator", scope: !157)
!180 = !{!181}
!181 = !DILocalVariable(name: "self", scope: !176, file: !177, line: 3689, type: !124, align: 64)
!182 = !{!183, !184}
!183 = !DITemplateTypeParameter(name: "Self", type: !124)
!184 = !DITemplateTypeParameter(name: "S", type: !93)
!185 = !DILocation(line: 6, column: 82, scope: !88)
!186 = !DILocation(line: 124, column: 38, scope: !116, inlinedAt: !166)
!187 = !DILocation(line: 0, scope: !176, inlinedAt: !185)
!188 = !DILocation(line: 0, scope: !167, inlinedAt: !175)
!189 = !DILocalVariable(name: "self", arg: 1, scope: !190, file: !191, line: 254, type: !127)
!190 = distinct !DISubprogram(name: "fold<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>, f64, core::iter::adapters::map::map_fold::{closure_env#0}<&alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>, f64, f64, traits::total::{closure_env#0}, core::iter::traits::accum::{impl#132}::sum::{closure_env#0}<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>>>>", linkageName: "_RINvXs2J_NtNtCs8uuN1nrGffB_4core5slice4iterINtB7_4IterINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EENtNtNtNtBb_4iter6traits8iterator8Iterator4folddNCINvNtNtB24_8adapters3map8map_foldRBQ_ddNCNvB1s_5total0NCINvXs26_NtB22_5accumdNtB3N_3Sum3sumINtB2O_3MapBF_B3o_EE0E0EB1s_", scope: !192, file: !191, line: 254, type: !193, scopeLine: 254, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !217, retainedNodes: !200)
!191 = !DIFile(filename: "library/core/src/slice/iter/macros.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "526307389b7550baea9ff75b5731c6e9")
!192 = !DINamespace(name: "{impl#171}", scope: !128)
!193 = !DISubroutineType(types: !194)
!194 = !{!93, !127, !93, !195}
!195 = !DICompositeType(tag: DW_TAG_structure_type, name: "{closure_env#0}<&alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>, f64, f64, traits::total::{closure_env#0}, core::iter::traits::accum::{impl#132}::sum::{closure_env#0}<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>>>", scope: !196, file: !11, align: 8, elements: !197, templateParams: !103, identifier: "801a0100c355cd85e23715bd5f251a86")
!196 = !DINamespace(name: "map_fold", scope: !119)
!197 = !{!198, !199}
!198 = !DIDerivedType(tag: DW_TAG_member, name: "g", scope: !195, file: !11, baseType: !153, align: 8)
!199 = !DIDerivedType(tag: DW_TAG_member, name: "f", scope: !195, file: !11, baseType: !148, align: 8)
!200 = !{!189, !201, !202, !203, !205, !207, !209, !211, !213, !215}
!201 = !DILocalVariable(name: "init", arg: 2, scope: !190, file: !191, line: 254, type: !93)
!202 = !DILocalVariable(name: "f", arg: 3, scope: !190, file: !191, line: 254, type: !195)
!203 = !DILocalVariable(name: "len", scope: !204, file: !191, line: 29, type: !107, align: 64)
!204 = distinct !DILexicalBlock(scope: !190, file: !191, line: 29, column: 13)
!205 = !DILocalVariable(name: "end", scope: !206, file: !191, line: 33, type: !132, align: 64)
!206 = distinct !DILexicalBlock(scope: !190, file: !191, line: 33, column: 13)
!207 = !DILocalVariable(name: "acc", scope: !208, file: !191, line: 268, type: !93, align: 64)
!208 = distinct !DILexicalBlock(scope: !190, file: !191, line: 268, column: 17)
!209 = !DILocalVariable(name: "i", scope: !210, file: !191, line: 269, type: !107, align: 64)
!210 = distinct !DILexicalBlock(scope: !208, file: !191, line: 269, column: 17)
!211 = !DILocalVariable(name: "len", scope: !212, file: !191, line: 270, type: !107, align: 64)
!212 = distinct !DILexicalBlock(scope: !210, file: !191, line: 270, column: 17)
!213 = !DILocalVariable(name: "len", scope: !214, file: !191, line: 29, type: !107, align: 64)
!214 = distinct !DILexicalBlock(scope: !210, file: !191, line: 29, column: 13)
!215 = !DILocalVariable(name: "end", scope: !216, file: !191, line: 33, type: !132, align: 64)
!216 = distinct !DILexicalBlock(scope: !210, file: !191, line: 33, column: 13)
!217 = !{!139, !162, !218}
!218 = !DITemplateTypeParameter(name: "F", type: !195)
!219 = !DILocation(line: 0, scope: !190, inlinedAt: !220)
!220 = distinct !DILocation(line: 128, column: 19, scope: !116, inlinedAt: !166)
!221 = !DILocation(line: 254, column: 42, scope: !190, inlinedAt: !220)
!222 = !DILocalVariable(name: "rhs", scope: !223, file: !224, line: 1031, type: !107, align: 64)
!223 = distinct !DISubprogram(name: "unchecked_add", linkageName: "_RNvMs9_NtCs8uuN1nrGffB_4core3numj13unchecked_add", scope: !225, file: !224, line: 1031, type: !227, scopeLine: 1031, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !103, retainedNodes: !259)
!224 = !DIFile(filename: "library/core/src/num/uint_macros.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "3c8c34b1702d7a857393ccdf9a4f21cb")
!225 = !DINamespace(name: "{impl#11}", scope: !226)
!226 = !DINamespace(name: "num", scope: !14)
!227 = !DISubroutineType(types: !228)
!228 = !{!107, !107, !107, !229}
!229 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&core::panic::location::Location", baseType: !230, size: 64, align: 64, dwarfAddressSpace: 0)
!230 = !DICompositeType(tag: DW_TAG_structure_type, name: "Location", scope: !231, file: !11, size: 192, align: 64, flags: DIFlagPublic, elements: !233, templateParams: !103, identifier: "588bb5664add32cf74204f2eb42b0aa2")
!231 = !DINamespace(name: "location", scope: !232)
!232 = !DINamespace(name: "panic", scope: !14)
!233 = !{!234, !248, !250, !251}
!234 = !DIDerivedType(tag: DW_TAG_member, name: "filename", scope: !230, file: !11, baseType: !235, size: 128, align: 64, flags: DIFlagPrivate)
!235 = !DICompositeType(tag: DW_TAG_structure_type, name: "NonNull<str>", scope: !133, file: !11, size: 128, align: 64, flags: DIFlagPublic, elements: !236, templateParams: !243, identifier: "7012e4ff13ebf85c30a422a2888b6a8e")
!236 = !{!237}
!237 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !235, file: !11, baseType: !238, size: 128, align: 64, flags: DIFlagPrivate)
!238 = !DICompositeType(tag: DW_TAG_structure_type, name: "*const str", file: !11, size: 128, align: 64, elements: !239, templateParams: !103, identifier: "9b6c4209945857e804225489e1f89f1")
!239 = !{!240, !242}
!240 = !DIDerivedType(tag: DW_TAG_member, name: "data_ptr", scope: !238, file: !11, baseType: !241, size: 64, align: 64)
!241 = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: !84, size: 64, align: 64, dwarfAddressSpace: 0)
!242 = !DIDerivedType(tag: DW_TAG_member, name: "length", scope: !238, file: !11, baseType: !107, size: 64, align: 64, offset: 64)
!243 = !{!244}
!244 = !DITemplateTypeParameter(name: "T", type: !245)
!245 = !DICompositeType(tag: DW_TAG_array_type, baseType: !84, align: 8, elements: !246)
!246 = !{!247}
!247 = !DISubrange(count: -1, lowerBound: 0)
!248 = !DIDerivedType(tag: DW_TAG_member, name: "line", scope: !230, file: !11, baseType: !249, size: 32, align: 32, offset: 128, flags: DIFlagPrivate)
!249 = !DIBasicType(name: "u32", size: 32, encoding: DW_ATE_unsigned)
!250 = !DIDerivedType(tag: DW_TAG_member, name: "col", scope: !230, file: !11, baseType: !249, size: 32, align: 32, offset: 160, flags: DIFlagPrivate)
!251 = !DIDerivedType(tag: DW_TAG_member, name: "_filename", scope: !230, file: !11, baseType: !252, align: 8, offset: 192, flags: DIFlagPrivate)
!252 = !DICompositeType(tag: DW_TAG_structure_type, name: "PhantomData<&str>", scope: !143, file: !11, align: 8, flags: DIFlagPublic, elements: !103, templateParams: !253, identifier: "efecc9749537fba329bed815bfd8616b")
!253 = !{!254}
!254 = !DITemplateTypeParameter(name: "T", type: !255)
!255 = !DICompositeType(tag: DW_TAG_structure_type, name: "&str", file: !11, size: 128, align: 64, elements: !256, templateParams: !103, identifier: "6fc9dd7daffb1f73292744aea0793200")
!256 = !{!257, !258}
!257 = !DIDerivedType(tag: DW_TAG_member, name: "data_ptr", scope: !255, file: !11, baseType: !241, size: 64, align: 64)
!258 = !DIDerivedType(tag: DW_TAG_member, name: "length", scope: !255, file: !11, baseType: !107, size: 64, align: 64, offset: 64)
!259 = !{!260, !222}
!260 = !DILocalVariable(name: "self", arg: 1, scope: !223, file: !224, line: 1031, type: !107)
!261 = !DILocation(line: 0, scope: !223, inlinedAt: !262)
!262 = distinct !DILocation(line: 278, column: 36, scope: !212, inlinedAt: !220)
!263 = !DILocation(line: 0, scope: !206, inlinedAt: !220)
!264 = !DILocalVariable(name: "self", arg: 1, scope: !265, file: !266, line: 1662, type: !271)
!265 = distinct !DISubprogram(name: "eq<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>", linkageName: "_RNvXsd_NtNtCs8uuN1nrGffB_4core3ptr8non_nullINtB5_7NonNullINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EENtNtB9_3cmp9PartialEq2eqB1v_", scope: !267, file: !266, line: 1662, type: !268, scopeLine: 1662, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !138, retainedNodes: !272)
!266 = !DIFile(filename: "library/core/src/ptr/non_null.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "a3d7be695a9645638043ebcb4226235a")
!267 = !DINamespace(name: "{impl#15}", scope: !133)
!268 = !DISubroutineType(types: !269)
!269 = !{!270, !271, !271}
!270 = !DIBasicType(name: "bool", size: 8, encoding: DW_ATE_boolean)
!271 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&core::ptr::non_null::NonNull<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>", baseType: !132, size: 64, align: 64, dwarfAddressSpace: 0)
!272 = !{!264, !273}
!273 = !DILocalVariable(name: "other", arg: 2, scope: !265, file: !266, line: 1662, type: !271)
!274 = !DILocation(line: 1662, column: 11, scope: !265, inlinedAt: !275)
!275 = distinct !DILocation(line: 44, column: 20, scope: !206, inlinedAt: !220)
!276 = !DILocation(line: 1662, column: 18, scope: !265, inlinedAt: !275)
!277 = !DILocation(line: 1663, column: 9, scope: !265, inlinedAt: !275)
!278 = !DILocation(line: 25, column: 86, scope: !190, inlinedAt: !220)
!279 = !DILocation(line: 0, scope: !208, inlinedAt: !220)
!280 = !DILocation(line: 0, scope: !210, inlinedAt: !220)
!281 = !DILocalVariable(name: "self", arg: 1, scope: !282, file: !266, line: 619, type: !132)
!282 = distinct !DISubprogram(name: "add<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>", linkageName: "_RNvMs1_NtNtCs8uuN1nrGffB_4core3ptr8non_nullINtB5_7NonNullINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EE3addB1v_", scope: !132, file: !266, line: 619, type: !283, scopeLine: 619, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !138, declaration: !285, retainedNodes: !286)
!283 = !DISubroutineType(types: !284)
!284 = !{!132, !132, !107}
!285 = !DISubprogram(name: "add<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>", linkageName: "_RNvMs1_NtNtCs8uuN1nrGffB_4core3ptr8non_nullINtB5_7NonNullINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EE3addB1v_", scope: !132, file: !266, line: 619, type: !283, scopeLine: 619, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !138)
!286 = !{!281, !287}
!287 = !DILocalVariable(name: "count", arg: 2, scope: !282, file: !266, line: 619, type: !107)
!288 = !DILocation(line: 0, scope: !282, inlinedAt: !289)
!289 = distinct !DILocation(line: 274, column: 67, scope: !212, inlinedAt: !220)
!290 = !DILocation(line: 627, column: 28, scope: !282, inlinedAt: !289)
!291 = !{!292}
!292 = distinct !{!292, !293, !"_RNCINvNtNtNtCs8uuN1nrGffB_4core4iter8adapters3map8map_foldRINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EddNCNvB1x_5total0NCINvXs26_NtNtB8_6traits5accumdNtB2t_3Sum3sumINtB4_3MapINtNtNtBa_5slice4iter4IterBV_EB24_EE0E0B1x_: %elt"}
!293 = distinct !{!293, i1 false, !"_RNCINvNtNtNtCs8uuN1nrGffB_4core4iter8adapters3map8map_foldRINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EddNCNvB1x_5total0NCINvXs26_NtNtB8_6traits5accumdNtB2t_3Sum3sumINtB4_3MapINtNtNtBa_5slice4iter4IterBV_EB24_EE0E0B1x_"}
!294 = !DILocation(line: 274, column: 27, scope: !212, inlinedAt: !220)
!295 = !DILocalVariable(name: "acc", arg: 2, scope: !296, file: !117, line: 88, type: !93)
!296 = distinct !DISubprogram(name: "{closure#0}<&alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>, f64, f64, traits::total::{closure_env#0}, core::iter::traits::accum::{impl#132}::sum::{closure_env#0}<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>>>", linkageName: "_RNCINvNtNtNtCs8uuN1nrGffB_4core4iter8adapters3map8map_foldRINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EddNCNvB1x_5total0NCINvXs26_NtNtB8_6traits5accumdNtB2t_3Sum3sumINtB4_3MapINtNtNtBa_5slice4iter4IterBV_EB24_EE0E0B1x_", scope: !196, file: !117, line: 88, type: !297, scopeLine: 88, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !304, retainedNodes: !300)
!297 = !DISubroutineType(types: !298)
!298 = !{!93, !299, !93, !146}
!299 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&mut core::iter::adapters::map::map_fold::{closure_env#0}<&alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>, f64, f64, traits::total::{closure_env#0}, core::iter::traits::accum::{impl#132}::sum::{closure_env#0}<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>>>", baseType: !195, size: 64, align: 64, dwarfAddressSpace: 0)
!300 = !{!295, !301, !302, !303}
!301 = !DILocalVariable(name: "elt", arg: 3, scope: !296, file: !117, line: 88, type: !146)
!302 = !DILocalVariable(name: "g", scope: !296, file: !117, line: 86, type: !153, align: 8)
!303 = !DILocalVariable(name: "f", scope: !296, file: !117, line: 85, type: !148, align: 8)
!304 = !{!145, !162, !163, !305, !306}
!305 = !DITemplateTypeParameter(name: "impl FnMut(T) -> B", type: !148)
!306 = !DITemplateTypeParameter(name: "impl FnMut(Acc, B) -> Acc", type: !153)
!307 = !DILocation(line: 0, scope: !296, inlinedAt: !308)
!308 = distinct !DILocation(line: 274, column: 27, scope: !212, inlinedAt: !220)
!309 = !{!310}
!310 = distinct !{!310, !311, !"_RNCNvCs18ot9jTmaZs_6traits5total0B3_: %s"}
!311 = distinct !{!311, i1 false, !"_RNCNvCs18ot9jTmaZs_6traits5total0B3_"}
!312 = !DILocation(line: 88, column: 28, scope: !296, inlinedAt: !308)
!313 = !DILocalVariable(arg: 1, scope: !314, file: !89, line: 6, type: !317)
!314 = distinct !DISubprogram(name: "{closure#0}", linkageName: "_RNCNvCs18ot9jTmaZs_6traits5total0B3_", scope: !149, file: !89, line: 6, type: !315, scopeLine: 6, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !103, retainedNodes: !318)
!315 = !DISubroutineType(types: !316)
!316 = !{!93, !317, !146}
!317 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&mut traits::total::{closure_env#0}", baseType: !148, size: 64, align: 64, dwarfAddressSpace: 0)
!318 = !{!319, !313}
!319 = !DILocalVariable(name: "s", arg: 2, scope: !314, file: !89, line: 6, type: !146)
!320 = !DILocation(line: 0, scope: !314, inlinedAt: !321)
!321 = distinct !DILocation(line: 88, column: 28, scope: !296, inlinedAt: !308)
!322 = !DILocation(line: 6, column: 72, scope: !314, inlinedAt: !321)
!323 = !{!310, !292}
!324 = !{i64 8}
!325 = !DILocation(line: 6, column: 74, scope: !314, inlinedAt: !321)
!326 = distinct !{null, null, null}
!327 = !DILocalVariable(arg: 1, scope: !328, file: !168, line: 166, type: !331)
!328 = distinct !DISubprogram(name: "{closure#0}<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>>", linkageName: "_RNCINvXs26_NtNtNtCs8uuN1nrGffB_4core4iter6traits5accumdNtB9_3Sum3sumINtNtNtBd_8adapters3map3MapINtNtNtBf_5slice4iter4IterINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtCs18ot9jTmaZs_6traits5ShapeEL_EENCNvB2x_5total0EE0B2x_", scope: !154, file: !168, line: 166, type: !329, scopeLine: 166, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !173, retainedNodes: !332)
!329 = !DISubroutineType(types: !330)
!330 = !{!93, !331, !93, !93}
!331 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&mut core::iter::traits::accum::{impl#132}::sum::{closure_env#0}<core::iter::adapters::map::Map<core::slice::iter::Iter<alloc::boxed::Box<dyn traits::Shape, alloc::alloc::Global>>, traits::total::{closure_env#0}>>", baseType: !153, size: 64, align: 64, dwarfAddressSpace: 0)
!332 = !{!333, !334, !327}
!333 = !DILocalVariable(name: "a", arg: 2, scope: !328, file: !168, line: 166, type: !93)
!334 = !DILocalVariable(name: "b", arg: 3, scope: !328, file: !168, line: 166, type: !93)
!335 = !DILocation(line: 0, scope: !328, inlinedAt: !336)
!336 = distinct !DILocation(line: 88, column: 21, scope: !296, inlinedAt: !308)
!337 = !DILocation(line: 166, column: 28, scope: !328, inlinedAt: !336)
!338 = !DILocation(line: 1043, column: 17, scope: !223, inlinedAt: !262)
!339 = !DILocation(line: 279, column: 24, scope: !212, inlinedAt: !220)
!340 = !DILocation(line: 6, column: 89, scope: !88)
!341 = distinct !DISubprogram(name: "describe", linkageName: "_RNvCs18ot9jTmaZs_6traits8describe", scope: !90, file: !89, line: 7, type: !342, scopeLine: 7, flags: DIFlagPrototyped, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !103, retainedNodes: !382)
!342 = !DISubroutineType(types: !343)
!343 = !{!344, !378}
!344 = !DICompositeType(tag: DW_TAG_structure_type, name: "String", scope: !345, file: !11, size: 192, align: 64, flags: DIFlagPublic, elements: !346, templateParams: !103, identifier: "f13cee0d7484aac590df1e9138775f4")
!345 = !DINamespace(name: "string", scope: !83)
!346 = !{!347}
!347 = !DIDerivedType(tag: DW_TAG_member, name: "vec", scope: !344, file: !11, baseType: !348, size: 192, align: 64, flags: DIFlagPrivate)
!348 = !DICompositeType(tag: DW_TAG_structure_type, name: "Vec<u8, alloc::alloc::Global>", scope: !349, file: !11, size: 192, align: 64, flags: DIFlagPublic, elements: !350, templateParams: !376, identifier: "2101a752b419ac45859c820abe8b3591")
!349 = !DINamespace(name: "vec", scope: !83)
!350 = !{!351, !377}
!351 = !DIDerivedType(tag: DW_TAG_member, name: "buf", scope: !348, file: !11, baseType: !352, size: 128, align: 64, flags: DIFlagPrivate)
!352 = !DICompositeType(tag: DW_TAG_structure_type, name: "RawVec<u8, alloc::alloc::Global>", scope: !82, file: !11, size: 128, align: 64, flags: DIFlagProtected, elements: !353, templateParams: !376, identifier: "ce7ff5ba80b6dbce17a440362803d61d")
!353 = !{!354, !374}
!354 = !DIDerivedType(tag: DW_TAG_member, name: "inner", scope: !352, file: !11, baseType: !355, size: 128, align: 64, flags: DIFlagPrivate)
!355 = !DICompositeType(tag: DW_TAG_structure_type, name: "RawVecInner<alloc::alloc::Global>", scope: !82, file: !11, size: 128, align: 64, flags: DIFlagPrivate, elements: !356, templateParams: !372, identifier: "e770275b0d06f0a5b62ec862133afc1f")
!356 = !{!357, !364, !369}
!357 = !DIDerivedType(tag: DW_TAG_member, name: "ptr", scope: !355, file: !11, baseType: !358, size: 64, align: 64, offset: 64, flags: DIFlagPrivate)
!358 = !DICompositeType(tag: DW_TAG_structure_type, name: "NonNull<u8>", scope: !133, file: !11, size: 64, align: 64, flags: DIFlagPublic, elements: !359, templateParams: !362, identifier: "19a8e7112428bc1efe2b66bd0fc6771")
!359 = !{!360}
!360 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !358, file: !11, baseType: !361, size: 64, align: 64, flags: DIFlagPrivate)
!361 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*const u8", baseType: !84, size: 64, align: 64, dwarfAddressSpace: 0)
!362 = !{!363}
!363 = !DITemplateTypeParameter(name: "T", type: !84)
!364 = !DIDerivedType(tag: DW_TAG_member, name: "cap", scope: !355, file: !11, baseType: !365, size: 64, align: 64, flags: DIFlagPrivate)
!365 = !DICompositeType(tag: DW_TAG_structure_type, name: "UsizeNoHighBit", scope: !366, file: !11, size: 64, align: 64, flags: DIFlagPublic, elements: !367, templateParams: !103, identifier: "c9cb48f6a84edf9e460866c9f31fde02")
!366 = !DINamespace(name: "niche_types", scope: !226)
!367 = !{!368}
!368 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !365, file: !11, baseType: !107, size: 64, align: 64, flags: DIFlagPrivate)
!369 = !DIDerivedType(tag: DW_TAG_member, name: "alloc", scope: !355, file: !11, baseType: !370, align: 8, offset: 128, flags: DIFlagPrivate)
!370 = !DICompositeType(tag: DW_TAG_structure_type, name: "Global", scope: !371, file: !11, align: 8, flags: DIFlagPublic, elements: !103, identifier: "ef04c5ce77e0bfd0ba202f627ccb163")
!371 = !DINamespace(name: "alloc", scope: !83)
!372 = !{!373}
!373 = !DITemplateTypeParameter(name: "A", type: !370)
!374 = !DIDerivedType(tag: DW_TAG_member, name: "_marker", scope: !352, file: !11, baseType: !375, align: 8, offset: 128, flags: DIFlagPrivate)
!375 = !DICompositeType(tag: DW_TAG_structure_type, name: "PhantomData<u8>", scope: !143, file: !11, align: 8, flags: DIFlagPublic, elements: !103, templateParams: !362, identifier: "b478d1f8316decbf22507acbf445e5")
!376 = !{!363, !373}
!377 = !DIDerivedType(tag: DW_TAG_member, name: "len", scope: !348, file: !11, baseType: !107, size: 64, align: 64, offset: 128, flags: DIFlagPrivate)
!378 = !DICompositeType(tag: DW_TAG_structure_type, name: "&dyn traits::Shape", file: !11, size: 128, align: 64, elements: !379, templateParams: !103, identifier: "c45feaca4b3b08cfc66c7a19dbe1c00b")
!379 = !{!380, !381}
!380 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !378, file: !11, baseType: !101, size: 64, align: 64)
!381 = !DIDerivedType(tag: DW_TAG_member, name: "vtable", scope: !378, file: !11, baseType: !105, size: 64, align: 64, offset: 64)
!382 = !{!383, !384, !394}
!383 = !DILocalVariable(name: "s", arg: 1, scope: !341, file: !89, line: 7, type: !378)
!384 = !DILocalVariable(name: "args", scope: !385, file: !89, line: 7, type: !388, align: 64)
!385 = !DILexicalBlockFile(scope: !386, file: !89, discriminator: 0)
!386 = distinct !DILexicalBlock(scope: !341, file: !387, line: 116, column: 33)
!387 = !DIFile(filename: "library/alloc/src/macros.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "b4b705d4060b13c4e98648c3afe7e7ce")
!388 = !DICompositeType(tag: DW_TAG_structure_type, name: "(&&str, &f64)", file: !11, size: 128, align: 64, elements: !389, templateParams: !103, identifier: "7aae48951ee66414d6d47231750f618e")
!389 = !{!390, !392}
!390 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !388, file: !11, baseType: !391, size: 64, align: 64)
!391 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&&str", baseType: !255, size: 64, align: 64, dwarfAddressSpace: 0)
!392 = !DIDerivedType(tag: DW_TAG_member, name: "__1", scope: !388, file: !11, baseType: !393, size: 64, align: 64, offset: 64)
!393 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&f64", baseType: !93, size: 64, align: 64, dwarfAddressSpace: 0)
!394 = !DILocalVariable(name: "args", scope: !395, file: !89, line: 7, type: !397, align: 64)
!395 = !DILexicalBlockFile(scope: !396, file: !89, discriminator: 0)
!396 = distinct !DILexicalBlock(scope: !386, file: !387, line: 116, column: 33)
!397 = !DICompositeType(tag: DW_TAG_array_type, baseType: !398, size: 256, align: 64, elements: !470)
!398 = !DICompositeType(tag: DW_TAG_structure_type, name: "Argument", scope: !399, file: !11, size: 128, align: 64, flags: DIFlagPublic, elements: !401, templateParams: !103, identifier: "12ccef5a6595f6412a1a29dc4c41a008")
!399 = !DINamespace(name: "rt", scope: !400)
!400 = !DINamespace(name: "fmt", scope: !14)
!401 = !{!402}
!402 = !DIDerivedType(tag: DW_TAG_member, name: "ty", scope: !398, file: !11, baseType: !403, size: 128, align: 64, flags: DIFlagPrivate)
!403 = !DICompositeType(tag: DW_TAG_structure_type, name: "ArgumentType", scope: !399, file: !11, size: 128, align: 64, flags: DIFlagPrivate, elements: !404, templateParams: !103, identifier: "6a07173d5c318d601f7f2d93c99d0128")
!404 = !{!405}
!405 = !DICompositeType(tag: DW_TAG_variant_part, scope: !403, file: !11, size: 128, align: 64, elements: !406, templateParams: !103, identifier: "4d5a957a993cbad6c358c2303b3269e2", discriminator: !469)
!406 = !{!407, !465}
!407 = !DIDerivedType(tag: DW_TAG_member, name: "Placeholder", scope: !405, file: !11, baseType: !408, size: 128, align: 64)
!408 = !DICompositeType(tag: DW_TAG_structure_type, name: "Placeholder", scope: !403, file: !11, size: 128, align: 64, flags: DIFlagPrivate, elements: !409, templateParams: !103, identifier: "3d7a416d3eefe89bec612746f09cf06b")
!409 = !{!410, !418, !460}
!410 = !DIDerivedType(tag: DW_TAG_member, name: "value", scope: !408, file: !11, baseType: !411, size: 64, align: 64, flags: DIFlagPrivate)
!411 = !DICompositeType(tag: DW_TAG_structure_type, name: "NonNull<()>", scope: !133, file: !11, size: 64, align: 64, flags: DIFlagPublic, elements: !412, templateParams: !416, identifier: "d27186d4427e1371660df737d6a53e7a")
!412 = !{!413}
!413 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !411, file: !11, baseType: !414, size: 64, align: 64, flags: DIFlagPrivate)
!414 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*const ()", baseType: !415, size: 64, align: 64, dwarfAddressSpace: 0)
!415 = !DIBasicType(name: "()", encoding: DW_ATE_unsigned)
!416 = !{!417}
!417 = !DITemplateTypeParameter(name: "T", type: !415)
!418 = !DIDerivedType(tag: DW_TAG_member, name: "formatter", scope: !408, file: !11, baseType: !419, size: 64, align: 64, offset: 64, flags: DIFlagPrivate)
!419 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "unsafe fn(core::ptr::non_null::NonNull<()>, &mut core::fmt::Formatter) -> core::result::Result<(), core::fmt::Error>", baseType: !420, size: 64, align: 64, dwarfAddressSpace: 0)
!420 = !DISubroutineType(types: !421)
!421 = !{!422, !411, !439}
!422 = !DICompositeType(tag: DW_TAG_structure_type, name: "Result<(), core::fmt::Error>", scope: !423, file: !11, size: 8, align: 8, flags: DIFlagPublic, elements: !424, templateParams: !103, identifier: "5ed73bf3bf8091dd154ab2fd0376eb85")
!423 = !DINamespace(name: "result", scope: !14)
!424 = !{!425}
!425 = !DICompositeType(tag: DW_TAG_variant_part, scope: !422, file: !11, size: 8, align: 8, elements: !426, templateParams: !103, identifier: "1b734c1d0e7684b77d254758ffbee211", discriminator: !438)
!426 = !{!427, !434}
!427 = !DIDerivedType(tag: DW_TAG_member, name: "Ok", scope: !425, file: !11, baseType: !428, size: 8, align: 8, extraData: i8 0)
!428 = !DICompositeType(tag: DW_TAG_structure_type, name: "Ok", scope: !422, file: !11, size: 8, align: 8, flags: DIFlagPublic, elements: !429, templateParams: !431, identifier: "886c82992b0cfc8e87cb01aa4a8f4274")
!429 = !{!430}
!430 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !428, file: !11, baseType: !415, align: 8, offset: 8, flags: DIFlagPublic)
!431 = !{!417, !432}
!432 = !DITemplateTypeParameter(name: "E", type: !433)
!433 = !DICompositeType(tag: DW_TAG_structure_type, name: "Error", scope: !400, file: !11, align: 8, flags: DIFlagPublic, elements: !103, identifier: "c926c430103e44e4958b1fa45ca8bf8a")
!434 = !DIDerivedType(tag: DW_TAG_member, name: "Err", scope: !425, file: !11, baseType: !435, size: 8, align: 8, extraData: i8 1)
!435 = !DICompositeType(tag: DW_TAG_structure_type, name: "Err", scope: !422, file: !11, size: 8, align: 8, flags: DIFlagPublic, elements: !436, templateParams: !431, identifier: "f18f95684cc5e64976584b650dde9866")
!436 = !{!437}
!437 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !435, file: !11, baseType: !433, align: 8, offset: 8, flags: DIFlagPublic)
!438 = !DIDerivedType(tag: DW_TAG_member, scope: !422, file: !11, baseType: !84, size: 8, align: 8, flags: DIFlagArtificial)
!439 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&mut core::fmt::Formatter", baseType: !440, size: 64, align: 64, dwarfAddressSpace: 0)
!440 = !DICompositeType(tag: DW_TAG_structure_type, name: "Formatter", scope: !400, file: !11, size: 192, align: 64, flags: DIFlagPublic, elements: !441, templateParams: !103, identifier: "db035bb555e4e48781c10e91b49bfd0f")
!441 = !{!442, !449}
!442 = !DIDerivedType(tag: DW_TAG_member, name: "options", scope: !440, file: !11, baseType: !443, size: 64, align: 32, offset: 128, flags: DIFlagPrivate)
!443 = !DICompositeType(tag: DW_TAG_structure_type, name: "FormattingOptions", scope: !400, file: !11, size: 64, align: 32, flags: DIFlagPublic, elements: !444, templateParams: !103, identifier: "7ca46e58c906fe834248f49adda7d208")
!444 = !{!445, !446, !448}
!445 = !DIDerivedType(tag: DW_TAG_member, name: "flags", scope: !443, file: !11, baseType: !249, size: 32, align: 32, flags: DIFlagPrivate)
!446 = !DIDerivedType(tag: DW_TAG_member, name: "width", scope: !443, file: !11, baseType: !447, size: 16, align: 16, offset: 32, flags: DIFlagPrivate)
!447 = !DIBasicType(name: "u16", size: 16, encoding: DW_ATE_unsigned)
!448 = !DIDerivedType(tag: DW_TAG_member, name: "precision", scope: !443, file: !11, baseType: !447, size: 16, align: 16, offset: 48, flags: DIFlagPrivate)
!449 = !DIDerivedType(tag: DW_TAG_member, name: "buf", scope: !440, file: !11, baseType: !450, size: 128, align: 64, flags: DIFlagPrivate)
!450 = !DICompositeType(tag: DW_TAG_structure_type, name: "&mut dyn core::fmt::Write", file: !11, size: 128, align: 64, elements: !451, templateParams: !103, identifier: "c9a80691cd1a7aad456f85bb17a2a7c1")
!451 = !{!452, !455}
!452 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !450, file: !11, baseType: !453, size: 64, align: 64)
!453 = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: !454, size: 64, align: 64, dwarfAddressSpace: 0)
!454 = !DICompositeType(tag: DW_TAG_structure_type, name: "dyn core::fmt::Write", file: !11, align: 8, elements: !103, identifier: "c196797c72acb3db8eafce06250420b8")
!455 = !DIDerivedType(tag: DW_TAG_member, name: "vtable", scope: !450, file: !11, baseType: !456, size: 64, align: 64, offset: 64)
!456 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&[usize; 6]", baseType: !457, size: 64, align: 64, dwarfAddressSpace: 0)
!457 = !DICompositeType(tag: DW_TAG_array_type, baseType: !107, size: 384, align: 64, elements: !458)
!458 = !{!459}
!459 = !DISubrange(count: 6, lowerBound: 0)
!460 = !DIDerivedType(tag: DW_TAG_member, name: "_lifetime", scope: !408, file: !11, baseType: !461, align: 8, offset: 128, flags: DIFlagPrivate)
!461 = !DICompositeType(tag: DW_TAG_structure_type, name: "PhantomData<&()>", scope: !143, file: !11, align: 8, flags: DIFlagPublic, elements: !103, templateParams: !462, identifier: "86ffb74e49c7789364c563478c957e20")
!462 = !{!463}
!463 = !DITemplateTypeParameter(name: "T", type: !464)
!464 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&()", baseType: !415, size: 64, align: 64, dwarfAddressSpace: 0)
!465 = !DIDerivedType(tag: DW_TAG_member, name: "Count", scope: !405, file: !11, baseType: !466, size: 128, align: 64, extraData: i64 0)
!466 = !DICompositeType(tag: DW_TAG_structure_type, name: "Count", scope: !403, file: !11, size: 128, align: 64, flags: DIFlagPrivate, elements: !467, templateParams: !103, identifier: "57303ea1684f60c71e22494099eeadff")
!467 = !{!468}
!468 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !466, file: !11, baseType: !447, size: 16, align: 16, offset: 64, flags: DIFlagPrivate)
!469 = !DIDerivedType(tag: DW_TAG_member, scope: !403, file: !11, baseType: !15, size: 64, align: 64, flags: DIFlagArtificial)
!470 = !{!471}
!471 = !DISubrange(count: 2, lowerBound: 0)
!472 = !{i64 6510273753790302132}
!473 = !DILocalVariable(name: "default", arg: 2, scope: !474, file: !475, line: 1271, type: !490)
!474 = distinct !DISubprogram(name: "map_or_else<&str, alloc::string::String, alloc::fmt::format::{closure_env#0}, fn(&str) -> alloc::string::String>", linkageName: "_RINvMNtCs8uuN1nrGffB_4core6optionINtB3_6OptionReE11map_or_elseNtNtCs3BN1jqgSbDf_5alloc6string6StringNCNvNtB12_3fmt6format0NvYeNtNtB12_6borrow7ToOwned8to_ownedECs18ot9jTmaZs_6traits", scope: !476, file: !475, line: 1271, type: !488, scopeLine: 1271, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !510, declaration: !509, retainedNodes: !514)
!475 = !DIFile(filename: "library/core/src/option.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "253323f9af7a84b017b43b8a14338f9b")
!476 = !DICompositeType(tag: DW_TAG_structure_type, name: "Option<&str>", scope: !477, file: !11, size: 128, align: 64, flags: DIFlagPublic, elements: !478, templateParams: !103, identifier: "fed9c6ba27444b9ead621dc8bae965a9")
!477 = !DINamespace(name: "option", scope: !14)
!478 = !{!479}
!479 = !DICompositeType(tag: DW_TAG_variant_part, scope: !476, file: !11, size: 128, align: 64, elements: !480, templateParams: !103, identifier: "a4f1b284a1885c12719674d33058ef28", discriminator: !487)
!480 = !{!481, !483}
!481 = !DIDerivedType(tag: DW_TAG_member, name: "None", scope: !479, file: !11, baseType: !482, size: 128, align: 64, extraData: i64 0)
!482 = !DICompositeType(tag: DW_TAG_structure_type, name: "None", scope: !476, file: !11, size: 128, align: 64, flags: DIFlagPublic, elements: !103, templateParams: !253, identifier: "6d8a01d2dab729fa7474b9549c6d1927")
!483 = !DIDerivedType(tag: DW_TAG_member, name: "Some", scope: !479, file: !11, baseType: !484, size: 128, align: 64)
!484 = !DICompositeType(tag: DW_TAG_structure_type, name: "Some", scope: !476, file: !11, size: 128, align: 64, flags: DIFlagPublic, elements: !485, templateParams: !253, identifier: "34cbb79460846d5b5673142d07b79baf")
!485 = !{!486}
!486 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !484, file: !11, baseType: !255, size: 128, align: 64, flags: DIFlagPublic)
!487 = !DIDerivedType(tag: DW_TAG_member, scope: !476, file: !11, baseType: !15, size: 64, align: 64, flags: DIFlagArtificial)
!488 = !DISubroutineType(types: !489)
!489 = !{!344, !476, !490, !506}
!490 = !DICompositeType(tag: DW_TAG_structure_type, name: "{closure_env#0}", scope: !491, file: !11, size: 64, align: 64, elements: !493, templateParams: !103, identifier: "29ca48ae0f94fe3bc86dc40fc63402bd")
!491 = !DINamespace(name: "format", scope: !492)
!492 = !DINamespace(name: "fmt", scope: !83)
!493 = !{!494}
!494 = !DIDerivedType(tag: DW_TAG_member, name: "_ref__args", scope: !490, file: !11, baseType: !495, size: 64, align: 64)
!495 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&core::fmt::Arguments", baseType: !496, size: 64, align: 64, dwarfAddressSpace: 0)
!496 = !DICompositeType(tag: DW_TAG_structure_type, name: "Arguments", scope: !400, file: !11, size: 128, align: 64, flags: DIFlagPublic, elements: !497, templateParams: !103, identifier: "b7856e20c1a6add6ebd53f99bc238e7a")
!497 = !{!498, !499}
!498 = !DIDerivedType(tag: DW_TAG_member, name: "template", scope: !496, file: !11, baseType: !358, size: 64, align: 64, flags: DIFlagPrivate)
!499 = !DIDerivedType(tag: DW_TAG_member, name: "args", scope: !496, file: !11, baseType: !500, size: 64, align: 64, offset: 64, flags: DIFlagPrivate)
!500 = !DICompositeType(tag: DW_TAG_structure_type, name: "NonNull<core::fmt::rt::Argument>", scope: !133, file: !11, size: 64, align: 64, flags: DIFlagPublic, elements: !501, templateParams: !504, identifier: "3d26732503922bf54f79bcdde2ea3a68")
!501 = !{!502}
!502 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !500, file: !11, baseType: !503, size: 64, align: 64, flags: DIFlagPrivate)
!503 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*const core::fmt::rt::Argument", baseType: !398, size: 64, align: 64, dwarfAddressSpace: 0)
!504 = !{!505}
!505 = !DITemplateTypeParameter(name: "T", type: !398)
!506 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "fn(&str) -> alloc::string::String", baseType: !507, align: 8, dwarfAddressSpace: 0)
!507 = !DISubroutineType(types: !508)
!508 = !{!344, !255}
!509 = !DISubprogram(name: "map_or_else<&str, alloc::string::String, alloc::fmt::format::{closure_env#0}, fn(&str) -> alloc::string::String>", linkageName: "_RINvMNtCs8uuN1nrGffB_4core6optionINtB3_6OptionReE11map_or_elseNtNtCs3BN1jqgSbDf_5alloc6string6StringNCNvNtB12_3fmt6format0NvYeNtNtB12_6borrow7ToOwned8to_ownedECs18ot9jTmaZs_6traits", scope: !476, file: !475, line: 1271, type: !488, scopeLine: 1271, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !510)
!510 = !{!254, !511, !512, !513}
!511 = !DITemplateTypeParameter(name: "U", type: !344)
!512 = !DITemplateTypeParameter(name: "D", type: !490)
!513 = !DITemplateTypeParameter(name: "F", type: !506)
!514 = !{!515, !473, !516, !517}
!515 = !DILocalVariable(name: "self", arg: 1, scope: !474, file: !475, line: 1271, type: !476)
!516 = !DILocalVariable(name: "f", arg: 3, scope: !474, file: !475, line: 1271, type: !506)
!517 = !DILocalVariable(name: "t", scope: !518, file: !475, line: 1277, type: !255, align: 64)
!518 = distinct !DILexicalBlock(scope: !474, file: !475, line: 1277, column: 13)
!519 = !DILocation(line: 0, scope: !474, inlinedAt: !520)
!520 = distinct !DILocation(line: 661, column: 19, scope: !521, inlinedAt: !527)
!521 = distinct !DISubprogram(name: "format", linkageName: "_RNvNtCs3BN1jqgSbDf_5alloc3fmt6format", scope: !492, file: !522, line: 651, type: !523, scopeLine: 651, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !103, retainedNodes: !525)
!522 = !DIFile(filename: "library/alloc/src/fmt.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "ba2e17720c59ad3f04621fc4912cf5e5")
!523 = !DISubroutineType(types: !524)
!524 = !{!344, !496}
!525 = !{!526}
!526 = !DILocalVariable(name: "args", arg: 1, scope: !521, file: !522, line: 651, type: !496)
!527 = !DILocation(line: 7, column: 44, scope: !528)
!528 = !DILexicalBlockFile(scope: !341, file: !89, discriminator: 6)
!529 = !DILocation(line: 0, scope: !341)
!530 = !DILocation(line: 7, column: 65, scope: !341)
!531 = !DILocation(line: 7, column: 67, scope: !341)
!532 = !DILocation(line: 0, scope: !385)
!533 = !DILocation(line: 7, column: 75, scope: !341)
!534 = !DILocation(line: 7, column: 77, scope: !341)
!535 = !DILocation(line: 7, column: 44, scope: !385)
!536 = !DILocation(line: 0, scope: !521, inlinedAt: !527)
!537 = !DILocation(line: 1271, column: 57, scope: !474, inlinedAt: !520)
!538 = !DILocalVariable(name: "args", scope: !539, file: !522, line: 651, type: !496, align: 64)
!539 = distinct !DISubprogram(name: "{closure#0}", linkageName: "_RNCNvNtCs3BN1jqgSbDf_5alloc3fmt6format0Cs18ot9jTmaZs_6traits", scope: !491, file: !522, line: 661, type: !540, scopeLine: 661, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !103, retainedNodes: !542)
!540 = !DISubroutineType(types: !541)
!541 = !{!344, !490}
!542 = !{!538}
!543 = !DILocation(line: 0, scope: !539, inlinedAt: !544)
!544 = distinct !DILocation(line: 1278, column: 21, scope: !474, inlinedAt: !520)
!545 = !DILocation(line: 661, column: 34, scope: !539, inlinedAt: !544)
!546 = !{!547, !549}
!547 = distinct !{!547, !548, !"_RNCNvNtCs3BN1jqgSbDf_5alloc3fmt6format0Cs18ot9jTmaZs_6traits: %_1"}
!548 = distinct !{!548, i1 false, !"_RNCNvNtCs3BN1jqgSbDf_5alloc3fmt6format0Cs18ot9jTmaZs_6traits"}
!549 = distinct !{!549, !550, !"_RINvMNtCs8uuN1nrGffB_4core6optionINtB3_6OptionReE11map_or_elseNtNtCs3BN1jqgSbDf_5alloc6string6StringNCNvNtB12_3fmt6format0NvYeNtNtB12_6borrow7ToOwned8to_ownedECs18ot9jTmaZs_6traits: %default"}
!550 = distinct !{!550, i1 false, !"_RINvMNtCs8uuN1nrGffB_4core6optionINtB3_6OptionReE11map_or_elseNtNtCs3BN1jqgSbDf_5alloc6string6StringNCNvNtB12_3fmt6format0NvYeNtNtB12_6borrow7ToOwned8to_ownedECs18ot9jTmaZs_6traits"}
!551 = !DILocation(line: 7, column: 44, scope: !341)
!552 = !DILocation(line: 7, column: 86, scope: !341)
!553 = distinct !DISubprogram(name: "fmt<str>", linkageName: "_RNvXs1i_NtCs8uuN1nrGffB_4core3fmtReNtB6_7Display3fmtCs18ot9jTmaZs_6traits", scope: !555, file: !554, line: 2872, type: !556, scopeLine: 2872, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !7, templateParams: !243, retainedNodes: !558)
!554 = !DIFile(filename: "library/core/src/fmt/mod.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "f19788270d78182625d5c6ea0539bfc2")
!555 = !DINamespace(name: "{impl#82}", scope: !400)
!556 = !DISubroutineType(types: !557)
!557 = !{!422, !391, !439}
!558 = !{!559, !560}
!559 = !DILocalVariable(name: "self", arg: 1, scope: !553, file: !554, line: 2872, type: !391)
!560 = !DILocalVariable(name: "f", arg: 2, scope: !553, file: !554, line: 2872, type: !439)
!561 = !{i64 425645875122631998}
!562 = !DILocation(line: 0, scope: !553)
!563 = !DILocation(line: 2872, column: 71, scope: !553)
!564 = !DILocation(line: 2872, column: 62, scope: !553)
!565 = !DILocation(line: 2872, column: 84, scope: !553)
