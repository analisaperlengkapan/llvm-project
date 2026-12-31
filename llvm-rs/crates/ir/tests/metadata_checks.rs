//! The per-kind metadata checks of `Verifier::visitInstruction`, with the
//! messages of C++ llvm-as.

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
fn fpmath_checks_match_cxx() {
    let source = r#"
define void @f(i32 %i, float %f) {
  %s = add i32 %i, %i, !fpmath !0
  %t = fadd float %f, %f, !fpmath !1
  %u = fadd float %f, %f, !fpmath !2
  %v = fadd float %f, %f, !fpmath !3
  %w = fadd float %f, %f, !fpmath !4
  %x = fadd float %f, %f, !fpmath !5
  ret void
}

!0 = !{ float 1.0 }
!1 = !{ }
!2 = !{ float 1.0, float 1.0 }
!3 = !{ i32 1 }
!4 = !{ float -1.0 }
!5 = !{ double 1.0 }
"#;
    assert_eq!(
        messages(source),
        [
            "fpmath requires a floating point result!",
            "fpmath takes one operand!",
            "fpmath takes one operand!",
            "invalid fpmath accuracy!",
            "fpmath accuracy not a positive number!",
            "fpmath accuracy must have float type",
        ]
    );
}

#[test]
fn nonnull_and_noundef_check_the_instruction_kind() {
    let source = r#"
declare ptr @dummy()

define void @f(ptr %p) {
  %a = load i32, ptr %p, !nonnull !0
  %b = call ptr @dummy(), !nonnull !0
  %c = load ptr, ptr %p, !nonnull !1
  store i32 0, ptr %p, !noundef !0
  ret void
}

!0 = !{}
!1 = !{i32 0}
"#;
    assert_eq!(
        messages(source),
        [
            "nonnull applies only to pointer types",
            "nonnull applies only to load instructions or phi nodes, use attributes for \
             calls or invokes",
            "nonnull metadata must be empty",
            "noundef applies only to load instructions or phi nodes",
        ]
    );
}

#[test]
fn align_checks_the_value() {
    let source = r#"
define ptr @f(ptr %x) {
  %a = load ptr, ptr %x, !align !0
  %b = load ptr, ptr %x, !align !1
  %c = load ptr, ptr %x, !align !2
  %d = load ptr, ptr %x, !align !3
  %e = load ptr, ptr %x, !align !4
  ret ptr %e
}

!0 = !{}
!1 = !{i32 2}
!2 = !{i64 3}
!3 = !{i64 8589934592}
!4 = !{i64 2}
"#;
    assert_eq!(
        messages(source),
        [
            "align takes one operand!",
            "align metadata value must be an i64!",
            "align metadata value must be a power of 2!",
            "alignment is larger that implementation defined limit",
        ]
    );
}

#[test]
fn dereferenceable_and_nofreeobj_check_the_instruction_kind() {
    let source = r#"
declare ptr @dummy()

define void @f(ptr %p, i8 %v) {
  %a = call ptr @dummy(), !dereferenceable !0
  %b = inttoptr i8 %v to ptr, !dereferenceable !1
  %c = inttoptr i8 %v to ptr, !nofreeobj !2
  ret void
}

!0 = !{}
!1 = !{!"str"}
!2 = !{i32 0}
"#;
    assert_eq!(
        messages(source),
        [
            "dereferenceable, dereferenceable_or_null apply only to load and inttoptr \
             instructions, use attributes for calls or invokes",
            "dereferenceable, dereferenceable_or_null metadata value must be an i64!",
            "nofreeobj metadata must be empty",
        ]
    );
}

