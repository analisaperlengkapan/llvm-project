; Real rustc output: panic.rs (LLVM 23 oracle).
; ModuleID = 'panic.725ffe56ae203408-cgu.0'
source_filename = "panic.725ffe56ae203408-cgu.0"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

@alloc_b2ab089463b3204f475de9eb72187fa4 = private unnamed_addr constant [13 x i8] c"negative: {x}", align 1, !guid !0
@alloc_101d42e2b444de35562ea10e54c640c0 = private unnamed_addr constant [9 x i8] c"panic.rs\00", align 1, !guid !1
@alloc_3cc3aa40543b3e75492a6032fa0d8d16 = private unnamed_addr constant <{ ptr, [16 x i8] }> <{ ptr @alloc_101d42e2b444de35562ea10e54c640c0, [16 x i8] c"\08\00\00\00\00\00\00\00\02\00\00\000\00\00\00" }>, align 8, !guid !2

; panic::maybe_panic
; Function Attrs: nonlazybind uwtable
define noundef range(i64 0, -1) i64 @_RNvCs9OOy2j2R2Tk_5panic11maybe_panic(i64 noundef %x) unnamed_addr #0 !dbg !83 !guid !92 {
start:
    #dbg_value(i64 %x, !90, !DIExpression(), !93)
  %_2 = icmp slt i64 %x, 0, !dbg !94
  br i1 %_2, label %bb1, label %bb2, !dbg !94, !prof !95

bb2:                                              ; preds = %start
  %_0 = shl nuw i64 %x, 1, !dbg !96
  ret i64 %_0, !dbg !97

bb1:                                              ; preds = %start
; call std::panicking::begin_panic::<&str>
  tail call void @_RINvNtCsh0g7Hz38UNf_3std9panicking11begin_panicReEB4_(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_b2ab089463b3204f475de9eb72187fa4, i64 noundef 13, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24) @alloc_3cc3aa40543b3e75492a6032fa0d8d16) #7, !dbg !98
  unreachable, !dbg !98
}

; panic::nested
; Function Attrs: nonlazybind uwtable
define noundef i64 @_RNvCs9OOy2j2R2Tk_5panic6nested(i64 noundef %x) unnamed_addr #0 !dbg !99 !guid !102 {
start:
    #dbg_value(i64 %x, !101, !DIExpression(), !103)
    #dbg_value(i64 -1, !104, !DIExpression(), !132)
; call panic::guarded
  %0 = tail call { i64, i64 } @_RNvCs9OOy2j2R2Tk_5panic7guarded(i64 noundef %x), !dbg !134
  %1 = extractvalue { i64, i64 } %0, 0, !dbg !134
    #dbg_value(i64 %1, !129, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !132)
    #dbg_value(i64 poison, !129, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !132)
  %2 = trunc nuw i64 %1 to i1, !dbg !135
  %3 = extractvalue { i64, i64 } %0, 1, !dbg !135
  %t.sroa.0.0 = select i1 %2, i64 -1, i64 %3, !dbg !135
  ret i64 %t.sroa.0.0, !dbg !136
}

; panic::guarded
; Function Attrs: nonlazybind uwtable
define { i64, i64 } @_RNvCs9OOy2j2R2Tk_5panic7guarded(i64 noundef %0) unnamed_addr #0 personality ptr @rust_eh_personality !dbg !137 !guid !142 {
start:
    #dbg_value(ptr poison, !143, !DIExpression(), !199)
    #dbg_value(ptr poison, !143, !DIExpression(), !244)
    #dbg_value(ptr poison, !204, !DIExpression(), !246)
    #dbg_value(ptr poison, !247, !DIExpression(), !294)
    #dbg_value(ptr poison, !311, !DIExpression(), !318)
    #dbg_value(i64 %0, !141, !DIExpression(), !319)
    #dbg_declare(ptr poison, !239, !DIExpression(), !320)
    #dbg_value(ptr poison, !309, !DIExpression(), !321)
    #dbg_value(ptr poison, !301, !DIExpression(), !322)
    #dbg_value(ptr poison, !302, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !323)
    #dbg_value(ptr undef, !311, !DIExpression(), !318)
    #dbg_value(ptr poison, !316, !DIExpression(), !324)
    #dbg_value(ptr poison, !325, !DIExpression(), !336)
    #dbg_declare(ptr poison, !333, !DIExpression(), !338)
    #dbg_declare(ptr poison, !332, !DIExpression(), !338)
    #dbg_value(ptr poison, !339, !DIExpression(), !352)
    #dbg_declare(ptr poison, !348, !DIExpression(), !354)
    #dbg_value(ptr poison, !355, !DIExpression(DW_OP_deref, DW_OP_deref), !361)
    #dbg_value(i64 %0, !90, !DIExpression(), !363)
  %_2.i.i.i.i.i.i = icmp slt i64 %0, 0, !dbg !365
  br i1 %_2.i.i.i.i.i.i, label %bb1.i.i.i.i.i.i, label %bb3, !dbg !365, !prof !95

bb1.i.i.i.i.i.i:                                  ; preds = %start
; invoke std::panicking::begin_panic::<&str>
  invoke void @_RINvNtCsh0g7Hz38UNf_3std9panicking11begin_panicReEB4_(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_b2ab089463b3204f475de9eb72187fa4, i64 noundef 13, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24) @alloc_3cc3aa40543b3e75492a6032fa0d8d16) #7
          to label %.noexc.i unwind label %catch.i, !dbg !366

.noexc.i:                                         ; preds = %bb1.i.i.i.i.i.i
  unreachable, !dbg !366

catch.i:                                          ; preds = %bb1.i.i.i.i.i.i
  %1 = landingpad { ptr, i32 }
          catch ptr null, !dbg !367
  %2 = extractvalue { ptr, i32 } %1, 0, !dbg !367
    #dbg_value(ptr undef, !247, !DIExpression(), !294)
    #dbg_value(ptr %2, !291, !DIExpression(), !294)
; invoke std::panicking::catch_unwind::cleanup
  %3 = invoke { ptr, ptr } @_RNvNvNtCsh0g7Hz38UNf_3std9panicking12catch_unwind7cleanup(ptr noundef %2)
          to label %bb2 unwind label %terminate.i.i, !dbg !368

terminate.i.i:                                    ; preds = %catch.i
  %4 = landingpad { ptr, i32 }
          filter [0 x ptr] zeroinitializer, !dbg !367
; call core::panicking::panic_cannot_unwind
  tail call void @_RNvNtCs8uuN1nrGffB_4core9panicking19panic_cannot_unwind() #8, !dbg !369
  unreachable, !dbg !369

bb3:                                              ; preds = %start
  %_0.i.i.i.i.i.i = shl nuw i64 %0, 1, !dbg !370
    #dbg_value(i64 %_0.i.i.i.i.i.i, !302, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !323)
    #dbg_value(ptr undef, !302, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !323)
    #dbg_value(i64 %_0.i.i.i.i.i.i, !238, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !371)
    #dbg_value(ptr null, !238, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !371)
  br label %bb4, !dbg !372

bb2:                                              ; preds = %catch.i
  %obj.0.i.i = extractvalue { ptr, ptr } %3, 0, !dbg !368
  %obj.1.i.i = extractvalue { ptr, ptr } %3, 1, !dbg !368
    #dbg_value(ptr %obj.0.i.i, !302, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !323)
    #dbg_value(ptr %obj.1.i.i, !302, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !323)
  call void @llvm.assume(i1 true) [ "nonnull"(ptr %obj.1.i.i) ]
    #dbg_value(ptr %obj.0.i.i, !238, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !371)
    #dbg_value(ptr %obj.1.i.i, !238, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !371)
    #dbg_value(ptr %obj.0.i.i, !242, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !373)
    #dbg_value(ptr %obj.1.i.i, !242, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !373)
    #dbg_value(ptr undef, !204, !DIExpression(), !246)
  %5 = load ptr, ptr %obj.1.i.i, align 8, !dbg !374, !invariant.load !91, !noalias !375
  %.not.i = icmp eq ptr %5, null, !dbg !374
  br i1 %.not.i, label %bb3.i, label %is_not_null.i, !dbg !374

is_not_null.i:                                    ; preds = %bb2
  invoke void %5(ptr noundef nonnull %obj.0.i.i)
          to label %bb3.i unwind label %cleanup.i, !dbg !374, !noalias !375

bb3.i:                                            ; preds = %is_not_null.i, %bb2
    #dbg_value(ptr undef, !143, !DIExpression(), !244)
    #dbg_value(ptr poison, !164, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !378)
    #dbg_value(ptr %obj.1.i.i, !164, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !378)
    #dbg_value(ptr poison, !379, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !389)
    #dbg_value(ptr poison, !391, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !397)
    #dbg_value(ptr poison, !399, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !408)
    #dbg_value(ptr poison, !410, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !413)
    #dbg_value(ptr %obj.1.i.i, !379, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !389)
    #dbg_value(ptr %obj.1.i.i, !391, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !397)
    #dbg_value(ptr %obj.1.i.i, !399, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !408)
    #dbg_value(ptr %obj.1.i.i, !410, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !413)
  %6 = getelementptr inbounds nuw i8, ptr %obj.1.i.i, i64 8, !dbg !415
  %size.i.i = load i64, ptr %6, align 8, !dbg !415, !range !416, !invariant.load !91, !noalias !417
    #dbg_value(i64 poison, !184, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !420)
    #dbg_value(i64 %size.i.i, !184, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !420)
  %7 = icmp eq i64 %size.i.i, 0, !dbg !421
  br i1 %7, label %bb4, label %bb1.i.i, !dbg !421

