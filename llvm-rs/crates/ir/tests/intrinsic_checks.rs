//! Verifier checks of individual intrinsics, with the messages of C++ llvm-as.

use llvm_rust_ir::{parse_module, verify_module};

fn messages(source: &str) -> Vec<String> {
    let module = parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    verify_module(&module)
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(|error| error.message)
        .collect()
}

#[test]
fn lane_masks_need_i1_elements() {
    let source = r#"
declare <4 x i32> @llvm.get.active.lane.mask.v4i32.i32(i32, i32)
declare <4 x i32> @llvm.loop.dependence.war.mask.v4i32.i64(i64, i64, i64)
declare <4 x i32> @llvm.loop.dependence.raw.mask.v4i32.i64(i64, i64, i64)

define <4 x i32> @f(i32 %iv, i32 %tc, i64 %a, i64 %b) {
  %m = call <4 x i32> @llvm.get.active.lane.mask.v4i32.i32(i32 %iv, i32 %tc)
  %w = call <4 x i32> @llvm.loop.dependence.war.mask.v4i32.i64(i64 %a, i64 %b, i64 4)
  %r = call <4 x i32> @llvm.loop.dependence.raw.mask.v4i32.i64(i64 %a, i64 %b, i64 4)
  ret <4 x i32> %m
}
"#;
    assert_eq!(
        messages(source),
        [
            "get_active_lane_mask: element type is not i1",
            "loop_dependence_mask: element type is not i1",
            "loop_dependence_mask: element type is not i1",
        ]
    );
}

#[test]
fn get_vector_length_needs_a_positive_vf() {
    let source = r#"
declare i32 @llvm.experimental.get.vector.length.i32(i32, i32, i1)

define i32 @f(i32 %tc) {
  %a = call i32 @llvm.experimental.get.vector.length.i32(i32 %tc, i32 -1, i1 true)
  %b = call i32 @llvm.experimental.get.vector.length.i32(i32 %tc, i32 0, i1 true)
  ret i32 %a
}
"#;
    assert_eq!(
        messages(source),
        ["get_vector_length: VF must be positive"; 2]
    );
}

#[test]
fn ptrmask_checks_the_pointer_and_index_size() {
    let source = r#"
target datalayout = "p1:64:64:64:32"

declare float @llvm.ptrmask.f32.i64(float, i64)
declare ptr @llvm.ptrmask.p0.i32(ptr, i32)
declare ptr addrspace(1) @llvm.ptrmask.p1.i64(ptr addrspace(1), i64)

define void @f() {
  call float @llvm.ptrmask.f32.i64(float 0.0, i64 0)
  call ptr @llvm.ptrmask.p0.i32(ptr null, i32 0)
  call ptr addrspace(1) @llvm.ptrmask.p1.i64(ptr addrspace(1) null, i64 0)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "llvm.ptrmask intrinsic first argument must be pointer or vector of pointers",
            "llvm.ptrmask intrinsic second argument bitwidth must match pointer index type \
             size of first argument",
            "llvm.ptrmask intrinsic second argument bitwidth must match pointer index type \
             size of first argument",
        ]
    );
}

#[test]
fn bswap_needs_an_even_number_of_bytes() {
    let source = r#"
declare i8 @llvm.bswap.i8(i8)
declare <2 x i12> @llvm.bswap.v2i12(<2 x i12>)

define void @f(i8 %a, <2 x i12> %b) {
  %x = call i8 @llvm.bswap.i8(i8 %a)
  %y = call <2 x i12> @llvm.bswap.v2i12(<2 x i12> %b)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        ["bswap must be an even number of bytes"; 2]
    );
}

#[test]
fn reloc_none_needs_a_metadata_string() {
    let source = r#"
declare void @llvm.reloc.none(metadata)

define void @f() {
  call void @llvm.reloc.none(metadata !0)
  ret void
}

!0 = !{}
"#;
    assert_eq!(
        messages(source),
        ["llvm.reloc.none argument must be a metadata string"]
    );
}

#[test]
fn partial_reduce_needs_matching_element_types() {
    let source = r#"
declare <4 x i32> @llvm.vector.partial.reduce.add.v4i32.v8i64(<4 x i32>, <8 x i64>)

define <4 x i32> @f(<4 x i32> %a, <8 x i64> %b) {
  %r = call <4 x i32> @llvm.vector.partial.reduce.add.v4i32.v8i64(<4 x i32> %a, <8 x i64> %b)
  ret <4 x i32> %r
}
"#;
    assert_eq!(
        messages(source),
        [
            "The element type of the input vector must match the element type of the \
          accumulator vector."
        ]
    );
}

