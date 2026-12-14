; Real rustc output: async_bin.rs (LLVM 23 oracle).
; ModuleID = 'async_bin.f902e8da46760ef8-cgu.0'
source_filename = "async_bin.f902e8da46760ef8-cgu.0"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

@vtable.0 = private constant <{ [24 x i8], ptr, ptr, ptr }> <{ [24 x i8] c"\00\00\00\00\00\00\00\00\08\00\00\00\00\00\00\00\08\00\00\00\00\00\00\00", ptr @_RNSNvYNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0INtNtNtCs8uuN1nrGffB_4core3ops8function6FnOnceuE9call_once6vtableCslntRu3qlL6K_9async_bin, ptr @_RNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0CslntRu3qlL6K_9async_bin, ptr @_RNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0CslntRu3qlL6K_9async_bin }>, align 8, !dbg !0, !guid !24
@alloc_61247b90e1706a3f65e71312b599d3d1 = private unnamed_addr constant [4 x i8] c"\C0\01\0A\00", align 1, !guid !25
@__rustc_debug_gdb_scripts_section__ = linkonce_odr unnamed_addr constant [34 x i8] c"\01gdb_load_rust_pretty_printers.py\00", section ".debug_gdb_scripts", align 1, !guid !26

; std::rt::lang_start::<()>
; Function Attrs: nonlazybind uwtable
define hidden noundef i64 @_RINvNtCsh0g7Hz38UNf_3std2rt10lang_startuECslntRu3qlL6K_9async_bin(ptr noundef nonnull %main, i64 noundef %argc, ptr noundef %argv, i8 noundef %sigpipe) unnamed_addr #0 !dbg !37 !guid !52 {
start:
  %_7 = alloca [8 x i8], align 8
    #dbg_value(ptr %main, !46, !DIExpression(), !53)
    #dbg_value(i64 %argc, !47, !DIExpression(), !53)
    #dbg_value(ptr %argv, !48, !DIExpression(), !53)
    #dbg_value(i8 %sigpipe, !49, !DIExpression(), !53)
  call void @llvm.lifetime.start.p0(ptr nonnull %_7), !dbg !54
  store ptr %main, ptr %_7, align 8, !dbg !54
; call std::rt::lang_start_internal
  %_0 = call noundef i64 @_RNvNtCsh0g7Hz38UNf_3std2rt19lang_start_internal(ptr noundef nonnull %_7, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(48) @vtable.0, i64 noundef %argc, ptr noundef %argv, i8 noundef %sigpipe), !dbg !55
  call void @llvm.lifetime.end.p0(ptr nonnull %_7), !dbg !56
  ret i64 %_0, !dbg !57
}

; std::sys::backtrace::__rust_begin_short_backtrace::<fn(), ()>
; Function Attrs: noinline nonlazybind uwtable
define internal fastcc void @_RINvNtNtCsh0g7Hz38UNf_3std3sys9backtrace28___rust_begin_short_backtraceFEuuECslntRu3qlL6K_9async_bin(ptr nofree noundef nonnull readonly captures(none) %f) unnamed_addr #1 !dbg !58 !guid !70 {
start:
    #dbg_declare(ptr poison, !66, !DIExpression(), !71)
    #dbg_value(ptr %f, !65, !DIExpression(), !72)
    #dbg_declare(ptr poison, !73, !DIExpression(), !81)
    #dbg_value(ptr %f, !83, !DIExpression(), !94)
    #dbg_declare(ptr poison, !90, !DIExpression(), !96)
  tail call void %f(), !dbg !96, !inline_history !97
  tail call void asm sideeffect "", "~{memory}"() #6, !dbg !98, !srcloc !99
  ret void, !dbg !100
}

; std::rt::lang_start::<()>::{closure#0}
; Function Attrs: inlinehint nonlazybind uwtable
define internal noundef i32 @_RNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0CslntRu3qlL6K_9async_bin(ptr noalias nofree noundef readonly align 8 captures(none) dereferenceable(8) %_1) unnamed_addr #2 !dbg !101 !guid !108 {
start:
    #dbg_value(ptr %_1, !107, !DIExpression(DW_OP_deref), !109)
  %_4 = load ptr, ptr %_1, align 8, !dbg !110, !nonnull !23, !noundef !23
; call std::sys::backtrace::__rust_begin_short_backtrace::<fn(), ()>
  tail call fastcc void @_RINvNtNtCsh0g7Hz38UNf_3std3sys9backtrace28___rust_begin_short_backtraceFEuuECslntRu3qlL6K_9async_bin(ptr noundef nonnull %_4), !dbg !111
  ret i32 0, !dbg !112
}