bb1.i.i:                                          ; preds = %bb3.i
  %8 = getelementptr inbounds nuw i8, ptr %obj.1.i.i, i64 16, !dbg !415
  %align.i.i = load i64, ptr %8, align 8, !dbg !422, !range !423, !invariant.load !91, !noalias !417
    #dbg_value(i64 %align.i.i, !184, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !420)
    #dbg_value(ptr %obj.0.i.i, !379, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !389)
    #dbg_value(ptr %obj.0.i.i, !391, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !397)
    #dbg_value(ptr %obj.0.i.i, !399, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !408)
    #dbg_value(ptr %obj.0.i.i, !410, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !413)
    #dbg_value(ptr %obj.0.i.i, !164, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !378)
    #dbg_value(ptr undef, !424, !DIExpression(DW_OP_plus_uconst, 16, DW_OP_stack_value), !440)
    #dbg_value(ptr undef, !442, !DIExpression(DW_OP_plus_uconst, 16, DW_OP_stack_value), !448)
    #dbg_value(ptr %obj.0.i.i, !438, !DIExpression(), !440)
    #dbg_value(ptr %obj.0.i.i, !446, !DIExpression(), !448)
    #dbg_value(ptr %obj.0.i.i, !450, !DIExpression(), !457)
    #dbg_value(ptr %obj.0.i.i, !459, !DIExpression(), !463)
    #dbg_value(i64 %align.i.i, !439, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !440)
    #dbg_value(i64 %align.i.i, !447, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !448)
    #dbg_value(i64 %align.i.i, !456, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !457)
    #dbg_value(i64 %align.i.i, !462, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !463)
    #dbg_value(i64 %size.i.i, !439, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !440)
    #dbg_value(i64 %size.i.i, !447, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !448)
    #dbg_value(i64 %size.i.i, !456, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !457)
    #dbg_value(i64 %size.i.i, !462, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !463)
; call __rustc::__rust_dealloc
  tail call void @_RNvCs5WqGp7zLRnA_7___rustc14___rust_dealloc(ptr noundef nonnull %obj.0.i.i, i64 noundef range(i64 1, -9223372036854775808) %size.i.i, i64 noundef range(i64 1, 536870913) %align.i.i) #9, !dbg !465, !noalias !417
  br label %bb4, !dbg !466

cleanup.i:                                        ; preds = %is_not_null.i
  %9 = landingpad { ptr, i32 }
          cleanup
    #dbg_value(ptr undef, !143, !DIExpression(), !199)
    #dbg_value(ptr poison, !164, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !467)
    #dbg_value(ptr %obj.1.i.i, !164, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !467)
    #dbg_value(ptr poison, !379, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !468)
    #dbg_value(ptr poison, !391, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !470)
    #dbg_value(ptr poison, !399, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !472)
    #dbg_value(ptr poison, !410, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !474)
    #dbg_value(ptr %obj.1.i.i, !379, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !468)
    #dbg_value(ptr %obj.1.i.i, !391, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !470)
    #dbg_value(ptr %obj.1.i.i, !399, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !472)
    #dbg_value(ptr %obj.1.i.i, !410, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !474)
  %10 = getelementptr inbounds nuw i8, ptr %obj.1.i.i, i64 8, !dbg !476
  %size.i2.i = load i64, ptr %10, align 8, !dbg !476, !range !416, !invariant.load !91, !noalias !477
    #dbg_value(i64 poison, !184, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !480)
    #dbg_value(i64 %size.i2.i, !184, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !480)
  %11 = icmp eq i64 %size.i2.i, 0, !dbg !481
  br i1 %11, label %bb2.i, label %bb1.i3.i, !dbg !481

bb1.i3.i:                                         ; preds = %cleanup.i
  %12 = getelementptr inbounds nuw i8, ptr %obj.1.i.i, i64 16, !dbg !476
  %align.i4.i = load i64, ptr %12, align 8, !dbg !482, !range !423, !invariant.load !91, !noalias !477
    #dbg_value(i64 %align.i4.i, !184, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !480)
    #dbg_value(ptr %obj.0.i.i, !379, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !468)
    #dbg_value(ptr %obj.0.i.i, !391, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !470)
    #dbg_value(ptr %obj.0.i.i, !399, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !472)
    #dbg_value(ptr %obj.0.i.i, !410, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !474)
    #dbg_value(ptr %obj.0.i.i, !164, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !467)
    #dbg_value(ptr undef, !424, !DIExpression(DW_OP_plus_uconst, 16, DW_OP_stack_value), !483)
    #dbg_value(ptr undef, !442, !DIExpression(DW_OP_plus_uconst, 16, DW_OP_stack_value), !485)
    #dbg_value(ptr %obj.0.i.i, !438, !DIExpression(), !483)
    #dbg_value(ptr %obj.0.i.i, !446, !DIExpression(), !485)
    #dbg_value(ptr %obj.0.i.i, !450, !DIExpression(), !487)
    #dbg_value(ptr %obj.0.i.i, !459, !DIExpression(), !489)
    #dbg_value(i64 %align.i4.i, !439, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !483)
    #dbg_value(i64 %align.i4.i, !447, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !485)
    #dbg_value(i64 %align.i4.i, !456, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !487)
    #dbg_value(i64 %align.i4.i, !462, !DIExpression(DW_OP_LLVM_fragment, 0, 64), !489)
    #dbg_value(i64 %size.i2.i, !439, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !483)
    #dbg_value(i64 %size.i2.i, !447, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !485)
    #dbg_value(i64 %size.i2.i, !456, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !487)
    #dbg_value(i64 %size.i2.i, !462, !DIExpression(DW_OP_LLVM_fragment, 64, 64), !489)
; call __rustc::__rust_dealloc
  tail call void @_RNvCs5WqGp7zLRnA_7___rustc14___rust_dealloc(ptr noundef nonnull %obj.0.i.i, i64 noundef range(i64 1, -9223372036854775808) %size.i2.i, i64 noundef range(i64 1, 536870913) %align.i4.i) #9, !dbg !491, !noalias !477
  br label %bb2.i, !dbg !492

bb2.i:                                            ; preds = %bb1.i3.i, %cleanup.i
  resume { ptr, i32 } %9, !dbg !374

bb4:                                              ; preds = %bb1.i.i, %bb3.i, %bb3
  %_0.sroa.3.0 = phi i64 [ %_0.i.i.i.i.i.i, %bb3 ], [ undef, %bb3.i ], [ undef, %bb1.i.i ], !dbg !371
  %_0.sroa.0.0 = phi i64 [ 0, %bb3 ], [ 1, %bb3.i ], [ 1, %bb1.i.i ], !dbg !371
  %13 = insertvalue { i64, i64 } poison, i64 %_0.sroa.0.0, 0, !dbg !493
  %14 = insertvalue { i64, i64 } %13, i64 %_0.sroa.3.0, 1, !dbg !493
  ret { i64, i64 } %14, !dbg !493
}

; Function Attrs: nounwind nonlazybind uwtable
declare noundef range(i32 0, 10) i32 @rust_eh_personality(i32 noundef, i32 noundef, i64 noundef, ptr noundef, ptr noundef) unnamed_addr #1

; Function Attrs: mustprogress nocallback nofree nosync nounwind willreturn memory(inaccessiblemem: write)
declare void @llvm.assume(i1 noundef) #2

; std::panicking::catch_unwind::cleanup
; Function Attrs: cold minsize nonlazybind optsize uwtable
declare { ptr, ptr } @_RNvNvNtCsh0g7Hz38UNf_3std9panicking12catch_unwind7cleanup(ptr noundef) unnamed_addr #3

; core::panicking::panic_cannot_unwind
; Function Attrs: cold minsize noinline noreturn nounwind nonlazybind optsize uwtable
declare void @_RNvNtCs8uuN1nrGffB_4core9panicking19panic_cannot_unwind() unnamed_addr #4

; std::panicking::begin_panic::<&str>
; Function Attrs: cold minsize noinline noreturn nonlazybind optsize uwtable
declare void @_RINvNtCsh0g7Hz38UNf_3std9panicking11begin_panicReEB4_(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance), i64 noundef, ptr noalias nofree noundef readonly align 8 captures(address, read_provenance) dereferenceable(24)) unnamed_addr #5

; __rustc::__rust_dealloc
; Function Attrs: nounwind nonlazybind allockind("free") uwtable
declare void @_RNvCs5WqGp7zLRnA_7___rustc14___rust_dealloc(ptr allocptr noundef nonnull captures(address), i64 noundef, i64 noundef range(i64 1, -9223372036854775807)) unnamed_addr #6

attributes #0 = { nonlazybind uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #1 = { nounwind nonlazybind uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #2 = { mustprogress nocallback nofree nosync nounwind willreturn memory(inaccessiblemem: write) }
attributes #3 = { cold minsize nonlazybind optsize uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #4 = { cold minsize noinline noreturn nounwind nonlazybind optsize uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #5 = { cold minsize noinline noreturn nonlazybind optsize uwtable "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #6 = { nounwind nonlazybind allockind("free") uwtable "alloc-family"="__rust_alloc" "probe-stack"="inline-asm" "target-cpu"="x86-64" }
attributes #7 = { noreturn }
attributes #8 = { cold noreturn nounwind }
attributes #9 = { nounwind }

!llvm.module.flags = !{!3, !4, !5, !6, !7}
!llvm.ident = !{!8}
!llvm.dbg.cu = !{!9}