#[test]
fn dynamic_area_offset_matches_the_alloca_address_space() {
    let source = r#"
target datalayout = "p0:64:64-p5:32:32-A5"

declare i64 @llvm.get.dynamic.area.offset.i64()

define i64 @f() {
  %r = call i64 @llvm.get.dynamic.area.offset.i64()
  ret i64 %r
}
"#;
    assert_eq!(
        messages(source),
        ["get_dynamic_area_offset result type must match alloca address space width"]
    );
}

#[test]
fn threadlocal_address_needs_a_thread_local_global() {
    let source = r#"
@var = global i32 0
@tls = thread_local global i32 0

declare ptr @llvm.threadlocal.address(ptr)

define void @f(ptr %arg) {
  %a = call ptr @llvm.threadlocal.address(ptr %arg)
  %b = call ptr @llvm.threadlocal.address(ptr @var)
  %c = call ptr @llvm.threadlocal.address(ptr @tls)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "llvm.threadlocal.address first argument must be a GlobalValue",
            "llvm.threadlocal.address operand isThreadLocal() must be true",
        ]
    );
}

#[test]
fn gc_relocate_checks_its_index_and_result_type() {
    let source = r#"
declare void @foo()
declare token @llvm.experimental.gc.statepoint.p0(i64, i32, ptr, i32, i32, ...)

define ptr addrspace(1) @out_of_bounds(ptr addrspace(1) %a) gc "statepoint-example" {
entry:
  %token = call token (i64, i32, ptr, i32, i32, ...) @llvm.experimental.gc.statepoint.p0(i64 0, i32 0, ptr @foo, i32 0, i32 0, i32 0, i32 0) ["gc-live" (ptr addrspace(1) %a)]
  %reloc = call ptr addrspace(1) @llvm.experimental.gc.relocate.p1(token %token, i32 1, i32 0)
  ret ptr addrspace(1) %reloc
}

define void @wrong_type(ptr addrspace(1) %a) gc "statepoint-example" {
entry:
  %token = call token (i64, i32, ptr, i32, i32, ...) @llvm.experimental.gc.statepoint.p0(i64 0, i32 0, ptr @foo, i32 0, i32 0, i32 0, i32 0) ["gc-live" (ptr addrspace(1) %a)]
  %reloc = call ptr @llvm.experimental.gc.relocate.p1(token %token, i32 0, i32 0)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "gc.relocate: statepoint base index out of bounds",
            "gc.relocate: must return the type of the relocated value",
        ]
    );
}

#[test]
fn amdgpu_intrinsic_operands_are_checked() {
    let source = r#"
define void @inreg(i32 %b) {
  call void @llvm.amdgcn.init.exec.from.input(i32 %b, i32 0)
  ret void
}

define void @lds(ptr addrspace(1) %g, ptr addrspace(3) %l) {
  call void @llvm.amdgcn.load.to.lds.p1(ptr addrspace(1) %g, ptr addrspace(3) %l, i32 3, i32 0, i32 0)
  ret void
}

define void @prefetch(ptr addrspace(3) %p, ptr addrspace(1) %q) {
  call void @llvm.amdgcn.s.prefetch.data.p3(ptr addrspace(3) %p, i32 31)
  call void @llvm.amdgcn.global.prefetch(ptr addrspace(1) %q, i32 64)
  ret void
}

define void @av(ptr addrspace(1) %p) {
  %v = call i32 @llvm.amdgcn.av.load.b32.p1(ptr addrspace(1) %p, metadata i32 0)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "only inreg arguments to the parent function are valid as inputs to this intrinsic",
            "invalid data size for load-to-LDS intrinsic; must be 1, 2, 4, 12, or 16",
            "llvm.amdgcn.s.prefetch.data only supports global or constant memory",
            "immarg value 64 for arg 1 out of range set",
            "the last argument to av load/store intrinsics must be a metadata string",
        ]
    );
}

#[test]
fn structured_gep_indices_are_checked() {
    let source = r#"
%S = type { i32, i32 }


define void @f(ptr %p, i32 %index) {
  %a = call ptr (ptr, ...) @llvm.structured.gep.p0(ptr elementtype(%S) %p, i32 0, i32 0)
  %b = call ptr (ptr, ...) @llvm.structured.gep.p0(ptr elementtype(%S) %p, i32 2)
  %c = call ptr (ptr, ...) @llvm.structured.gep.p0(ptr elementtype(%S) %p, i32 %index)
  %d = call ptr (ptr, ...) @llvm.structured.gep.p0(ptr elementtype({ i32, i32 }) %p, i64 0)
  %e = call ptr (ptr, ...) @llvm.structured.gep.p0(ptr %p, i32 0)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "Invalid index for structured gep",
            "Invalid index for structured gep",
            "Invalid index for structured gep",
            "Invalid index for structured gep",
            "Intrinsic first parameter is missing an ElementType attribute",
        ]
    );
}
