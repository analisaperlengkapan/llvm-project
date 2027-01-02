//! What the verifier says about modules on which C++ llvm-as fails an
//! assertion or crashes. The other messages of the verifier are compared with
//! those of C++ in `tests/messages/verifier-*.txt`.

use llvm_rust_ir::{parse_module, verify_module};

/// The errors with what is printed after them.
fn verify(source: &str) -> String {
    let module = parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    let mut output = String::new();
    for error in verify_module(&module).err().unwrap_or_default() {
        for line in std::iter::once(&error.message).chain(&error.notes) {
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

fn check(cases: &[(&str, &str)]) {
    for (source, expected) in cases {
        assert_eq!(verify(source), *expected, "{source}");
    }
}

/// An instruction with metadata, and what the verifier says about it.
fn check_attachments(cases: &[(&str, &str, &str)]) {
    for (inst, metadata, expected) in cases {
        let source = format!(
            "declare ptr @m(i64)\ndefine void @f(ptr %p) {{\n  {inst}\n  ret void\n}}\n{metadata}\n"
        );
        assert_eq!(verify(&source), *expected, "{source}");
    }
}

#[test]
fn a_cg_profile_that_is_not_a_node_is_accepted() {
    // divergence D-0058: C++ casts the value to MDNode.
    check(&[
        (
            "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"CG Profile\", !\"\"}\n",
            "",
        ),
        (
            "!llvm.module.flags = !{!0}\n!0 = !{i32 7, !\"CG Profile\", i32 7}\n",
            "",
        ),
        (
            "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"CG Profile\", null}\n",
            "",
        ),
    ]);
}

#[test]
fn null_operands_of_attachments_are_not_what_the_check_wants() {
    // divergence D-0059: C++ casts the operand without a look at it.
    check_attachments(&[
        (
            "%v = load i8, ptr %p, !range !0",
            "!0 = !{null, null}",
            "The lower limit must be an integer!\n",
        ),
        (
            "%v = load ptr, ptr %p, !align !0",
            "!0 = !{null}",
            "align metadata value must be an i64!\n  \
             %v = load ptr, ptr %p, align 8, !align !0\n",
        ),
        (
            "%v = load ptr, ptr %p, !dereferenceable !0",
            "!0 = !{null}",
            "dereferenceable, dereferenceable_or_null metadata value must be an i64!\n  \
             %v = load ptr, ptr %p, align 8, !dereferenceable !0\n",
        ),
        (
            "%v = load float, ptr %p, !nofpclass !0",
            "!0 = !{null}",
            "nofpclass entry must be a constant i32\n!0 = !{null}\n",
        ),
        (
            "%v = load i8, ptr %p, !llvm.access.group !0",
            "!0 = !{null}",
            "Access scope list must consist of MDNodes\n!0 = !{null}\n",
        ),
        (
            "%v = load i8, ptr %p, !annotation !0",
            "!0 = !{null}",
            "operands must be a string or a tuple of strings\n",
        ),
        (
            "%v = load i8, ptr %p, !tbaa !0",
            "!0 = !{null, null, null}",
            "Old-style TBAA is no longer allowed, use struct-path TBAA instead\n  \
             %v = load i8, ptr %p, align 1, !tbaa !0\n",
        ),
        (
            "%v = load i8, ptr %p, !mem.cache_hint !0",
            "!0 = !{null, null}",
            "!mem.cache_hint must alternate between i32 operand numbers and metadata hint nodes\n\
             !0 = !{null, null}\n",
        ),
        (
            "%v = load i8, ptr %p, !mem.cache_hint !0",
            "!0 = !{i32 0, !1}\n!1 = !{null, null}",
            "!mem.cache_hint key must be a string\n!1 = !{null, null}\n",
        ),
        (
            "%v = call ptr @m(i64 1), !callee_type !0",
            "!0 = !{null}",
            "The callee_type metadata must be a list of callgraph metadata nodes\n",
        ),
        (
            "%v = call ptr @m(i64 1), !memprof !0, !callsite !1",
            "!0 = !{!\"x\"}\n!1 = !{i64 1}",
            "Each !memprof MemInfoBlock should have at least 2 operands\n!0 = !{!\"x\"}\n",
        ),
    ]);
}

#[test]
fn operands_of_module_flags_are_not_what_the_check_wants() {
    // divergence D-0059
    check(&[
        (
            "!llvm.module.flags = !{!0}\n!0 = !{i32 5, !\"x\", null}\n",
            "invalid value for 'append'-type module flag (expected a metadata node)\n",
        ),
        (
            "!llvm.module.flags = !{!0}\n!0 = !{i32 3, !\"x\", null}\n",
            "invalid value for 'require' module flag (expected metadata pair)\n",
        ),
        (
            "!llvm.module.flags = !{!0}\n!0 = !{i32 3, !\"x\", !1}\n!1 = !{null, null}\n",
            "invalid value for 'require' module flag (first value operand should be a string)\n",
        ),
        (
            "!llvm.errno.tbaa = !{!0}\n!0 = !{null, !1, i64 0}\n!1 = !{!\"int\", !2, i64 0}\n\
             !2 = !{!\"root\"}\n",
            "Old-style TBAA is no longer allowed, use struct-path TBAA instead\n",
        ),
        // Only looked up when the module has a getelementptr or an alloca.
        (
            "define ptr @f(ptr %p) {\n  %r = getelementptr i8, ptr %p, i64 1\n  ret ptr %r\n}\n\
             !llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"require-logical-pointer\", !\"yes\"}\n",
            "",
        ),
        (
            "define ptr @f(ptr %p) {\n  %r = getelementptr i8, ptr %p, i64 1\n  ret ptr %r\n}\n\
             !llvm.module.flags = !{!0}\n!0 = !{i32 1, null, i32 1}\n",
            "invalid ID operand in module flag (expected metadata string)\n",
        ),
    ]);
}

#[test]
fn metadata_integers_wider_than_64_bits_have_their_value() {
    // divergence D-0060: C++ asks for the value as 64 bits.
    check_attachments(&[(
        "%v = load i8, ptr %p, !mem.cache_hint !0",
        "!0 = !{i128 18446744073709551616, !{}}",
        "!mem.cache_hint operand number is out of range\n  \
         %v = load i8, ptr %p, align 1, !mem.cache_hint !0\n",
    )]);
    check(&[
        (
            "!llvm.raw.sections = !{!0}\n!0 = !{!\"s\", i128 18446744073709551616, i32 0, !\"d\"}\n",
            "",
        ),
        (
            "!llvm.raw.sections = !{!0}\n!0 = !{!\"s\", i32 8, i128 18446744073709551616, !\"d\"}\n",
            "llvm.raw.sections entry operand 2 must be zero (flags are reserved for future use)\n\
             !0 = !{!\"s\", i32 8, i128 18446744073709551616, !\"d\"}\n",
        ),
        (
            "!llvm.module.flags = !{!0}\n\
             !0 = !{i32 1, !\"ptrauth-init-fini\", i128 18446744073709551616}\n",
            "ptrauth-init-fini must be 0 or 1\n",
        ),
        (
            "!llvm.module.flags = !{!0}\n\
             !0 = !{i32 1, !\"amdgpu.xnack\", i128 18446744073709551616}\n",
            "'amdgpu.xnack' module flag must be 0 or 1\n",
        ),
    ]);
}

#[test]
fn operands_that_a_call_does_not_have_fail_its_checks() {
    const STATEPOINT: &str = "@llvm.experimental.gc.statepoint.p0";
    let statepoint = |args: &str, rest: &str| {
        format!(
            "declare void @g(i32)\n\
             declare token {STATEPOINT}(i64, i32, ptr, i32, i32, ...)\n\
             declare ptr addrspace(1) @llvm.experimental.gc.relocate.p1(token, i32, i32)\n\
             define void @f() gc \"statepoint-example\" {{\n  \
             %t = call token (i64, i32, ptr, i32, i32, ...) {STATEPOINT}(i64 0, i32 0, \
             ptr elementtype(void (i32)) @g, i32 1, i32 0{args})\n{rest}  ret void\n}}\n"
        )
    };
    // divergence D-0061: C++ reads past the operands.
    for (args, rest, expected) in [
        (
            "",
            "",
            "gc.statepoint call argument does not match wrapped function type",
        ),
        (
            ", i32 7",
            "",
            "gc.statepoint number of transition arguments must be constant integer",
        ),
        (
            ", i32 7, i32 0, i32 0",
            "  %r = call ptr addrspace(1) @llvm.experimental.gc.relocate.p1(token %t, i32 70, \
             i32 70)\n",
            "gc.relocate: statepoint base index out of bounds",
        ),
    ] {
        let source = statepoint(args, rest);
        assert_eq!(verify(&source).lines().next(), Some(expected), "{source}");
    }
    check(&[
        (
            "declare void @llvm.donothing()\ndefine void @f(i32 %a, i32 inreg %b) {\n  \
             musttail call void @llvm.donothing()\n  ret void\n}\n",
            "cannot guarantee tail call due to mismatched ABI impacting function attributes\n  \
             musttail call void @llvm.donothing()\n",
        ),
        // Here C++ casts the token to a statepoint.
        (
            "declare ptr addrspace(1) @llvm.experimental.gc.relocate.p1(token, i32, i32)\n\
             declare i32 @personality(...)\n\
             define void @f() gc \"statepoint-example\" personality ptr @personality {\n  \
             br label %pad\npad:\n  %q = cleanuppad within none []\n  \
             %r = call ptr addrspace(1) @llvm.experimental.gc.relocate.p1(token %q, i32 0, i32 0)\n  \
             ret void\n}\n",
            "gc relocate is incorrectly tied to the statepoint\n  \
             %r = call ptr addrspace(1) @llvm.experimental.gc.relocate.p1(token %q, i32 0, i32 0) \
             ; (invalid, invalid)\n  %q = cleanuppad within none []\n",
        ),
    ]);
}

#[test]
fn a_collector_without_a_strategy_says_nothing_about_pointers() {
    // divergence D-0062: C++ stops with "unsupported GC: other".
    let source = "declare void @g()\n\
         declare token @llvm.experimental.gc.statepoint.p0(i64, i32, ptr, i32, i32, ...)\n\
         declare ptr @llvm.experimental.gc.relocate.p0(token, i32, i32)\n\
         define ptr @f(ptr %p) gc \"other\" {\n  \
         %t = call token (i64, i32, ptr, i32, i32, ...) @llvm.experimental.gc.statepoint.p0(\
         i64 0, i32 0, ptr elementtype(void ()) @g, i32 0, i32 0, i32 0, i32 0) \
         [ \"gc-live\"(ptr %p) ]\n  \
         %r = call ptr @llvm.experimental.gc.relocate.p0(token %t, i32 0, i32 0)\n  \
         ret ptr %r\n}\n";
    check(&[(source, "")]);
}