!0 = !{i64 -3178314509185322309}
!1 = !{i64 -6341774191329490437}
!2 = !{i64 -1205424724307976106}
!3 = !{i32 8, !"PIC Level", i32 2}
!4 = !{i32 2, !"RtLibUseGOT", i32 1}
!5 = !{i32 7, !"uwtable", i32 2}
!6 = !{i32 7, !"Dwarf Version", i32 4}
!7 = !{i32 2, !"Debug Info Version", i32 3}
!8 = !{!"rustc version 1.100.0 (0ef1bc386 2026-11-09)"}
!9 = distinct !DICompileUnit(language: DW_LANG_Rust, file: !10, producer: "clang LLVM (rustc version 1.100.0 (0ef1bc386 2026-11-09))", isOptimized: true, runtimeVersion: 0, emissionKind: FullDebug, enums: !11, splitDebugInlining: false, nameTableKind: None)
!10 = !DIFile(filename: "panic.rs/@/panic.725ffe56ae203408-cgu.0", directory: "/tmp/trackb_programs")
!11 = !{!12}
!12 = !DICompositeType(tag: DW_TAG_enumeration_type, name: "AlignmentEnum", scope: !14, file: !13, baseType: !17, size: 64, align: 64, flags: DIFlagEnumClass, elements: !18)
!13 = !DIFile(filename: "<unknown>", directory: "")
!14 = !DINamespace(name: "alignment", scope: !15)
!15 = !DINamespace(name: "mem", scope: !16)
!16 = !DINamespace(name: "core", scope: null)
!17 = !DIBasicType(name: "u64", size: 64, encoding: DW_ATE_unsigned)
!18 = !{!19, !20, !21, !22, !23, !24, !25, !26, !27, !28, !29, !30, !31, !32, !33, !34, !35, !36, !37, !38, !39, !40, !41, !42, !43, !44, !45, !46, !47, !48, !49, !50, !51, !52, !53, !54, !55, !56, !57, !58, !59, !60, !61, !62, !63, !64, !65, !66, !67, !68, !69, !70, !71, !72, !73, !74, !75, !76, !77, !78, !79, !80, !81, !82}
!19 = !DIEnumerator(name: "_Align1Shl0", value: 1, isUnsigned: true)
!20 = !DIEnumerator(name: "_Align1Shl1", value: 2, isUnsigned: true)
!21 = !DIEnumerator(name: "_Align1Shl2", value: 4, isUnsigned: true)
!22 = !DIEnumerator(name: "_Align1Shl3", value: 8, isUnsigned: true)
!23 = !DIEnumerator(name: "_Align1Shl4", value: 16, isUnsigned: true)
!24 = !DIEnumerator(name: "_Align1Shl5", value: 32, isUnsigned: true)
!25 = !DIEnumerator(name: "_Align1Shl6", value: 64, isUnsigned: true)
!26 = !DIEnumerator(name: "_Align1Shl7", value: 128, isUnsigned: true)
!27 = !DIEnumerator(name: "_Align1Shl8", value: 256, isUnsigned: true)
!28 = !DIEnumerator(name: "_Align1Shl9", value: 512, isUnsigned: true)
!29 = !DIEnumerator(name: "_Align1Shl10", value: 1024, isUnsigned: true)
!30 = !DIEnumerator(name: "_Align1Shl11", value: 2048, isUnsigned: true)
!31 = !DIEnumerator(name: "_Align1Shl12", value: 4096, isUnsigned: true)
!32 = !DIEnumerator(name: "_Align1Shl13", value: 8192, isUnsigned: true)
!33 = !DIEnumerator(name: "_Align1Shl14", value: 16384, isUnsigned: true)
!34 = !DIEnumerator(name: "_Align1Shl15", value: 32768, isUnsigned: true)
!35 = !DIEnumerator(name: "_Align1Shl16", value: 65536, isUnsigned: true)
!36 = !DIEnumerator(name: "_Align1Shl17", value: 131072, isUnsigned: true)
!37 = !DIEnumerator(name: "_Align1Shl18", value: 262144, isUnsigned: true)
!38 = !DIEnumerator(name: "_Align1Shl19", value: 524288, isUnsigned: true)
!39 = !DIEnumerator(name: "_Align1Shl20", value: 1048576, isUnsigned: true)
!40 = !DIEnumerator(name: "_Align1Shl21", value: 2097152, isUnsigned: true)
!41 = !DIEnumerator(name: "_Align1Shl22", value: 4194304, isUnsigned: true)
!42 = !DIEnumerator(name: "_Align1Shl23", value: 8388608, isUnsigned: true)
!43 = !DIEnumerator(name: "_Align1Shl24", value: 16777216, isUnsigned: true)
!44 = !DIEnumerator(name: "_Align1Shl25", value: 33554432, isUnsigned: true)
!45 = !DIEnumerator(name: "_Align1Shl26", value: 67108864, isUnsigned: true)
!46 = !DIEnumerator(name: "_Align1Shl27", value: 134217728, isUnsigned: true)
!47 = !DIEnumerator(name: "_Align1Shl28", value: 268435456, isUnsigned: true)
!48 = !DIEnumerator(name: "_Align1Shl29", value: 536870912, isUnsigned: true)
!49 = !DIEnumerator(name: "_Align1Shl30", value: 1073741824, isUnsigned: true)
!50 = !DIEnumerator(name: "_Align1Shl31", value: 2147483648, isUnsigned: true)
!51 = !DIEnumerator(name: "_Align1Shl32", value: 4294967296, isUnsigned: true)
!52 = !DIEnumerator(name: "_Align1Shl33", value: 8589934592, isUnsigned: true)
!53 = !DIEnumerator(name: "_Align1Shl34", value: 17179869184, isUnsigned: true)
!54 = !DIEnumerator(name: "_Align1Shl35", value: 34359738368, isUnsigned: true)
!55 = !DIEnumerator(name: "_Align1Shl36", value: 68719476736, isUnsigned: true)
!56 = !DIEnumerator(name: "_Align1Shl37", value: 137438953472, isUnsigned: true)
!57 = !DIEnumerator(name: "_Align1Shl38", value: 274877906944, isUnsigned: true)
!58 = !DIEnumerator(name: "_Align1Shl39", value: 549755813888, isUnsigned: true)
!59 = !DIEnumerator(name: "_Align1Shl40", value: 1099511627776, isUnsigned: true)
!60 = !DIEnumerator(name: "_Align1Shl41", value: 2199023255552, isUnsigned: true)
!61 = !DIEnumerator(name: "_Align1Shl42", value: 4398046511104, isUnsigned: true)
!62 = !DIEnumerator(name: "_Align1Shl43", value: 8796093022208, isUnsigned: true)
!63 = !DIEnumerator(name: "_Align1Shl44", value: 17592186044416, isUnsigned: true)
!64 = !DIEnumerator(name: "_Align1Shl45", value: 35184372088832, isUnsigned: true)
!65 = !DIEnumerator(name: "_Align1Shl46", value: 70368744177664, isUnsigned: true)
!66 = !DIEnumerator(name: "_Align1Shl47", value: 140737488355328, isUnsigned: true)
!67 = !DIEnumerator(name: "_Align1Shl48", value: 281474976710656, isUnsigned: true)
!68 = !DIEnumerator(name: "_Align1Shl49", value: 562949953421312, isUnsigned: true)
!69 = !DIEnumerator(name: "_Align1Shl50", value: 1125899906842624, isUnsigned: true)
!70 = !DIEnumerator(name: "_Align1Shl51", value: 2251799813685248, isUnsigned: true)
!71 = !DIEnumerator(name: "_Align1Shl52", value: 4503599627370496, isUnsigned: true)
!72 = !DIEnumerator(name: "_Align1Shl53", value: 9007199254740992, isUnsigned: true)
!73 = !DIEnumerator(name: "_Align1Shl54", value: 18014398509481984, isUnsigned: true)
!74 = !DIEnumerator(name: "_Align1Shl55", value: 36028797018963968, isUnsigned: true)
!75 = !DIEnumerator(name: "_Align1Shl56", value: 72057594037927936, isUnsigned: true)
!76 = !DIEnumerator(name: "_Align1Shl57", value: 144115188075855872, isUnsigned: true)
!77 = !DIEnumerator(name: "_Align1Shl58", value: 288230376151711744, isUnsigned: true)
!78 = !DIEnumerator(name: "_Align1Shl59", value: 576460752303423488, isUnsigned: true)
!79 = !DIEnumerator(name: "_Align1Shl60", value: 1152921504606846976, isUnsigned: true)
!80 = !DIEnumerator(name: "_Align1Shl61", value: 2305843009213693952, isUnsigned: true)
!81 = !DIEnumerator(name: "_Align1Shl62", value: 4611686018427387904, isUnsigned: true)
!82 = !DIEnumerator(name: "_Align1Shl63", value: 9223372036854775808, isUnsigned: true)
!83 = distinct !DISubprogram(name: "maybe_panic", linkageName: "_RNvCs9OOy2j2R2Tk_5panic11maybe_panic", scope: !85, file: !84, line: 2, type: !86, scopeLine: 2, flags: DIFlagPrototyped, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !91, retainedNodes: !89)
!84 = !DIFile(filename: "panic.rs", directory: "/tmp/trackb_programs", checksumkind: CSK_MD5, checksum: "bfa4d0281745ea004b45ddf6ae84b0be")
!85 = !DINamespace(name: "panic", scope: null)
!86 = !DISubroutineType(types: !87)
!87 = !{!88, !88}
!88 = !DIBasicType(name: "i64", size: 64, encoding: DW_ATE_signed)
!89 = !{!90}
!90 = !DILocalVariable(name: "x", arg: 1, scope: !83, file: !84, line: 2, type: !88)
!91 = !{}
!92 = !{i64 2346401368211842089}
!93 = !DILocation(line: 0, scope: !83)
!94 = !DILocation(line: 2, column: 40, scope: !83)
!95 = !{!"branch_weights", !"expected", i32 1, i32 2000}
!96 = !DILocation(line: 2, column: 81, scope: !83)
!97 = !DILocation(line: 2, column: 90, scope: !83)
!98 = !DILocation(line: 2, column: 48, scope: !83)
!99 = distinct !DISubprogram(name: "nested", linkageName: "_RNvCs9OOy2j2R2Tk_5panic6nested", scope: !85, file: !84, line: 6, type: !86, scopeLine: 6, flags: DIFlagPrototyped, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !91, retainedNodes: !100)
!100 = !{!101}
!101 = !DILocalVariable(name: "x", arg: 1, scope: !99, file: !84, line: 6, type: !88)
!102 = !{i64 333025039209883108}
!103 = !DILocation(line: 0, scope: !99)
!104 = !DILocalVariable(name: "default", scope: !105, file: !106, line: 1587, type: !88, align: 64)
!105 = distinct !DISubprogram(name: "unwrap_or<i64, ()>", linkageName: "_RNvMNtCs8uuN1nrGffB_4core6resultINtB2_6ResultxuE9unwrap_orCs9OOy2j2R2Tk_5panic", scope: !107, file: !106, line: 1587, type: !125, scopeLine: 1587, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !116, declaration: !127, retainedNodes: !128)
!106 = !DIFile(filename: "library/core/src/result.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "92ab1ec144e579029b4ec17e105b17eb")
!107 = !DICompositeType(tag: DW_TAG_structure_type, name: "Result<i64, ()>", scope: !108, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !109, templateParams: !91, identifier: "faf07a06997216afbdbf2f5a7da535c1")
!108 = !DINamespace(name: "result", scope: !16)
!109 = !{!110}
!110 = !DICompositeType(tag: DW_TAG_variant_part, scope: !107, file: !13, size: 128, align: 64, elements: !111, templateParams: !91, identifier: "b8674e6534a28fae24054ea6b77916e7", discriminator: !124)
!111 = !{!112, !120}
!112 = !DIDerivedType(tag: DW_TAG_member, name: "Ok", scope: !110, file: !13, baseType: !113, size: 128, align: 64, extraData: i64 0)
!113 = !DICompositeType(tag: DW_TAG_structure_type, name: "Ok", scope: !107, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !114, templateParams: !116, identifier: "15531b7a1fa226a9775d71d9b178297")
!114 = !{!115}
!115 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !113, file: !13, baseType: !88, size: 64, align: 64, offset: 64, flags: DIFlagPublic)
!116 = !{!117, !118}
!117 = !DITemplateTypeParameter(name: "T", type: !88)
!118 = !DITemplateTypeParameter(name: "E", type: !119)
!119 = !DIBasicType(name: "()", encoding: DW_ATE_unsigned)
!120 = !DIDerivedType(tag: DW_TAG_member, name: "Err", scope: !110, file: !13, baseType: !121, size: 128, align: 64, extraData: i64 1)
!121 = !DICompositeType(tag: DW_TAG_structure_type, name: "Err", scope: !107, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !122, templateParams: !116, identifier: "c969f3ca90ce2d74aacb160f3df596cc")
!122 = !{!123}
!123 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !121, file: !13, baseType: !119, align: 8, offset: 64, flags: DIFlagPublic)
!124 = !DIDerivedType(tag: DW_TAG_member, scope: !107, file: !13, baseType: !17, size: 64, align: 64, flags: DIFlagArtificial)
!125 = !DISubroutineType(types: !126)
!126 = !{!88, !107, !88}
!127 = !DISubprogram(name: "unwrap_or<i64, ()>", linkageName: "_RNvMNtCs8uuN1nrGffB_4core6resultINtB2_6ResultxuE9unwrap_orCs9OOy2j2R2Tk_5panic", scope: !107, file: !106, line: 1587, type: !125, scopeLine: 1587, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !116)
!128 = !{!129, !104, !130}
!129 = !DILocalVariable(name: "self", arg: 1, scope: !105, file: !106, line: 1587, type: !107)
!130 = !DILocalVariable(name: "t", scope: !131, file: !106, line: 1593, type: !88, align: 64)
!131 = distinct !DILexicalBlock(scope: !105, file: !106, line: 1593, column: 13)
!132 = !DILocation(line: 0, scope: !105, inlinedAt: !133)
!133 = !DILocation(line: 6, column: 43, scope: !99)
!134 = !DILocation(line: 6, column: 32, scope: !99)
!135 = !DILocation(line: 1592, column: 9, scope: !105, inlinedAt: !133)
!136 = !DILocation(line: 6, column: 58, scope: !99)
!137 = distinct !DISubprogram(name: "guarded", linkageName: "_RNvCs9OOy2j2R2Tk_5panic7guarded", scope: !85, file: !84, line: 3, type: !138, scopeLine: 3, flags: DIFlagPrototyped, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !91, retainedNodes: !140)
!138 = !DISubroutineType(types: !139)
!139 = !{!107, !88}
!140 = !{!141}
!141 = !DILocalVariable(name: "x", arg: 1, scope: !137, file: !84, line: 3, type: !88)
!142 = !{i64 -6224448742592737934}
!143 = !DILocalVariable(name: "self", arg: 1, scope: !144, file: !145, line: 2060, type: !151)
!144 = distinct !DISubprogram(name: "drop<(dyn core::any::Any + core::marker::Send), alloc::alloc::Global>", linkageName: "_RNvXs8_NtCs3BN1jqgSbDf_5alloc5boxedINtB5_3BoxDNtNtCs8uuN1nrGffB_4core3any3AnyNtNtBM_6marker4SendEL_ENtNtNtBM_3ops4drop4Drop4dropCs9OOy2j2R2Tk_5panic", scope: !146, file: !145, line: 2060, type: !149, scopeLine: 2060, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !195, retainedNodes: !163)
!145 = !DIFile(filename: "library/alloc/src/boxed.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "2e9f5413b0c40ecf9b9cb082b83ef63c")
!146 = !DINamespace(name: "{impl#10}", scope: !147)
!147 = !DINamespace(name: "boxed", scope: !148)
!148 = !DINamespace(name: "alloc", scope: null)
!149 = !DISubroutineType(types: !150)
!150 = !{null, !151}
!151 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&mut alloc::boxed::Box<(dyn core::any::Any + core::marker::Send), alloc::alloc::Global>", baseType: !152, size: 64, align: 64, dwarfAddressSpace: 0)
!152 = !DICompositeType(tag: DW_TAG_structure_type, name: "alloc::boxed::Box<(dyn core::any::Any + core::marker::Send), alloc::alloc::Global>", file: !13, size: 128, align: 64, elements: !153, templateParams: !91, identifier: "6b1a1b2167176e30631bf63ad6c21f64")
!153 = !{!154, !157}
!154 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !152, file: !13, baseType: !155, size: 64, align: 64)
!155 = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: !156, size: 64, align: 64, dwarfAddressSpace: 0)
!156 = !DICompositeType(tag: DW_TAG_structure_type, name: "(dyn core::any::Any + core::marker::Send)", file: !13, align: 8, elements: !91, identifier: "6b8eb07419818e8c291a73227530a459")
!157 = !DIDerivedType(tag: DW_TAG_member, name: "vtable", scope: !152, file: !13, baseType: !158, size: 64, align: 64, offset: 64)
!158 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&[usize; 4]", baseType: !159, size: 64, align: 64, dwarfAddressSpace: 0)
!159 = !DICompositeType(tag: DW_TAG_array_type, baseType: !160, size: 256, align: 64, elements: !161)
!160 = !DIBasicType(name: "usize", size: 64, encoding: DW_ATE_unsigned)
!161 = !{!162}
!162 = !DISubrange(count: 4, lowerBound: 0)
!163 = !{!143, !164, !184}
!164 = !DILocalVariable(name: "ptr", scope: !165, file: !145, line: 2063, type: !166, align: 64)
!165 = distinct !DILexicalBlock(scope: !144, file: !145, line: 2063, column: 9)
!166 = !DICompositeType(tag: DW_TAG_structure_type, name: "Unique<(dyn core::any::Any + core::marker::Send)>", scope: !167, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !169, templateParams: !179, identifier: "dbf116b88f610e5684a46c4bccc8bec5")
!167 = !DINamespace(name: "unique", scope: !168)
!168 = !DINamespace(name: "ptr", scope: !16)
!169 = !{!170, !181}
!170 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !166, file: !13, baseType: !171, size: 128, align: 64, flags: DIFlagPrivate)
!171 = !DICompositeType(tag: DW_TAG_structure_type, name: "NonNull<(dyn core::any::Any + core::marker::Send)>", scope: !172, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !173, templateParams: !179, identifier: "8d1a1a4b2b65ba878cb4872534c7123b")
!172 = !DINamespace(name: "non_null", scope: !168)
!173 = !{!174}
!174 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !171, file: !13, baseType: !175, size: 128, align: 64, flags: DIFlagPrivate)
!175 = !DICompositeType(tag: DW_TAG_structure_type, name: "*const (dyn core::any::Any + core::marker::Send)", file: !13, size: 128, align: 64, elements: !176, templateParams: !91, identifier: "a768bbdddba83e11ba2182cf1e4cff")
!176 = !{!177, !178}
!177 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !175, file: !13, baseType: !155, size: 64, align: 64)
!178 = !DIDerivedType(tag: DW_TAG_member, name: "vtable", scope: !175, file: !13, baseType: !158, size: 64, align: 64, offset: 64)
!179 = !{!180}
!180 = !DITemplateTypeParameter(name: "T", type: !156)
!181 = !DIDerivedType(tag: DW_TAG_member, name: "_marker", scope: !166, file: !13, baseType: !182, align: 8, offset: 128, flags: DIFlagPrivate)
!182 = !DICompositeType(tag: DW_TAG_structure_type, name: "PhantomData<(dyn core::any::Any + core::marker::Send)>", scope: !183, file: !13, align: 8, flags: DIFlagPublic, elements: !91, templateParams: !179, identifier: "d7f5f2fd79049a055c78a3f6113b0380")
!183 = !DINamespace(name: "marker", scope: !16)
!184 = !DILocalVariable(name: "layout", scope: !185, file: !145, line: 2068, type: !186, align: 64)
!185 = distinct !DILexicalBlock(scope: !165, file: !145, line: 2068, column: 9)
!186 = !DICompositeType(tag: DW_TAG_structure_type, name: "Layout", scope: !187, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !189, templateParams: !91, identifier: "3a96ddc43fd08360b39b4f32b2154649")
!187 = !DINamespace(name: "layout", scope: !188)
!188 = !DINamespace(name: "alloc", scope: !16)
!189 = !{!190, !191}
!190 = !DIDerivedType(tag: DW_TAG_member, name: "size", scope: !186, file: !13, baseType: !160, size: 64, align: 64, offset: 64, flags: DIFlagPrivate)
!191 = !DIDerivedType(tag: DW_TAG_member, name: "align", scope: !186, file: !13, baseType: !192, size: 64, align: 64, flags: DIFlagPrivate)
!192 = !DICompositeType(tag: DW_TAG_structure_type, name: "Alignment", scope: !14, file: !13, size: 64, align: 64, flags: DIFlagPublic, elements: !193, templateParams: !91, identifier: "76ae7575438ebaab6169c12bc810af01")
!193 = !{!194}
!194 = !DIDerivedType(tag: DW_TAG_member, name: "_inner_repr_trick", scope: !192, file: !13, baseType: !12, size: 64, align: 64, flags: DIFlagPrivate)
!195 = !{!180, !196}
!196 = !DITemplateTypeParameter(name: "A", type: !197)
!197 = !DICompositeType(tag: DW_TAG_structure_type, name: "Global", scope: !198, file: !13, align: 8, flags: DIFlagPublic, elements: !91, identifier: "ef04c5ce77e0bfd0ba202f627ccb163")
!198 = !DINamespace(name: "alloc", scope: !148)
!199 = !DILocation(line: 0, scope: !144, inlinedAt: !200)
!200 = distinct !DILocation(line: 848, column: 1, scope: !201, inlinedAt: !207)
!201 = distinct !DISubprogram(name: "drop_glue<alloc::boxed::Box<(dyn core::any::Any + core::marker::Send), alloc::alloc::Global>>", linkageName: "_RINvNtCs8uuN1nrGffB_4core3ptr9drop_glueINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtNtB4_3any3AnyNtNtB4_6marker4SendEL_EECs9OOy2j2R2Tk_5panic", scope: !168, file: !202, line: 848, type: !149, scopeLine: 848, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !205, retainedNodes: !203)
!202 = !DIFile(filename: "library/core/src/ptr/mod.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "880a13f9557399be745f3ca5a0b3d5e4")
!203 = !{!204}
!204 = !DILocalVariable(arg: 1, scope: !201, file: !202, line: 848, type: !151)
!205 = !{!206}
!206 = !DITemplateTypeParameter(name: "T", type: !152)
!207 = distinct !DILocation(line: 4, column: 68, scope: !208, inlinedAt: !213)
!208 = distinct !DISubprogram(name: "{closure#1}", linkageName: "_RNCNvCs9OOy2j2R2Tk_5panic7guardeds_0B3_", scope: !209, file: !84, line: 4, type: !210, scopeLine: 4, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !91)
!209 = !DINamespace(name: "guarded", scope: !85)
!210 = !DISubroutineType(types: !211)
!211 = !{null, !212, !152}
!212 = !DICompositeType(tag: DW_TAG_structure_type, name: "{closure_env#1}", scope: !209, file: !13, align: 8, elements: !91, identifier: "cc3b124dbbe78327876b4c2e028daeb3")
!213 = !DILocation(line: 967, column: 27, scope: !214, inlinedAt: !243)
!214 = distinct !DILexicalBlock(scope: !215, file: !106, line: 967, column: 13)
!215 = distinct !DISubprogram(name: "map_err<i64, alloc::boxed::Box<(dyn core::any::Any + core::marker::Send), alloc::alloc::Global>, (), panic::guarded::{closure_env#1}>", linkageName: "_RINvMNtCs8uuN1nrGffB_4core6resultINtB3_6ResultxINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtNtB5_3any3AnyNtNtB5_6marker4SendEL_EE7map_erruNCNvCs9OOy2j2R2Tk_5panic7guardeds_0EB29_", scope: !216, file: !106, line: 961, type: !231, scopeLine: 961, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !234, declaration: !233, retainedNodes: !237)
!216 = !DICompositeType(tag: DW_TAG_structure_type, name: "Result<i64, alloc::boxed::Box<(dyn core::any::Any + core::marker::Send), alloc::alloc::Global>>", scope: !108, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !217, templateParams: !91, identifier: "13f262c161a8b5de88ecda88ba7b5a8f")
!217 = !{!218}
!218 = !DICompositeType(tag: DW_TAG_variant_part, scope: !216, file: !13, size: 128, align: 64, elements: !219, templateParams: !91, identifier: "ac9a13a53608242de38b274c8c4da49", discriminator: !230)
!219 = !{!220, !226}
!220 = !DIDerivedType(tag: DW_TAG_member, name: "Ok", scope: !218, file: !13, baseType: !221, size: 128, align: 64, extraData: i64 0)
!221 = !DICompositeType(tag: DW_TAG_structure_type, name: "Ok", scope: !216, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !222, templateParams: !224, identifier: "6241a9cf2764ce49567a76aadfe20ee2")
!222 = !{!223}
!223 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !221, file: !13, baseType: !88, size: 64, align: 64, offset: 64, flags: DIFlagPublic)
!224 = !{!117, !225}
!225 = !DITemplateTypeParameter(name: "E", type: !152)
!226 = !DIDerivedType(tag: DW_TAG_member, name: "Err", scope: !218, file: !13, baseType: !227, size: 128, align: 64)
!227 = !DICompositeType(tag: DW_TAG_structure_type, name: "Err", scope: !216, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !228, templateParams: !224, identifier: "f5908383fb28184e250c19d2351d01ed")
!228 = !{!229}
!229 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !227, file: !13, baseType: !152, size: 128, align: 64, flags: DIFlagPublic)
!230 = !DIDerivedType(tag: DW_TAG_member, scope: !216, file: !13, baseType: !17, size: 64, align: 64, flags: DIFlagArtificial)
!231 = !DISubroutineType(types: !232)
!232 = !{!107, !216, !212}
!233 = !DISubprogram(name: "map_err<i64, alloc::boxed::Box<(dyn core::any::Any + core::marker::Send), alloc::alloc::Global>, (), panic::guarded::{closure_env#1}>", linkageName: "_RINvMNtCs8uuN1nrGffB_4core6resultINtB3_6ResultxINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtNtB5_3any3AnyNtNtB5_6marker4SendEL_EE7map_erruNCNvCs9OOy2j2R2Tk_5panic7guardeds_0EB29_", scope: !216, file: !106, line: 961, type: !231, scopeLine: 961, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !234)
!234 = !{!117, !225, !235, !236}
!235 = !DITemplateTypeParameter(name: "F", type: !119)
!236 = !DITemplateTypeParameter(name: "O", type: !212)
!237 = !{!238, !239, !240, !242}
!238 = !DILocalVariable(name: "self", arg: 1, scope: !215, file: !106, line: 961, type: !216)
!239 = !DILocalVariable(name: "op", scope: !215, file: !106, line: 961, type: !212, align: 8)
!240 = !DILocalVariable(name: "t", scope: !241, file: !106, line: 966, type: !88, align: 64)
!241 = distinct !DILexicalBlock(scope: !215, file: !106, line: 966, column: 13)
!242 = !DILocalVariable(name: "e", scope: !214, file: !106, line: 967, type: !152, align: 64)
!243 = !DILocation(line: 4, column: 55, scope: !137)
!244 = !DILocation(line: 0, scope: !144, inlinedAt: !245)
!245 = distinct !DILocation(line: 848, column: 1, scope: !201, inlinedAt: !207)
!246 = !DILocation(line: 0, scope: !201, inlinedAt: !207)
!247 = !DILocalVariable(name: "data", arg: 1, scope: !248, file: !249, line: 587, type: !255)
!248 = distinct !DISubprogram(name: "do_catch<core::panic::unwind_safe::AssertUnwindSafe<panic::guarded::{closure_env#0}>, i64>", linkageName: "_RINvNvNtCsh0g7Hz38UNf_3std9panicking12catch_unwind8do_catchINtNtNtCs8uuN1nrGffB_4core5panic11unwind_safe16AssertUnwindSafeNCNvCs9OOy2j2R2Tk_5panic7guarded0ExEB20_", scope: !250, file: !249, line: 587, type: !253, scopeLine: 587, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !285, retainedNodes: !290)
!249 = !DIFile(filename: "library/std/src/panicking.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "f8fb45a42fc7a5d0ba4b8138ddefe223")
!250 = !DINamespace(name: "catch_unwind", scope: !251)
!251 = !DINamespace(name: "panicking", scope: !252)
!252 = !DINamespace(name: "std", scope: null)
!253 = !DISubroutineType(types: !254)
!254 = !{null, !255, !288}
!255 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*mut std::panicking::catch_unwind::Data<core::panic::unwind_safe::AssertUnwindSafe<panic::guarded::{closure_env#0}>, i64>", baseType: !256, size: 64, align: 64, dwarfAddressSpace: 0)
!256 = !DICompositeType(tag: DW_TAG_union_type, name: "Data<core::panic::unwind_safe::AssertUnwindSafe<panic::guarded::{closure_env#0}>, i64>", scope: !250, file: !13, size: 128, align: 64, elements: !257, templateParams: !285, identifier: "c57579e46977cee6693afb76e51bf782")
!257 = !{!258, !276, !281}
!258 = !DIDerivedType(tag: DW_TAG_member, name: "f", scope: !256, file: !13, baseType: !259, size: 64, align: 64)
!259 = !DICompositeType(tag: DW_TAG_structure_type, name: "ManuallyDrop<core::panic::unwind_safe::AssertUnwindSafe<panic::guarded::{closure_env#0}>>", scope: !260, file: !13, size: 64, align: 64, flags: DIFlagPublic, elements: !261, templateParams: !274, identifier: "bc7ae8edf24a53fdb836be5f96d9b3b7")
!260 = !DINamespace(name: "manually_drop", scope: !15)
!261 = !{!262}
!262 = !DIDerivedType(tag: DW_TAG_member, name: "value", scope: !259, file: !13, baseType: !263, size: 64, align: 64, flags: DIFlagPrivate)
!263 = !DICompositeType(tag: DW_TAG_structure_type, name: "AssertUnwindSafe<panic::guarded::{closure_env#0}>", scope: !264, file: !13, size: 64, align: 64, flags: DIFlagPublic, elements: !266, templateParams: !272, identifier: "b40af8ed4ad78e8a94b46bfec38b1c33")
!264 = !DINamespace(name: "unwind_safe", scope: !265)
!265 = !DINamespace(name: "panic", scope: !16)
!266 = !{!267}
!267 = !DIDerivedType(tag: DW_TAG_member, name: "__0", scope: !263, file: !13, baseType: !268, size: 64, align: 64, flags: DIFlagPublic)
!268 = !DICompositeType(tag: DW_TAG_structure_type, name: "{closure_env#0}", scope: !209, file: !13, size: 64, align: 64, elements: !269, templateParams: !91, identifier: "9b8d6b829f96e49daed30df2eba01aa8")
!269 = !{!270}
!270 = !DIDerivedType(tag: DW_TAG_member, name: "_ref__x", scope: !268, file: !13, baseType: !271, size: 64, align: 64)
!271 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&i64", baseType: !88, size: 64, align: 64, dwarfAddressSpace: 0)
!272 = !{!273}
!273 = !DITemplateTypeParameter(name: "T", type: !268)
!274 = !{!275}
!275 = !DITemplateTypeParameter(name: "T", type: !263)
!276 = !DIDerivedType(tag: DW_TAG_member, name: "r", scope: !256, file: !13, baseType: !277, size: 64, align: 64)
!277 = !DICompositeType(tag: DW_TAG_structure_type, name: "ManuallyDrop<i64>", scope: !260, file: !13, size: 64, align: 64, flags: DIFlagPublic, elements: !278, templateParams: !280, identifier: "a81af9221540d3d4632ab4362af5c16c")
!278 = !{!279}
!279 = !DIDerivedType(tag: DW_TAG_member, name: "value", scope: !277, file: !13, baseType: !88, size: 64, align: 64, flags: DIFlagPrivate)
!280 = !{!117}
!281 = !DIDerivedType(tag: DW_TAG_member, name: "p", scope: !256, file: !13, baseType: !282, size: 128, align: 64)
!282 = !DICompositeType(tag: DW_TAG_structure_type, name: "ManuallyDrop<alloc::boxed::Box<(dyn core::any::Any + core::marker::Send), alloc::alloc::Global>>", scope: !260, file: !13, size: 128, align: 64, flags: DIFlagPublic, elements: !283, templateParams: !205, identifier: "118b6961f8594493fa4b1a66ab57bffd")
!283 = !{!284}
!284 = !DIDerivedType(tag: DW_TAG_member, name: "value", scope: !282, file: !13, baseType: !152, size: 128, align: 64, flags: DIFlagPrivate)
!285 = !{!286, !287}
!286 = !DITemplateTypeParameter(name: "F", type: !263)
!287 = !DITemplateTypeParameter(name: "R", type: !88)
!288 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*mut u8", baseType: !289, size: 64, align: 64, dwarfAddressSpace: 0)
!289 = !DIBasicType(name: "u8", size: 8, encoding: DW_ATE_unsigned)
!290 = !{!247, !291, !292}
!291 = !DILocalVariable(name: "payload", arg: 2, scope: !248, file: !249, line: 587, type: !288)
!292 = !DILocalVariable(name: "obj", scope: !293, file: !249, line: 594, type: !152, align: 64)
!293 = distinct !DILexicalBlock(scope: !248, file: !249, line: 594, column: 13)
!294 = !DILocation(line: 0, scope: !248, inlinedAt: !295)
!295 = distinct !DILocation(line: 541, column: 19, scope: !296, inlinedAt: !304)
!296 = distinct !DILexicalBlock(scope: !297, file: !249, line: 529, column: 5)
!297 = distinct !DISubprogram(name: "catch_unwind<i64, core::panic::unwind_safe::AssertUnwindSafe<panic::guarded::{closure_env#0}>>", linkageName: "_RINvNtCsh0g7Hz38UNf_3std9panicking12catch_unwindxINtNtNtCs8uuN1nrGffB_4core5panic11unwind_safe16AssertUnwindSafeNCNvCs9OOy2j2R2Tk_5panic7guarded0EEB1Q_", scope: !251, file: !249, line: 498, type: !298, scopeLine: 498, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !303, retainedNodes: !300)
!298 = !DISubroutineType(types: !299)
!299 = !{!216, !263}
!300 = !{!301, !302}
!301 = !DILocalVariable(name: "f", arg: 1, scope: !297, file: !249, line: 498, type: !263)
!302 = !DILocalVariable(name: "data", scope: !296, file: !249, line: 529, type: !256, align: 64)
!303 = !{!287, !286}
!304 = !DILocation(line: 359, column: 14, scope: !305, inlinedAt: !310)
!305 = distinct !DISubprogram(name: "catch_unwind<core::panic::unwind_safe::AssertUnwindSafe<panic::guarded::{closure_env#0}>, i64>", linkageName: "_RINvNtCsh0g7Hz38UNf_3std5panic12catch_unwindINtNtNtCs8uuN1nrGffB_4core5panic11unwind_safe16AssertUnwindSafeNCNvCs9OOy2j2R2Tk_5panic7guarded0ExEB1L_", scope: !307, file: !306, line: 358, type: !298, scopeLine: 358, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !285, retainedNodes: !308)
!306 = !DIFile(filename: "library/std/src/panic.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "58590fe646bce03f45c84710330d284e")
!307 = !DINamespace(name: "panic", scope: !252)
!308 = !{!309}
!309 = !DILocalVariable(name: "f", arg: 1, scope: !305, file: !306, line: 358, type: !263)
!310 = !DILocation(line: 4, column: 5, scope: !137)
!311 = !DILocalVariable(name: "data", arg: 1, scope: !312, file: !249, line: 569, type: !255)
!312 = distinct !DISubprogram(name: "do_call<core::panic::unwind_safe::AssertUnwindSafe<panic::guarded::{closure_env#0}>, i64>", linkageName: "_RINvNvNtCsh0g7Hz38UNf_3std9panicking12catch_unwind7do_callINtNtNtCs8uuN1nrGffB_4core5panic11unwind_safe16AssertUnwindSafeNCNvCs9OOy2j2R2Tk_5panic7guarded0ExEB1Z_", scope: !250, file: !249, line: 569, type: !313, scopeLine: 569, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !285, retainedNodes: !315)
!313 = !DISubroutineType(types: !314)
!314 = !{null, !255}
!315 = !{!311, !316}
!316 = !DILocalVariable(name: "f", scope: !317, file: !249, line: 572, type: !263, align: 64)
!317 = distinct !DILexicalBlock(scope: !312, file: !249, line: 572, column: 13)
!318 = !DILocation(line: 0, scope: !312, inlinedAt: !295)
!319 = !DILocation(line: 0, scope: !137)
!320 = !DILocation(line: 961, column: 38, scope: !215, inlinedAt: !243)
!321 = !DILocation(line: 0, scope: !305, inlinedAt: !310)
!322 = !DILocation(line: 0, scope: !297, inlinedAt: !304)
!323 = !DILocation(line: 0, scope: !296, inlinedAt: !304)
!324 = !DILocation(line: 0, scope: !317, inlinedAt: !295)
!325 = !DILocalVariable(name: "self", arg: 1, scope: !326, file: !327, line: 274, type: !263)
!326 = distinct !DISubprogram(name: "call_once<i64, panic::guarded::{closure_env#0}>", linkageName: "_RNvXsl_NtNtCs8uuN1nrGffB_4core5panic11unwind_safeINtB5_16AssertUnwindSafeNCNvCs9OOy2j2R2Tk_5panic7guarded0EINtNtNtB9_3ops8function6FnOnceuE9call_onceB1d_", scope: !328, file: !327, line: 274, type: !329, scopeLine: 274, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !334, retainedNodes: !331)
!327 = !DIFile(filename: "library/core/src/panic/unwind_safe.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "733f7494a5745ff14113a28b6918f0ec")
!328 = !DINamespace(name: "{impl#23}", scope: !264)
!329 = !DISubroutineType(types: !330)
!330 = !{!88, !263}
!331 = !{!325, !332, !333}
!332 = !DILocalVariable(name: "_args", scope: !326, file: !327, line: 274, type: !119, align: 8)
!333 = !DILocalVariable(arg: 2, scope: !326, file: !327, line: 274, type: !119)
!334 = !{!287, !335}
!335 = !DITemplateTypeParameter(name: "F", type: !268)
!336 = !DILocation(line: 0, scope: !326, inlinedAt: !337)
!337 = distinct !DILocation(line: 573, column: 43, scope: !317, inlinedAt: !295)
!338 = !DILocation(line: 274, column: 43, scope: !326, inlinedAt: !337)
!339 = !DILocalVariable(arg: 1, scope: !340, file: !341, line: 250, type: !268)
!340 = distinct !DISubprogram(name: "call_once<panic::guarded::{closure_env#0}, ()>", linkageName: "_RNvYNCNvCs9OOy2j2R2Tk_5panic7guarded0INtNtNtCs8uuN1nrGffB_4core3ops8function6FnOnceuE9call_onceB6_", scope: !342, file: !341, line: 250, type: !345, scopeLine: 250, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !349, retainedNodes: !347)
!341 = !DIFile(filename: "library/core/src/ops/function.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "5fd63130e402556f5b2ba11cb847a9a0")
!342 = !DINamespace(name: "FnOnce", scope: !343)
!343 = !DINamespace(name: "function", scope: !344)
!344 = !DINamespace(name: "ops", scope: !16)
!345 = !DISubroutineType(types: !346)
!346 = !{!88, !268}
!347 = !{!339, !348}
!348 = !DILocalVariable(arg: 2, scope: !340, file: !341, line: 250, type: !119)
!349 = !{!350, !351}
!350 = !DITemplateTypeParameter(name: "Self", type: !268)
!351 = !DITemplateTypeParameter(name: "Args", type: !119)
!352 = !DILocation(line: 0, scope: !340, inlinedAt: !353)
!353 = distinct !DILocation(line: 275, column: 9, scope: !326, inlinedAt: !337)
!354 = !DILocation(line: 250, column: 5, scope: !340, inlinedAt: !353)
!355 = !DILocalVariable(name: "x", scope: !356, file: !84, line: 3, type: !88, align: 64)
!356 = distinct !DISubprogram(name: "{closure#0}", linkageName: "_RNCNvCs9OOy2j2R2Tk_5panic7guarded0B3_", scope: !209, file: !84, line: 4, type: !357, scopeLine: 4, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !91, retainedNodes: !360)
!357 = !DISubroutineType(types: !358)
!358 = !{!88, !359}
!359 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&panic::guarded::{closure_env#0}", baseType: !268, size: 64, align: 64, dwarfAddressSpace: 0)
!360 = !{!355}
!361 = !DILocation(line: 0, scope: !356, inlinedAt: !362)
!362 = distinct !DILocation(line: 250, column: 5, scope: !340, inlinedAt: !353)
!363 = !DILocation(line: 0, scope: !83, inlinedAt: !364)
!364 = distinct !DILocation(line: 4, column: 38, scope: !356, inlinedAt: !362)
!365 = !DILocation(line: 2, column: 40, scope: !83, inlinedAt: !364)
!366 = !DILocation(line: 2, column: 48, scope: !83, inlinedAt: !364)
!367 = !DILocation(line: 541, column: 19, scope: !296, inlinedAt: !304)
!368 = !DILocation(line: 594, column: 23, scope: !248, inlinedAt: !295)
!369 = !DILocation(line: 587, column: 5, scope: !248, inlinedAt: !295)
!370 = !DILocation(line: 2, column: 81, scope: !83, inlinedAt: !364)
!371 = !DILocation(line: 0, scope: !215, inlinedAt: !243)
!372 = !DILocation(line: 969, column: 5, scope: !215, inlinedAt: !243)
!373 = !DILocation(line: 0, scope: !214, inlinedAt: !243)
!374 = !DILocation(line: 848, column: 1, scope: !201, inlinedAt: !207)
!375 = !{!376}
!376 = distinct !{!376, !377, !"_RINvNtCs8uuN1nrGffB_4core3ptr9drop_glueINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtNtB4_3any3AnyNtNtB4_6marker4SendEL_EECs9OOy2j2R2Tk_5panic: %_1"}
!377 = distinct !{!377, i1 false, !"_RINvNtCs8uuN1nrGffB_4core3ptr9drop_glueINtNtCs3BN1jqgSbDf_5alloc5boxed3BoxDNtNtB4_3any3AnyNtNtB4_6marker4SendEL_EECs9OOy2j2R2Tk_5panic"}
!378 = !DILocation(line: 0, scope: !165, inlinedAt: !245)
!379 = !DILocalVariable(name: "val", arg: 1, scope: !380, file: !381, line: 259, type: !175)
!380 = distinct !DISubprogram(name: "for_value_raw<(dyn core::any::Any + core::marker::Send)>", linkageName: "_RINvMNtNtCs8uuN1nrGffB_4core5alloc6layoutNtB3_6Layout13for_value_rawDNtNtB7_3any3AnyNtNtB7_6marker4SendEL_ECs9OOy2j2R2Tk_5panic", scope: !186, file: !381, line: 259, type: !382, scopeLine: 259, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !179, declaration: !384, retainedNodes: !385)
!381 = !DIFile(filename: "library/core/src/alloc/layout.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "5342d26db1375ade354e81daa6c46055")
!382 = !DISubroutineType(types: !383)
!383 = !{!186, !175}
!384 = !DISubprogram(name: "for_value_raw<(dyn core::any::Any + core::marker::Send)>", linkageName: "_RINvMNtNtCs8uuN1nrGffB_4core5alloc6layoutNtB3_6Layout13for_value_rawDNtNtB7_3any3AnyNtNtB7_6marker4SendEL_ECs9OOy2j2R2Tk_5panic", scope: !186, file: !381, line: 259, type: !382, scopeLine: 259, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !179)
!385 = !{!379, !386, !388}
!386 = !DILocalVariable(name: "size", scope: !387, file: !381, line: 261, type: !160, align: 64)
!387 = distinct !DILexicalBlock(scope: !380, file: !381, line: 261, column: 9)
!388 = !DILocalVariable(name: "alignment", scope: !387, file: !381, line: 261, type: !192, align: 64)
!389 = !DILocation(line: 0, scope: !380, inlinedAt: !390)
!390 = distinct !DILocation(line: 2068, column: 31, scope: !165, inlinedAt: !245)
!391 = !DILocalVariable(name: "val", arg: 1, scope: !392, file: !393, line: 466, type: !175)
!392 = distinct !DISubprogram(name: "size_of_val_raw<(dyn core::any::Any + core::marker::Send)>", linkageName: "_RINvNtCs8uuN1nrGffB_4core3mem15size_of_val_rawDNtNtB4_3any3AnyNtNtB4_6marker4SendEL_ECs9OOy2j2R2Tk_5panic", scope: !15, file: !393, line: 466, type: !394, scopeLine: 466, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !179, retainedNodes: !396)
!393 = !DIFile(filename: "library/core/src/mem/mod.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "5d53c79ca3b81dc40d0fc2ddad500412")
!394 = !DISubroutineType(types: !395)
!395 = !{!160, !175}
!396 = !{!391}
!397 = !DILocation(line: 0, scope: !392, inlinedAt: !398)
!398 = distinct !DILocation(line: 261, column: 43, scope: !380, inlinedAt: !390)
!399 = !DILocalVariable(name: "val", arg: 1, scope: !400, file: !401, line: 157, type: !175)
!400 = distinct !DISubprogram(name: "of_val_raw<(dyn core::any::Any + core::marker::Send)>", linkageName: "_RINvMNtNtCs8uuN1nrGffB_4core3mem9alignmentNtB3_9Alignment10of_val_rawDNtNtB7_3any3AnyNtNtB7_6marker4SendEL_ECs9OOy2j2R2Tk_5panic", scope: !192, file: !401, line: 157, type: !402, scopeLine: 157, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !179, declaration: !404, retainedNodes: !405)
!401 = !DIFile(filename: "library/core/src/mem/alignment.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "a4e1b46f32511e964757f2024f38c90f")
!402 = !DISubroutineType(types: !403)
!403 = !{!192, !175}
!404 = !DISubprogram(name: "of_val_raw<(dyn core::any::Any + core::marker::Send)>", linkageName: "_RINvMNtNtCs8uuN1nrGffB_4core3mem9alignmentNtB3_9Alignment10of_val_rawDNtNtB7_3any3AnyNtNtB7_6marker4SendEL_ECs9OOy2j2R2Tk_5panic", scope: !192, file: !401, line: 157, type: !402, scopeLine: 157, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !179)
!405 = !{!399, !406}
!406 = !DILocalVariable(name: "align", scope: !407, file: !401, line: 159, type: !160, align: 64)
!407 = distinct !DILexicalBlock(scope: !400, file: !401, line: 159, column: 9)
!408 = !DILocation(line: 0, scope: !400, inlinedAt: !409)
!409 = distinct !DILocation(line: 261, column: 70, scope: !380, inlinedAt: !390)
!410 = !DILocalVariable(name: "val", arg: 1, scope: !411, file: !393, line: 640, type: !175)
!411 = distinct !DISubprogram(name: "align_of_val_raw<(dyn core::any::Any + core::marker::Send)>", linkageName: "_RINvNtCs8uuN1nrGffB_4core3mem16align_of_val_rawDNtNtB4_3any3AnyNtNtB4_6marker4SendEL_ECs9OOy2j2R2Tk_5panic", scope: !15, file: !393, line: 640, type: !394, scopeLine: 640, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !179, retainedNodes: !412)
!412 = !{!410}
!413 = !DILocation(line: 0, scope: !411, inlinedAt: !414)
!414 = distinct !DILocation(line: 159, column: 30, scope: !400, inlinedAt: !409)
!415 = !DILocation(line: 468, column: 14, scope: !392, inlinedAt: !398)
!416 = !{i64 0, i64 -9223372036854775808}
!417 = !{!418, !376}
!418 = distinct !{!418, !419, !"_RNvXs8_NtCs3BN1jqgSbDf_5alloc5boxedINtB5_3BoxDNtNtCs8uuN1nrGffB_4core3any3AnyNtNtBM_6marker4SendEL_ENtNtNtBM_3ops4drop4Drop4dropCs9OOy2j2R2Tk_5panic: %self"}
!419 = distinct !{!419, i1 false, !"_RNvXs8_NtCs3BN1jqgSbDf_5alloc5boxedINtB5_3BoxDNtNtCs8uuN1nrGffB_4core3any3AnyNtNtBM_6marker4SendEL_ENtNtNtBM_3ops4drop4Drop4dropCs9OOy2j2R2Tk_5panic"}
!420 = !DILocation(line: 0, scope: !185, inlinedAt: !245)
!421 = !DILocation(line: 2069, column: 12, scope: !185, inlinedAt: !245)
!422 = !DILocation(line: 642, column: 14, scope: !411, inlinedAt: !414)
!423 = !{i64 1, i64 536870913}
!424 = !DILocalVariable(name: "self", arg: 1, scope: !425, file: !426, line: 586, type: !430)
!425 = distinct !DISubprogram(name: "deallocate", linkageName: "_RNvXs1_NtCs3BN1jqgSbDf_5alloc5allocNtB5_6GlobalNtNtCs8uuN1nrGffB_4core5alloc9Allocator10deallocate", scope: !427, file: !426, line: 586, type: !428, scopeLine: 586, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !91, retainedNodes: !437)
!426 = !DIFile(filename: "library/alloc/src/alloc.rs", directory: "/rustc/0ef1bc386059596dada8fb65b50425aab2ea637a", checksumkind: CSK_MD5, checksum: "f2610aeac0dd7450095bc762ea3d114a")
!427 = !DINamespace(name: "{impl#3}", scope: !198)
!428 = !DISubroutineType(types: !429)
!429 = !{null, !430, !431, !186}
!430 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "&alloc::alloc::Global", baseType: !197, size: 64, align: 64, dwarfAddressSpace: 0)
!431 = !DICompositeType(tag: DW_TAG_structure_type, name: "NonNull<u8>", scope: !172, file: !13, size: 64, align: 64, flags: DIFlagPublic, elements: !432, templateParams: !435, identifier: "19a8e7112428bc1efe2b66bd0fc6771")
!432 = !{!433}
!433 = !DIDerivedType(tag: DW_TAG_member, name: "pointer", scope: !431, file: !13, baseType: !434, size: 64, align: 64, flags: DIFlagPrivate)
!434 = !DIDerivedType(tag: DW_TAG_pointer_type, name: "*const u8", baseType: !289, size: 64, align: 64, dwarfAddressSpace: 0)
!435 = !{!436}
!436 = !DITemplateTypeParameter(name: "T", type: !289)
!437 = !{!424, !438, !439}
!438 = !DILocalVariable(name: "ptr", arg: 2, scope: !425, file: !426, line: 586, type: !431)
!439 = !DILocalVariable(name: "layout", arg: 3, scope: !425, file: !426, line: 586, type: !186)
!440 = !DILocation(line: 0, scope: !425, inlinedAt: !441)
!441 = distinct !DILocation(line: 2074, column: 24, scope: !185, inlinedAt: !245)
!442 = !DILocalVariable(name: "self", arg: 1, scope: !443, file: !426, line: 468, type: !430)
!443 = distinct !DISubprogram(name: "deallocate_impl", linkageName: "_RNvMs0_NtCs3BN1jqgSbDf_5alloc5allocNtB5_6Global15deallocate_impl", scope: !197, file: !426, line: 468, type: !428, scopeLine: 468, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !91, declaration: !444, retainedNodes: !445)
!444 = !DISubprogram(name: "deallocate_impl", linkageName: "_RNvMs0_NtCs3BN1jqgSbDf_5alloc5allocNtB5_6Global15deallocate_impl", scope: !197, file: !426, line: 468, type: !428, scopeLine: 468, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !91)
!445 = !{!442, !446, !447}
!446 = !DILocalVariable(name: "ptr", arg: 2, scope: !443, file: !426, line: 468, type: !431)
!447 = !DILocalVariable(name: "layout", arg: 3, scope: !443, file: !426, line: 468, type: !186)
!448 = !DILocation(line: 0, scope: !443, inlinedAt: !449)
!449 = distinct !DILocation(line: 588, column: 23, scope: !425, inlinedAt: !441)
!450 = !DILocalVariable(name: "ptr", arg: 1, scope: !451, file: !426, line: 344, type: !431)
!451 = distinct !DISubprogram(name: "deallocate_impl_runtime", linkageName: "_RNvMs0_NtCs3BN1jqgSbDf_5alloc5allocNtB5_6Global23deallocate_impl_runtime", scope: !197, file: !426, line: 344, type: !452, scopeLine: 344, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !91, declaration: !454, retainedNodes: !455)
!452 = !DISubroutineType(types: !453)
!453 = !{null, !431, !186}
!454 = !DISubprogram(name: "deallocate_impl_runtime", linkageName: "_RNvMs0_NtCs3BN1jqgSbDf_5alloc5allocNtB5_6Global23deallocate_impl_runtime", scope: !197, file: !426, line: 344, type: !452, scopeLine: 344, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagOptimized, templateParams: !91)
!455 = !{!450, !456}
!456 = !DILocalVariable(name: "layout", arg: 2, scope: !451, file: !426, line: 344, type: !186)
!457 = !DILocation(line: 0, scope: !451, inlinedAt: !458)
!458 = distinct !DILocation(line: 469, column: 9, scope: !443, inlinedAt: !449)
!459 = !DILocalVariable(name: "ptr", arg: 1, scope: !460, file: !426, line: 203, type: !431)
!460 = distinct !DISubprogram(name: "dealloc_nonnull", linkageName: "_RNvNtCs3BN1jqgSbDf_5alloc5alloc15dealloc_nonnull", scope: !198, file: !426, line: 203, type: !452, scopeLine: 203, flags: DIFlagPrototyped, spFlags: DISPFlagLocalToUnit | DISPFlagDefinition | DISPFlagOptimized, unit: !9, templateParams: !91, retainedNodes: !461)
!461 = !{!459, !462}
!462 = !DILocalVariable(name: "layout", arg: 2, scope: !460, file: !426, line: 203, type: !186)
!463 = !DILocation(line: 0, scope: !460, inlinedAt: !464)
!464 = distinct !DILocation(line: 354, column: 22, scope: !451, inlinedAt: !458)
!465 = !DILocation(line: 205, column: 14, scope: !460, inlinedAt: !464)
!466 = !DILocation(line: 2069, column: 9, scope: !185, inlinedAt: !245)
!467 = !DILocation(line: 0, scope: !165, inlinedAt: !200)
!468 = !DILocation(line: 0, scope: !380, inlinedAt: !469)
!469 = distinct !DILocation(line: 2068, column: 31, scope: !165, inlinedAt: !200)
!470 = !DILocation(line: 0, scope: !392, inlinedAt: !471)
!471 = distinct !DILocation(line: 261, column: 43, scope: !380, inlinedAt: !469)
!472 = !DILocation(line: 0, scope: !400, inlinedAt: !473)
!473 = distinct !DILocation(line: 261, column: 70, scope: !380, inlinedAt: !469)
!474 = !DILocation(line: 0, scope: !411, inlinedAt: !475)
!475 = distinct !DILocation(line: 159, column: 30, scope: !400, inlinedAt: !473)
!476 = !DILocation(line: 468, column: 14, scope: !392, inlinedAt: !471)
!477 = !{!478, !376}
!478 = distinct !{!478, !479, !"_RNvXs8_NtCs3BN1jqgSbDf_5alloc5boxedINtB5_3BoxDNtNtCs8uuN1nrGffB_4core3any3AnyNtNtBM_6marker4SendEL_ENtNtNtBM_3ops4drop4Drop4dropCs9OOy2j2R2Tk_5panic: %self"}
!479 = distinct !{!479, i1 false, !"_RNvXs8_NtCs3BN1jqgSbDf_5alloc5boxedINtB5_3BoxDNtNtCs8uuN1nrGffB_4core3any3AnyNtNtBM_6marker4SendEL_ENtNtNtBM_3ops4drop4Drop4dropCs9OOy2j2R2Tk_5panic"}
!480 = !DILocation(line: 0, scope: !185, inlinedAt: !200)
!481 = !DILocation(line: 2069, column: 12, scope: !185, inlinedAt: !200)
!482 = !DILocation(line: 642, column: 14, scope: !411, inlinedAt: !475)
!483 = !DILocation(line: 0, scope: !425, inlinedAt: !484)
!484 = distinct !DILocation(line: 2074, column: 24, scope: !185, inlinedAt: !200)
!485 = !DILocation(line: 0, scope: !443, inlinedAt: !486)
!486 = distinct !DILocation(line: 588, column: 23, scope: !425, inlinedAt: !484)
!487 = !DILocation(line: 0, scope: !451, inlinedAt: !488)
!488 = distinct !DILocation(line: 469, column: 9, scope: !443, inlinedAt: !486)
!489 = !DILocation(line: 0, scope: !460, inlinedAt: !490)
!490 = distinct !DILocation(line: 354, column: 22, scope: !451, inlinedAt: !488)
!491 = !DILocation(line: 205, column: 14, scope: !460, inlinedAt: !490)
!492 = !DILocation(line: 2069, column: 9, scope: !185, inlinedAt: !200)
!493 = !DILocation(line: 5, column: 2, scope: !137)