#[test]
fn nofpclass_checks_the_mask() {
    let source = r#"
define void @f(ptr %p) {
  %a = load i32, ptr %p, !nofpclass !0
  %b = load float, ptr %p, !nofpclass !1
  %c = load float, ptr %p, !nofpclass !2
  %d = load float, ptr %p, !nofpclass !3
  %e = load float, ptr %p, !nofpclass !4
  %g = load float, ptr %p, !nofpclass !5
  ret void
}

!0 = !{i32 3}
!1 = !{i64 1}
!2 = !{i32 0}
!3 = !{i32 1024}
!4 = !{i32 3}
!5 = !{i32 1, i32 2}
"#;
    assert_eq!(
        messages(source),
        [
            "nofpclass only applies to floating-point typed loads",
            "nofpclass entry must be a constant i32",
            "'nofpclass' must have at least one test bit set",
            "Invalid value for 'nofpclass' test mask",
            "nofpclass must have exactly one entry",
        ]
    );
}

#[test]
fn access_group_checks_scopes() {
    let source = r#"
define void @f(ptr %p) {
  load i8, ptr %p, !llvm.access.group !0
  load i8, ptr %p, !llvm.access.group !1
  load i8, ptr %p, !llvm.access.group !2
  load i8, ptr %p, !llvm.access.group !3
  ret void
}

!0 = !{}
!1 = !{!0}
!2 = !{!"foo"}
!3 = distinct !{}
"#;
    assert_eq!(
        messages(source),
        [
            "Access scope must be 'distinct'",
            "Access scope list contains invalid access scope",
            "Access scope list must consist of MDNodes",
        ]
    );
}

#[test]
fn callee_type_checks_callgraph_nodes() {
    let source = r#"
define void @f(ptr %p) {
  call void %p(), !callee_type !0
  call void %p(), !callee_type !2
  call void %p(), !callee_type !4
  ret void
}

!0 = !{i64 0, !"_ZTSFiPvcE"}
!1 = !{!"_ZTSFicE"}
!2 = !{!2}
!3 = !{i64 1, !"_ZTSFicE"}
!4 = !{!3}
"#;
    assert_eq!(
        messages(source),
        [
            "The callee_type metadata must be a list of callgraph metadata nodes",
            "The operand of callgraph metadata for functions must be an MDString",
            "Well-formed callgraph metadata must contain exactly one operand",
        ]
    );
}

#[test]
fn annotation_checks_strings() {
    let source = r#"
define void @f(ptr %p) {
  %a = alloca ptr, !annotation !0
  ret void, !annotation !1
}

!0 = !{}
!1 = !{i32 10}

define void @g() !annotation !1 {
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "annotation must have at least one operand",
            "operands must be a string or a tuple of strings",
            "operands must be a string or a tuple of strings",
        ]
    );
}

#[test]
fn amdgpu_metadata_checks_its_constant() {
    let source = r#"
define i32 @f(ptr %p) {
  %a = load i32, ptr %p, !amdgpu.cfs !0
  %b = load i32, ptr %p, !amdgpu.cfs !1
  %c = load i32, ptr %p, !amdgpu.cfs !2
  %d = load i32, ptr %p, !amdgpu.cfs !3
  ret i32 %a
}

!0 = !{}
!1 = !{!"str"}
!2 = !{i32 4}
!3 = !{i32 3}
"#;
    assert_eq!(
        messages(source),
        [
            "!amdgpu.cfs must have exactly one operand",
            "!amdgpu.cfs operand must be an i32 constant",
            "!amdgpu.cfs operand must be in the range [0, 3]",
        ]
    );
}

#[test]
fn global_metadata_kinds_check_their_operands() {
    let source = r#"
@g1 = global i32 0, !associated !0
@g2 = global i32 0, !implicit.ref !1
@g3 = global i32 0, !elf_section_properties !2

!0 = !{i32 1}
!1 = !{ptr @g2}
!2 = !{i32 0}
"#;
    assert_eq!(
        messages(source),
        [
            "associated value must be pointer typed",
            "values should not reference themselves",
            "elf_section_properties metadata must have two operands",
        ]
    );
}