; <std::rt::lang_start<()>::{closure#0} as core::ops::function::FnOnce<()>>::call_once::{shim:vtable#0}
; Function Attrs: inlinehint nonlazybind uwtable
define internal noundef i32 @_RNSNvYNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0INtNtNtCs8uuN1nrGffB_4core3ops8function6FnOnceuE9call_once6vtableCslntRu3qlL6K_9async_bin(ptr nofree noundef readonly captures(none) %_1) unnamed_addr #2 personality ptr @rust_eh_personality !dbg !113 !guid !122 {
start:
    #dbg_value(ptr %_1, !118, !DIExpression(), !123)
    #dbg_declare(ptr poison, !119, !DIExpression(), !124)
  %0 = load ptr, ptr %_1, align 8, !dbg !124, !nonnull !23, !noundef !23
    #dbg_value(ptr %0, !107, !DIExpression(), !125)
    #dbg_value(ptr %0, !131, !DIExpression(), !134)
    #dbg_declare(ptr poison, !132, !DIExpression(), !135)
    #dbg_value(ptr undef, !107, !DIExpression(DW_OP_deref), !125)
; call std::sys::backtrace::__rust_begin_short_backtrace::<fn(), ()>
  tail call fastcc void @_RINvNtNtCsh0g7Hz38UNf_3std3sys9backtrace28___rust_begin_short_backtraceFEuuECslntRu3qlL6K_9async_bin(ptr noundef nonnull readonly %0), !dbg !136, !noalias !137
  ret i32 0, !dbg !124
}

; async_bin::main
; Function Attrs: nonlazybind uwtable
define hidden void @_RNvCslntRu3qlL6K_9async_bin4main() unnamed_addr #0 personality ptr @rust_eh_personality !dbg !140 !guid !231 {
_RINvCslntRu3qlL6K_9async_bin8block_onNCNvB2_5chain0EB2_.exit:
  %args = alloca [16 x i8], align 8
  %_4 = alloca [8 x i8], align 8
  call void @llvm.lifetime.start.p0(ptr nonnull %_4), !dbg !232
  store i64 8, ptr %_4, align 8, !dbg !232
    #dbg_value(ptr %_4, !144, !DIExpression(), !233)
  call void @llvm.lifetime.start.p0(ptr nonnull %args), !dbg !234
  store ptr %_4, ptr %args, align 8, !dbg !234
  %_7.sroa.4.0..sroa_idx = getelementptr inbounds nuw i8, ptr %args, i64 8, !dbg !234
  store ptr @_RNvXsd_NtNtNtCs8uuN1nrGffB_4core3fmt3num3impyNtB9_7Display3fmt, ptr %_7.sroa.4.0..sroa_idx, align 8, !dbg !234
; call std::io::stdio::_print
  call void @_RNvNtNtCsh0g7Hz38UNf_3std2io5stdio6__print(ptr noundef nonnull @alloc_61247b90e1706a3f65e71312b599d3d1, ptr noundef nonnull %args), !dbg !235
  call void @llvm.lifetime.end.p0(ptr nonnull %args), !dbg !235
  call void @llvm.lifetime.end.p0(ptr nonnull %_4), !dbg !235
  ret void, !dbg !236
}

; Function Attrs: nounwind nonlazybind uwtable
declare noundef range(i32 0, 10) i32 @rust_eh_personality(i32 noundef, i32 noundef, i64 noundef, ptr noundef, ptr noundef) unnamed_addr #3

; Function Attrs: mustprogress nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.start.p0(ptr captures(none)) #4

; Function Attrs: mustprogress nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.end.p0(ptr captures(none)) #4

; std::rt::lang_start_internal
; Function Attrs: nonlazybind uwtable
declare noundef i64 @_RNvNtCsh0g7Hz38UNf_3std2rt19lang_start_internal(ptr noundef nonnull, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(48), i64 noundef, ptr noundef, i8 noundef) unnamed_addr #0

; <u64 as core::fmt::Display>::fmt
; Function Attrs: nonlazybind uwtable
declare noundef zeroext i1 @_RNvXsd_NtNtNtCs8uuN1nrGffB_4core3fmt3num3impyNtB9_7Display3fmt(ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(8), ptr noalias nofree noundef align 8 dereferenceable(24)) unnamed_addr #0

; std::io::stdio::_print
; Function Attrs: nonlazybind uwtable
declare void @_RNvNtNtCsh0g7Hz38UNf_3std2io5stdio6__print(ptr noundef nonnull, ptr noundef nonnull) unnamed_addr #0