#[test]
fn range_metadata_checks_placement_and_intervals() {
    let source = r#"
define void @f(ptr %p) {
  store i8 0, ptr %p, !range !0
  %a = load i8, ptr %p, !range !1
  %b = load i8, ptr %p, !range !2
  ret void
}

!0 = !{i8 0, i8 1}
!1 = !{i8 0, i8 0}
!2 = !{i8 0, i8 2, i8 1, i8 3}
"#;
    assert_eq!(
        messages(source),
        [
            "Ranges are only for loads, calls, invokes and phi nodes!",
            "Range must not be empty!",
            "Intervals are overlapping",
        ]
    );
}

#[test]
fn noalias_addrspace_needs_i32_pairs() {
    let source = r#"
define i64 @f(ptr %p, i64 %v) {
  %r = atomicrmw add ptr %p, i64 %v seq_cst, !noalias.addrspace !0
  ret i64 %r
}

!0 = !{i64 1, i64 5}
"#;
    assert_eq!(messages(source), ["noalias.addrspace type must be i32!"]);
}

#[test]
fn absolute_symbol_uses_the_index_width() {
    let source = r#"
target datalayout = "p0:64:64"

@g = external global i32, !absolute_symbol !0

!0 = !{i32 1, i32 2}
"#;
    assert_eq!(
        messages(source),
        ["Range types must match instruction type!"]
    );
}

#[test]
fn mem_cache_hint_checks_operands_and_pairs() {
    let source = r#"
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly, ptr noalias readonly, i64, i1 immarg)

define void @f(ptr %p, i32 %x) {
  %z = add i32 %x, %x, !mem.cache_hint !{i32 0, !{!"nvvm.l1_eviction", !"first"}}
  %a = load i32, ptr %p, !mem.cache_hint !{i32 0}
  %b = load i32, ptr %p, !mem.cache_hint !{i32 1, !{}}
  %c = load i32, ptr %p, !mem.cache_hint !{i32 0, !{!"k"}}
  call void @llvm.memcpy.p0.p0.i64(ptr %p, ptr %p, i64 8, i1 false), !mem.cache_hint !{i32 0, !{!"k", !"a"}, i32 0, !{!"k", !"a"}}
  call void @llvm.memcpy.p0.p0.i64(ptr %p, ptr %p, i64 8, i1 false), !mem.cache_hint !{i32 1, !{!"k", !"a"}, i32 0, !{!"k", !"a"}}
  call void @llvm.memcpy.p0.p0.i64(ptr %p, ptr %p, i64 8, i1 false), !mem.cache_hint !{i32 2, !{!"k", !"a"}}
  call void @llvm.memcpy.p0.p0.i64(ptr %p, ptr %p, i64 8, i1 false), !mem.cache_hint !{i32 0, !{!"k", !"a", !"k", i32 1}}
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "!mem.cache_hint is only valid on memory operations",
            "!mem.cache_hint must have even number of operands (operand_no, hint_node pairs)",
            "!mem.cache_hint operand number is out of range",
            "!mem.cache_hint hint node must have even number of operands (key-value pairs)",
            "!mem.cache_hint contains duplicate operand number",
            "!mem.cache_hint operand numbers must be in increasing order",
            "!mem.cache_hint operand number must refer to a pointer operand",
            "!mem.cache_hint hint node contains duplicate key",
        ]
    );
}