; Function Attrs: nonlazybind
define noundef i32 @main(i32 %0, ptr %1) unnamed_addr #5 !guid !237 {
top:
  %_7.i = alloca [8 x i8], align 8
  %2 = load volatile i8, ptr @__rustc_debug_gdb_scripts_section__, align 1
  %3 = sext i32 %0 to i64
    #dbg_value(ptr @_RNvCslntRu3qlL6K_9async_bin4main, !46, !DIExpression(), !53)
    #dbg_value(i64 %3, !47, !DIExpression(), !53)
    #dbg_value(ptr %1, !48, !DIExpression(), !53)
    #dbg_value(i8 0, !49, !DIExpression(), !53)
  call void @llvm.lifetime.start.p0(ptr nonnull %_7.i), !dbg !54
  store ptr @_RNvCslntRu3qlL6K_9async_bin4main, ptr %_7.i, align 8, !dbg !54
; call std::rt::lang_start_internal
  %_0.i = call noundef i64 @_RNvNtCsh0g7Hz38UNf_3std2rt19lang_start_internal(ptr noundef nonnull %_7.i, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(48) @vtable.0, i64 noundef %3, ptr noundef %1, i8 noundef 0), !dbg !55
  call void @llvm.lifetime.end.p0(ptr nonnull %_7.i), !dbg !56
  %4 = trunc i64 %_0.i to i32
  ret i32 %4
}

attributes #0 = { nonlazybind uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #1 = { noinline nonlazybind uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #2 = { inlinehint nonlazybind uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #3 = { nounwind nonlazybind uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #4 = { mustprogress nocallback nofree nosync nounwind willreturn memory(argmem: readwrite) }
attributes #5 = { nonlazybind "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #6 = { nounwind }

!llvm.module.flags = !{!27, !28, !29, !30, !31, !32}
!llvm.ident = !{!33}
!llvm.dbg.cu = !{!34}

!0 = !DIGlobalVariableExpression(var: !1, expr: !DIExpression())
!1 = distinct !DIGlobalVariable(name: "<std::rt::lang_start::{closure_env#0}<()> as core::ops::function::Fn<()>>::{vtable}", scope: null, file: !2, type: !3, isLocal: true, isDefinition: true)
!2 = !DIFile(filename: "<unknown>", directory: "")
!3 = !DICompositeType(tag: DW_TAG_structure_type, name: "<std::rt::lang_start::{closure_env#0}<()> as core::ops::function::Fn<()>>::{vtable_type}", file: !2, size: 384, align: 64, flags: DIFlagArtificial, elements: !4, vtableHolder: !14, templateParams: !23, identifier: "9f0eb03072e8201c8da0e94657815828")
!4 = !{!5, !8, !10, !11, !12, !13}
!5 = !DIDerivedType(tag: DW_TAG_member, name: "drop_in_place", scope: !3, file: !2, baseType: !6, size: 64, align: 64)
!6 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*const ()", baseType: !7, size: 64, align: 64, dwarfAddressSpace: 0)
!7 = !DIBasicType(name: "()", encoding: DW_ATE_unsigned)
!8 = !DIDerivedType(tag: DW_TAG_member, name: "size", scope: !3, file: !2, baseType: !9, size: 64, align: 64, offset: 64)
!9 = !DIBasicType(name: "usize", size: 64, encoding: DW_ATE_unsigned)
!10 = !DIDerivedType(tag: DW_TAG_member, name: "align", scope: !3, file: !2, baseType: !9, size: 64, align: 64, offset: 128)
!11 = !DIDerivedType(tag: DW_TAG_member, name: "__method3", scope: !3, file: !2, baseType: !6, size: 64, align: 64, offset: 192)
!12 = !DIDerivedType(tag: DW_TAG_member, name: "__method4", scope: !3, file: !2, baseType: !6, size: 64, align: 64, offset: 256)
!13 = !DIDerivedType(tag: DW_TAG_member, name: "__method5", scope: !3, file: !2, baseType: !6, size: 64, align: 64, offset: 320)
!14 = !DICompositeType(tag: DW_TAG_structure_type, name: "{closure_env#0}<()>", scope: !15, file: !2, size: 64, align: 64, elements: !18, templateParams: !23, identifier: "5526a7a673459a73cfdfd5995ed397e6")
!15 = !DINamespace(name: "lang_start", scope: !16)
!16 = !DINamespace(name: "rt", scope: !17)
!17 = !DINamespace(name: "std", scope: null)
!18 = !{!19}
!19 = !DIDerivedType(tag: DW_TAG_member, name: "main", scope: !14, file: !2, baseType: !20, size: 64, align: 64)
!20 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "fn()", baseType: !21, size: 64, align: 64, dwarfAddressSpace: 0)
!21 = !DISubroutineType(types: !22)
!22 = !{null}
!23 = !{}
!24 = !{i64 -8554359724232363775}
!25 = !{i64 8325261516322346875}
!26 = !{i64 -6971401179101347155}
!27 = !{i32 8, !"PIC Level", i32 2}
!28 = !{i32 7, !"PIE Level", i32 2}
!29 = !{i32 2, !"RtLibUseGOT", i32 1}
!30 = !{i32 7, !"uwtable", i32 2}
!31 = !{i32 7, !"Dwarf Version", i32 4}
!32 = !{i32 2, !"Debug Info Version", i32 3}
!33 = !{!"rustc version 1.100.0 (0ef1bc386 2026-11-09)"}
!34 = distinct !DICompileUnit(language: DW_LANG_Rust, file: !35, producer: "clang LLVM (rustc version 1.100.0 (0ef1bc386 2026-11-09))", isOptimized: true, runtimeVersion: 0, emissionKind: FullDebug, globals: !36, splitDebugInlining: false, nameTableKind: None)
!35 = !DIFile(filename: "async_bin.rs/@/async_bin.f902e8da46760ef8-cgu.0", directory: "/tmp/trackb_programs")
!36 = !{!0}
!37 = distinct !DISubprogram(name: "lang_start<()>", linkageName: "_RINvNtCsh0g7Hz38UNf_3std2rt10lang_startuECslntRu3qlL6K_9async_bin", scope: !16, file: !38, line: 199, type: !39, scopeLine: 199, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !34, templateParams: !50, retainedNodes: !45)
!38 = !DIFile(filename: "library/std/src/rt.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "1ca814dd8a8df910f905fe83b6bafc35")
!39 = !DISubroutineType(types: !40)
!40 = !{!41, !20, !41, !42, !44}
!41 = !DIBasicType(name: "isize", size: 64, encoding: DW_ATE_signed)
!42 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*const *const u8", baseType: !43, size: 64, align: 64, dwarfAddressSpace: 0)
!43 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*const u8", baseType: !44, size: 64, align: 64, dwarfAddressSpace: 0)
!44 = !DIBasicType(name: "u8", size: 8, encoding: DW_ATE_unsigned)
!45 = !{!46, !47, !48, !49}
!46 = !DILocalVariable(name: "main", arg: 1, scope: !37, file: !38, line: 200, type: !20)
!47 = !DILocalVariable(name: "argc", arg: 2, scope: !37, file: !38, line: 201, type: !41)
!48 = !DILocalVariable(name: "argv", arg: 3, scope: !37, file: !38, line: 202, type: !42)
!49 = !DILocalVariable(name: "sigpipe", arg: 4, scope: !37, file: !38, line: 203, type: !44)
!50 = !{!51}
!51 = !DITemplateTypeParameter(name: "T", type: !7)
!52 = !{i64 181300140142967940}
!53 = !DILocation(line: 0, scope: !37)
!54 = !DILocation(line: 206, column: 10, scope: !37)
!55 = !DILocation(line: 205, column: 5, scope: !37)
!56 = !DILocation(line: 210, column: 5, scope: !37)
!57 = !DILocation(line: 211, column: 2, scope: !37)
!58 = distinct !DISubprogram(name: "__rust_begin_short_backtrace<fn(), ()>", linkageName: "_RINvNtNtCsh0g7Hz38UNf_3std3sys9backtrace28___rust_begin_short_backtraceFEuuECslntRu3qlL6K_9async_bin", scope: !60, file: !59, line: 162, type: !62, scopeLine: 162, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !34, templateParams: !68, retainedNodes: !64)
!59 = !DIFile(filename: "library/std/src/sys/backtrace.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "0469076862be40bd9e65965440a24fae")
!60 = !DINamespace(name: "backtrace", scope: !61)
!61 = !DINamespace(name: "sys", scope: !17)
!62 = !DISubroutineType(types: !63)
!63 = !{null, !20}
!64 = !{!65, !66}
!65 = !DILocalVariable(name: "f", arg: 1, scope: !58, file: !59, line: 162, type: !20)
!66 = !DILocalVariable(name: "result", scope: !67, file: !59, line: 166, type: !7, align: 8)
!67 = distinct !DILexicalBlock(scope: !58, file: !59, line: 166, column: 5)
!68 = !{!69, !51}
!69 = !DITemplateTypeParameter(name: "F", type: !20)
!70 = !{i64 -191800754425918626}
!71 = !DILocation(line: 166, column: 9, scope: !67)
!72 = !DILocation(line: 0, scope: !58)
!73 = !DILocalVariable(name: "dummy", scope: !74, file: !75, line: 490, type: !7, align: 8)
!74 = distinct !DISubprogram(name: "black_box<()>", linkageName: "_RINvNtCs8uuN1nrGffB_4core4hint9black_boxuECslntRu3qlL6K_9async_bin", scope: !76, file: !75, line: 490, type: !78, scopeLine: 490, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !34, templateParams: !50, retainedNodes: !80)
!75 = !DIFile(filename: "library/core/src/hint.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "720ecb12dbf1a304509abd161627e0e2")
!76 = !DINamespace(name: "hint", scope: !77)
!77 = !DINamespace(name: "core", scope: null)
!78 = !DISubroutineType(types: !79)
!79 = !{null, !7}
!80 = !{!73}
!81 = !DILocation(line: 490, column: 27, scope: !74, inlinedAt: !82)
!82 = !DILocation(line: 169, column: 5, scope: !67)
!83 = !DILocalVariable(arg: 1, scope: !84, file: !85, line: 250, type: !20)
!84 = distinct !DISubprogram(name: "call_once<fn(), ()>", linkageName: "_RNvYFEuINtNtNtCs8uuN1nrGffB_4core3ops8function6FnOnceuE9call_onceCslntRu3qlL6K_9async_bin", scope: !86, file: !85, line: 250, type: !62, scopeLine: 250, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !34, templateParams: !91, retainedNodes: !89)
!85 = !DIFile(filename: "library/core/src/ops/function.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "5fd63130e402556f5b2ba11cb847a9a0")
!86 = !DINamespace(name: "FnOnce", scope: !87)
!87 = !DINamespace(name: "function", scope: !88)
!88 = !DINamespace(name: "ops", scope: !77)
!89 = !{!83, !90}
!90 = !DILocalVariable(arg: 2, scope: !84, file: !85, line: 250, type: !7)
!91 = !{!92, !93}
!92 = !DITemplateTypeParameter(name: "Self", type: !20)
!93 = !DITemplateTypeParameter(name: "Args", type: !7)
!94 = !DILocation(line: 0, scope: !84, inlinedAt: !95)
!95 = distinct !DILocation(line: 166, column: 18, scope: !58)
!96 = !DILocation(line: 250, column: 5, scope: !84, inlinedAt: !95)
!97 = distinct !{null}
!98 = !DILocation(line: 491, column: 5, scope: !74, inlinedAt: !82)
!99 = !{i64 10943361924391115}
!100 = !DILocation(line: 172, column: 2, scope: !58)
!101 = distinct !DISubprogram(name: "{closure#0}<()>", linkageName: "_RNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0CslntRu3qlL6K_9async_bin", scope: !15, file: !38, line: 206, type: !102, scopeLine: 206, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !34, templateParams: !50, retainedNodes: !106)
!102 = !DISubroutineType(types: !103)
!103 = !{!104, !105}
!104 = !DIBasicType(name: "i32", size: 32, encoding: DW_ATE_signed)
!105 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&std::rt::lang_start::{closure_env#0}<()>", baseType: !14, size: 64, align: 64, dwarfAddressSpace: 0)
!106 = !{!107}
!107 = !DILocalVariable(name: "main", scope: !101, file: !38, line: 200, type: !20, align: 64)
!108 = !{i64 -6046738000435638445}
!109 = !DILocation(line: 0, scope: !101)
!110 = !DILocation(line: 206, column: 70, scope: !101)
!111 = !DILocation(line: 206, column: 18, scope: !101)
!112 = !DILocation(line: 206, column: 93, scope: !101)
!113 = distinct !DISubprogram(name: "call_once<std::rt::lang_start::{closure_env#0}<()>, ()>", linkageName: "_RNSNvYNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0INtNtNtCs8uuN1nrGffB_4core3ops8function6FnOnceuE9call_once6vtableCslntRu3qlL6K_9async_bin", scope: !86, file: !85, line: 250, type: !114, scopeLine: 250, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !34, templateParams: !120, retainedNodes: !117)
!114 = !DISubroutineType(types: !115)
!115 = !{!104, !116}
!116 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*mut std::rt::lang_start::{closure_env#0}<()>", baseType: !14, size: 64, align: 64, dwarfAddressSpace: 0)
!117 = !{!118, !119}
!118 = !DILocalVariable(arg: 1, scope: !113, file: !85, line: 250, type: !116)
!119 = !DILocalVariable(arg: 2, scope: !113, file: !85, line: 250, type: !7)
!120 = !{!121, !93}
!121 = !DITemplateTypeParameter(name: "Self", type: !14)
!122 = !{i64 1184429450574931615}
!123 = !DILocation(line: 0, scope: !113)
!124 = !DILocation(line: 250, column: 5, scope: !113)
!125 = !DILocation(line: 0, scope: !101, inlinedAt: !126)
!126 = distinct !DILocation(line: 250, column: 5, scope: !127, inlinedAt: !133)
!127 = distinct !DISubprogram(name: "call_once<std::rt::lang_start::{closure_env#0}<()>, ()>", linkageName: "_RNvYNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0INtNtNtCs8uuN1nrGffB_4core3ops8function6FnOnceuE9call_onceCslntRu3qlL6K_9async_bin", scope: !86, file: !85, line: 250, type: !128, scopeLine: 250, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !34, templateParams: !120, retainedNodes: !130)
!128 = !DISubroutineType(types: !129)
!129 = !{!104, !14}
!130 = !{!131, !132}
!131 = !DILocalVariable(arg: 1, scope: !127, file: !85, line: 250, type: !14)
!132 = !DILocalVariable(arg: 2, scope: !127, file: !85, line: 250, type: !7)
!133 = distinct !DILocation(line: 250, column: 5, scope: !113)
!134 = !DILocation(line: 0, scope: !127, inlinedAt: !133)
!135 = !DILocation(line: 250, column: 5, scope: !127, inlinedAt: !133)
!136 = !DILocation(line: 206, column: 18, scope: !101, inlinedAt: !126)
!137 = !{!138}
!138 = distinct !{!138, !139, !"_RNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0CslntRu3qlL6K_9async_bin: %_1"}
!139 = distinct !{!139, i1 false, !"_RNCINvNtCsh0g7Hz38UNf_3std2rt10lang_startuE0CslntRu3qlL6K_9async_bin"}
!140 = distinct !DISubprogram(name: "main", linkageName: "_RNvCslntRu3qlL6K_9async_bin4main", scope: !142, file: !141, line: 20, type: !21, scopeLine: 20, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized | DISPFlagMainSubprogram, unit: !34, templateParams: !23, retainedNodes: !143)
!141 = !DIFile(filename: "async_bin.rs", directory: "/tmp/trackb_programs", checksumkind: CSK_MD5, checksum: "2e3f0936a8d829fbac80450710365ef2")
!142 = !DINamespace(name: "async_bin", scope: null)
!143 = !{!144, !153}
!144 = !DILocalVariable(name: "args", scope: !145, file: !141, line: 20, type: !148, align: 64)
!145 = !DILexicalBlockFile(scope: !146, file: !141, discriminator: 0)
!146 = distinct !DILexicalBlock(scope: !140, file: !147, line: 148, column: 28)
!147 = !DIFile(filename: "library/std/src/macros.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "2da795cca9929b416fe81779263e01a7")
!148 = !DICompositeType(tag: DW_TAG_structure_type, name: "(&u64)", file: !2, size: 64, align: 64, elements: !149, templateParams: !23, identifier: "b964588b8452eb82b8bee47fd7a08b1e")
!149 = !{!150}
!150 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !148, file: !2, baseType: !151, size: 64, align: 64)
!151 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&u64", baseType: !152, size: 64, align: 64, dwarfAddressSpace: 0)
!152 = !DIBasicType(name: "u64", size: 64, encoding: DW_ATE_unsigned)
!153 = !DILocalVariable(name: "args", scope: !154, file: !141, line: 20, type: !156, align: 64)
!154 = !DILexicalBlockFile(scope: !155, file: !141, discriminator: 0)
!155 = distinct !DILexicalBlock(scope: !146, file: !147, line: 148, column: 28)
!156 = !DICompositeType(tag: DW_TAG_array_type, baseType: !157, size: 128, align: 64, elements: !229)
!157 = !DICompositeType(tag: DW_TAG_structure_type, name: "Argument", scope: !158, file: !2, size: 128, align: 64, flags: DIFlagPublic, elements: !160, templateParams: !23, identifier: "12ccef5a6595f6412a1a29dc4c41a008")
!158 = !DINamespace(name: "rt", scope: !159)
!159 = !DINamespace(name: "fmt", scope: !77)
!160 = !{!161}
!161 = !DIDerivedType(tag: DW_TAG_member, name: "ty", scope: !157, file: !2, baseType: !162, size: 128, align: 64, flags: DIFlagPrivate)
!162 = !DICompositeType(tag: DW_TAG_structure_type, name: "ArgumentType", scope: !158, file: !2, size: 128, align: 64, flags: DIFlagPrivate, elements: !163, templateParams: !23, identifier: "6a07173d5c318d601f7f2d93c99d0128")
!163 = !{!164}
!164 = !DICompositeType(tag: DW_TAG_variant_part, scope: !162, file: !2, size: 128, align: 64, elements: !165, templateParams: !23, identifier: "4d5a957a993cbad6c358c2303b3269e2", discriminator: !228)
!165 = !{!166, !224}
!166 = !DIDerivedType(tag: DW_TAG_member, name: "Placeholder", scope: !164, file: !2, baseType: !167, size: 128, align: 64)
!167 = !DICompositeType(tag: DW_TAG_structure_type, name: "Placeholder", scope: !162, file: !2, size: 128, align: 64, flags: DIFlagPrivate, elements: !168, templateParams: !23, identifier: "3d7a416d3eefe89bec612746f09cf06b")
!168 = !{!169, !175, !218}
!169 = !DIDerivedType(tag: DW_TAG_member, name: "value", scope: !167, file: !2, baseType: !170, size: 64, align: 64, flags: DIFlagPrivate)
!170 = !DICompositeType(tag: DW_TAG_structure_type, name: "NonNull<()>", scope: !171, file: !2, size: 64, align: 64, flags: DIFlagPublic, elements: !173, templateParams: !50, identifier: "d27186d4427e1371660df737d6a53e7a")
!171 = !DINamespace(name: "non_null", scope: !172)
!172 = !DINamespace(name: "ptr", scope: !77)
!173 = !{!174}
!174 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !170, file: !2, baseType: !6, size: 64, align: 64, flags: DIFlagPrivate)
!175 = !DIDerivedType(tag: DW_TAG_member, name: "formatter", scope: !167, file: !2, baseType: !176, size: 64, align: 64, offset: 64, flags: DIFlagPrivate)
!176 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "unsafe fn(core::ptr::non_null::NonNull<()>, &mut core::fmt::Formatter) -> core::result::Result<(), core::fmt::Error>", baseType: !177, size: 64, align: 64, dwarfAddressSpace: 0)
!177 = !DISubroutineType(types: !178)
!178 = !{!179, !170, !196}
!179 = !DICompositeType(tag: DW_TAG_structure_type, name: "Result<(), core::fmt::Error>", scope: !180, file: !2, size: 8, align: 8, flags: DIFlagPublic, elements: !181, templateParams: !23, identifier: "5ed73bf3bf8091dd154ab2fd0376eb85")
!180 = !DINamespace(name: "result", scope: !77)
!181 = !{!182}
!182 = !DICompositeType(tag: DW_TAG_variant_part, scope: !179, file: !2, size: 8, align: 8, elements: !183, templateParams: !23, identifier: "1b734c1d0e7684b77d254758ffbee211", discriminator: !195)
!183 = !{!184, !191}
!184 = !DIDerivedType(tag: DW_TAG_member, name: "Ok", scope: !182, file: !2, baseType: !185, size: 8, align: 8, extraData: i8 0)
!185 = !DICompositeType(tag: DW_TAG_structure_type, name: "Ok", scope: !179, file: !2, size: 8, align: 8, flags: DIFlagPublic, elements: !186, templateParams: !188, identifier: "886c82992b0cfc8e87cb01aa4a8f4274")
!186 = !{!187}
!187 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !185, file: !2, baseType: !7, align: 8, offset: 8, flags: DIFlagPublic)
!188 = !{!51, !189}
!189 = !DITemplateTypeParameter(name: "E", type: !190)
!190 = !DICompositeType(tag: DW_TAG_structure_type, name: "Error", scope: !159, file: !2, align: 8, flags: DIFlagPublic, elements: !23, identifier: "c926c430103e44e4958b1fa45ca8bf8a")
!191 = !DIDerivedType(tag: DW_TAG_member, name: "Err", scope: !182, file: !2, baseType: !192, size: 8, align: 8, extraData: i8 1)
!192 = !DICompositeType(tag: DW_TAG_structure_type, name: "Err", scope: !179, file: !2, size: 8, align: 8, flags: DIFlagPublic, elements: !193, templateParams: !188, identifier: "f18f95684cc5e64976584b650dde9866")
!193 = !{!194}
!194 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !192, file: !2, baseType: !190, align: 8, offset: 8, flags: DIFlagPublic)
!195 = !DIDerivedType(tag: DW_TAG_member, scope: !179, file: !2, baseType: !44, size: 8, align: 8, flags: DIFlagArtificial)
!196 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&mut core::fmt::Formatter", baseType: !197, size: 64, align: 64, dwarfAddressSpace: 0)
!197 = !DICompositeType(tag: DW_TAG_structure_type, name: "Formatter", scope: !159, file: !2, size: 192, align: 64, flags: DIFlagPublic, elements: !198, templateParams: !23, identifier: "db035bb555e4e48781c10e91b49bfd0f")
!198 = !{!199, !207}
!199 = !DIDerivedType(tag: DW_TAG_member, name: "options", scope: !197, file: !2, baseType: !200, size: 64, align: 32, offset: 128, flags: DIFlagPrivate)
!200 = !DICompositeType(tag: DW_TAG_structure_type, name: "FormattingOptions", scope: !159, file: !2, size: 64, align: 32, flags: DIFlagPublic, elements: !201, templateParams: !23, identifier: "7ca46e58c906fe834248f49adda7d208")
!201 = !{!202, !204, !206}
!202 = !DIDerivedType(tag: DW_TAG_member, name: "flags", scope: !200, file: !2, baseType: !203, size: 32, align: 32, flags: DIFlagPrivate)
!203 = !DIBasicType(name: "u32", size: 32, encoding: DW_ATE_unsigned)
!204 = !DIDerivedType(tag: DW_TAG_member, name: "width", scope: !200, file: !2, baseType: !205, size: 16, align: 16, offset: 32, flags: DIFlagPrivate)
!205 = !DIBasicType(name: "u16", size: 16, encoding: DW_ATE_unsigned)
!206 = !DIDerivedType(tag: DW_TAG_member, name: "precision", scope: !200, file: !2, baseType: !205, size: 16, align: 16, offset: 48, flags: DIFlagPrivate)
!207 = !DIDerivedType(tag: DW_TAG_member, name: "buf", scope: !197, file: !2, baseType: !208, size: 128, align: 64, flags: DIFlagPrivate)
!208 = !DICompositeType(tag: DW_TAG_structure_type, name: "&mut dyn core::fmt::Write", file: !2, size: 128, align: 64, elements: !209, templateParams: !23, identifier: "c9a80691cd1a7aad456f85bb17a2a7c1")
!209 = !{!210, !213}
!210 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !208, file: !2, baseType: !211, size: 64, align: 64)
!211 = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: !212, size: 64, align: 64, dwarfAddressSpace: 0)
!212 = !DICompositeType(tag: DW_TAG_structure_type, name: "dyn core::fmt::Write", file: !2, align: 8, elements: !23, identifier: "c196797c72acb3db8eafce06250420b8")
!213 = !DIDerivedType(tag: DW_TAG_member, name: "vtable", scope: !208, file: !2, baseType: !214, size: 64, align: 64, offset: 64)
!214 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&[usize; 6]", baseType: !215, size: 64, align: 64, dwarfAddressSpace: 0)
!215 = !DICompositeType(tag: DW_TAG_array_type, baseType: !9, size: 384, align: 64, elements: !216)
!216 = !{!217}
!217 = !DISubrange(count: 6, lowerBound: 0)
!218 = !DIDerivedType(tag: DW_TAG_member, name: "_lifetime", scope: !167, file: !2, baseType: !219, align: 8, offset: 128, flags: DIFlagPrivate)
!219 = !DICompositeType(tag: DW_TAG_structure_type, name: "PhantomData<&()>", scope: !220, file: !2, align: 8, flags: DIFlagPublic, elements: !23, templateParams: !221, identifier: "86ffb74e49c7789364c563478c957e20")
!220 = !DINamespace(name: "marker", scope: !77)
!221 = !{!222}
!222 = !DITemplateTypeParameter(name: "T", type: !223)
!223 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&()", baseType: !7, size: 64, align: 64, dwarfAddressSpace: 0)
!224 = !DIDerivedType(tag: DW_TAG_member, name: "Count", scope: !164, file: !2, baseType: !225, size: 128, align: 64, extraData: i64 0)
!225 = !DICompositeType(tag: DW_TAG_structure_type, name: "Count", scope: !162, file: !2, size: 128, align: 64, flags: DIFlagPrivate, elements: !226, templateParams: !23, identifier: "57303ea1684f60c71e22494099eeadff")
!226 = !{!227}
!227 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !225, file: !2, baseType: !205, size: 16, align: 16, offset: 64, flags: DIFlagPrivate)
!228 = !DIDerivedType(tag: DW_TAG_member, scope: !162, file: !2, baseType: !152, size: 64, align: 64, flags: DIFlagArtificial)
!229 = !{!230}
!230 = !DISubrange(count: 1, lowerBound: 0)
!231 = !{i64 -1593682615019322783}
!232 = !DILocation(line: 20, column: 28, scope: !140)
!233 = !DILocation(line: 0, scope: !145)
!234 = !DILocation(line: 20, column: 13, scope: !145)
!235 = !DILocation(line: 20, column: 13, scope: !140)
!236 = !DILocation(line: 20, column: 50, scope: !140)
!237 = !{i64 -2624081020897602054}