#[test]
fn memprof_and_callsite_metadata_are_checked() {
    let source = r#"
declare ptr @malloc(i64)

define ptr @f() {
  %a = call ptr @malloc(i64 1), !memprof !0, !callsite !6
  %b = call ptr @malloc(i64 1), !memprof !1, !callsite !6
  %c = call ptr @malloc(i64 1), !memprof !2, !callsite !6
  %d = call ptr @malloc(i64 1), !memprof !3, !callsite !6
  %e = call ptr @malloc(i64 1), !memprof !4, !callsite !6
  %g = call ptr @malloc(i64 1), !memprof !5
  %h = call ptr @malloc(i64 1), !callsite !7
  ret ptr %a
}

define void @not_call(i32 %x) {
  %z = add i32 %x, %x, !memprof !0, !callsite !6
  ret void
}

!0 = !{}
!1 = !{!8}
!2 = !{null, !"cold"}
!3 = !{i64 0, !"cold"}
!4 = !{!9, !"default", !"tag"}
!5 = !{!9, !"default"}
!6 = !{i64 123}
!7 = !{!"wrongtype"}
!8 = !{!0, !"default", i64 0}
!9 = !{i64 234}
"#;
    assert_eq!(
        messages(source),
        [
            "!memprof annotations should have at least 1 metadata operand (MemInfoBlock)",
            "call stack metadata should have at least 1 operand",
            "Not all !memprof MemInfoBlock operands 2 to N are MDNode",
            "Each !memprof MemInfoBlock should have at least 2 operands",
            "!memprof MemInfoBlock first operand should be an MDNode",
            "!memprof metadata requires !callsite metadata",
            "Each !memprof MemInfoBlock should have at least 2 operands",
            "!memprof MemInfoBlock first operand should be an MDNode",
            "call stack metadata operand should be constant integer",
            "!memprof metadata should only exist on calls",
            "!memprof annotations should have at least 1 metadata operand (MemInfoBlock)",
            "!callsite metadata should only exist on calls",
        ]
    );
    assert_eq!(
        messages(
            r#"
declare ptr @malloc(i64)
define ptr @f() {
  %a = call ptr @malloc(i64 1), !memprof !0, !callsite !2
  ret ptr %a
}
!0 = !{!1}
!1 = !{null, !"cold"}
!2 = !{i64 1}
"#
        ),
        ["!memprof MemInfoBlock first operand should not be null"]
    );
}

#[test]
fn tbaa_struct_fields_are_checked() {
    let source = r#"
define void @size_not_integer(ptr %p) {
  store i8 1, ptr %p, align 1, !tbaa.struct !0
  ret void
}

define void @offset_not_integer(ptr %p) {
  store i8 1, ptr %p, align 1, !tbaa.struct !1
  ret void
}

define void @offsets_not_increasing(ptr %p) {
  store i8 1, ptr %p, align 1, !tbaa.struct !2
  ret void
}

define void @tag_not_node(ptr %p) {
  store i8 1, ptr %p, align 1, !tbaa.struct !3
  ret void
}

define void @null_tag_is_valid(ptr %p) {
  store i8 1, ptr %p, align 1, !tbaa.struct !4
  ret void
}

!0 = !{i64 0, !"size", null}
!1 = !{!"offset", i64 4, null}
!2 = !{i64 4, i64 4, null, i64 0, i64 4, null}
!3 = !{i64 0, i64 4, !"int"}
!4 = !{i64 0, i64 4, null}
"#;
    assert_eq!(
        messages(source),
        [
            "!tbaa.struct field size must be a constant integer",
            "!tbaa.struct field offset must be a constant integer",
            "!tbaa.struct field offsets must be non-decreasing",
            "!tbaa.struct field tag must be null or an MDNode",
        ]
    );
}

#[test]
fn tbaa_access_types_are_checked() {
    let source = r#"
define void @root_access(ptr %p) {
  store i32 0, ptr %p, align 4, !tbaa !0
  ret void
}

define void @cyclic_access(ptr %p) {
  store i32 1, ptr %p, align 4, !tbaa !3
  ret void
}

define void @acyclic_access(ptr %p) {
  store i32 2, ptr %p, align 4, !tbaa !5
  ret void
}

!0 = !{!1, !1, i64 0}
!1 = !{!"Simple C/C++ TBAA"}
!2 = distinct !{!2, i64 4, !"self"}
!3 = !{!2, !2, i64 0, i64 4}
!4 = !{!1, i64 4, !"int"}
!5 = !{!4, !4, i64 0, i64 4}
"#;
    assert_eq!(
        messages(source),
        [
            "Access type node must be a valid scalar type",
            "Cycle detected in access type parent chain",
        ]
    );
}
