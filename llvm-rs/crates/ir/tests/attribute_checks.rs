//! The attribute checks of LLParser and of C++'s Verifier: one module per
//! message, with what C++ llvm-as prints for it.

use llvm_rust_ir::{parse_module, print_module, verify_module};

/// The messages of the verifier and the values after them, as llvm-as
/// prints them.
fn verifier_output(source: &str) -> String {
    let module = parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    let errors = verify_module(&module).expect_err(source);
    let mut output = String::new();
    for error in errors {
        for line in std::iter::once(&error.message).chain(&error.notes) {
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

#[test]
fn verifier_messages_match_cxx() {
    for (source, expected) in VERIFIER_CASES {
        assert_eq!(verifier_output(source), *expected, "{source}");
    }
}

/// `line:column: message`.
#[test]
fn parser_messages_match_cxx() {
    for (source, expected) in PARSER_CASES {
        let error = parse_module(source).expect_err(source);
        let start = error.span.expect("a position").start as usize;
        let line = source[..start].matches('\n').count() + 1;
        let column = start - source[..start].rfind('\n').map_or(0, |at| at + 1) + 1;
        assert_eq!(
            format!("{line}:{column}: {}", error.message),
            *expected,
            "{source}"
        );
    }
}

/// Attributes on calls that C++ asserts on: `jumptable` (divergence D-0022),
/// and `inalloca` with no fixed parameter (divergence D-0020).
#[test]
fn calls_that_cxx_asserts_on_verify() {
    for call in [
        "call void @g() jumptable",
        "call void (...) @g(ptr inalloca(i32) null)",
    ] {
        let source =
            format!("declare void @g(...)\ndefine void @f() {{\n  {call}\n  ret void\n}}\n");
        let source = source.replace("@g() jumptable", "@h() jumptable") + "declare void @h()\n";
        let module = parse_module(&source).expect("parse");
        verify_module(&module).unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    }
}

/// Numbers that C++ only asserts on (divergence D-0023).
#[test]
fn attribute_numbers_that_cxx_asserts_on_are_rejected() {
    for (source, expected) in [
        (
            "declare void @f(ptr initializes((0, 340282366920938463463374607431768211456)))",
            "attribute integer does not fit in 64 bits",
        ),
        (
            "attributes #0 = { align=3 }",
            "alignment is not a power of two",
        ),
        (
            "attributes #0 = { align=0 }",
            "alignment is not a power of two",
        ),
        (
            "attributes #0 = { alignstack=3 }",
            "alignment is not a power of two",
        ),
    ] {
        let error = parse_module(source).expect_err(source);
        assert_eq!(error.message, expected, "{source}");
    }
}

/// The review's cases that are accepted, with what C++ makes of them.
#[test]
fn attribute_text_matches_cxx() {
    for (source, expected) in TEXT_CASES {
        let module = parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"));
        verify_module(&module).unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
        let printed = print_module(&module);
        assert!(printed.contains(expected), "{source}:\n{printed}");
    }
}

#[rustfmt::skip]
const VERIFIER_CASES: &[(&str, &str)] = &[
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"nvvm.abi_preserve\"=\"\"\n",
        "\"nvvm.abi_preserve\" takes an unsigned integer: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"nvvm.abi_preserve_control\"=\"\"\n",
        "\"nvvm.abi_preserve_control\" takes an unsigned integer: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"patchable-function-entry\"=\"\"\n",
        "\"patchable-function-entry\" takes an unsigned integer: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"patchable-function-entry-section\"=\"\"\n",
        "\"patchable-function-entry-section\" must not be empty\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"patchable-function-prefix\"=\"\"\n",
        "\"patchable-function-prefix\" takes an unsigned integer: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"tail-pad-to-size\"=\"\"\n",
        "\"tail-pad-to-size\" takes an unsigned integer: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"tail-pad-value\"=\"\"\n",
        "\"tail-pad-value\" takes an unsigned integer: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"unsafe-stack-size\"=\"\"\n",
        "\"unsafe-stack-size\" takes an unsigned integer: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"warn-stack-size\"=\"\"\n",
        "\"warn-stack-size\" takes an unsigned integer: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f() \"alloc-variant-zeroed\"=\"v\" \"alloc-family\"=\"other\"\n",
        "'alloc-variant-zeroed' must name a function belonging to the same 'alloc-family'\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f() \"alloc-variant-zeroed\"=\"g\" \n",
        "'alloc-variant-zeroed' must name a function with 'allockind(\"zeroed\")'\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare fastcc ptr @f(i32) \"alloc-variant-zeroed\"=\"v\" \n",
        "'alloc-variant-zeroed' must name a function with the same calling convention\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f() \"alloc-variant-zeroed\"=\"v\" \n",
        "'alloc-variant-zeroed' must name a function with the same signature\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"alloc-variant-zeroed\"=\"\"\n",
        "'alloc-variant-zeroed' must not be empty\n",
    ),
    (
        "declare i32 @f(i32) allockind(\"free,zeroed\")\n",
        "'allockind(\"free\")' doesn't allow uninitialized, zeroed, or aligned modifiers.\n",
    ),
    (
        "declare ptr @f(i32) allockind(\"free\")\n",
        "'allockind(\"free\")' requires a void or integer return type\n",
    ),
    (
        "declare ptr @f(i32) allockind(\"alloc,uninitialized,zeroed\")\n",
        "'allockind()' can't be both zeroed and uninitialized\n",
    ),
    (
        "declare ptr @f(i32) allockind(\"zeroed\")\n",
        "'allockind()' requires exactly one of alloc, realloc, and free\n",
    ),
    (
        "declare ptr @f(i32, ptr, i64) allocsize(3)\n",
        "'allocsize' element size argument is out of bounds\nptr @f\n",
    ),
    (
        "declare ptr @f(i32, ptr, i64) allocsize(1)\n",
        "'allocsize' element size argument must refer to an integer parameter\nptr @f\n",
    ),
    (
        "declare ptr @f(i32, ptr, i64) allocsize(0,3)\n",
        "'allocsize' number of elements argument is out of bounds\nptr @f\n",
    ),
    (
        "declare ptr @f(i32, ptr, i64) allocsize(0,1)\n",
        "'allocsize' number of elements argument must refer to an integer parameter\nptr @f\n",
    ),
    (
        "%Op = type opaque\n%Rec = type { ptr, [2 x i32] }\ndeclare void @f(ptr byval(target(\"amdgcn.named.barrier\", 0)))\n",
        "'byval' argument has illegal target extension type\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"sign-return-address-harden\"=\"none\"\n",
        "'sign-return-address-harden' present without 'sign-return-address' or 'ptrauth-returns'\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"sign-return-address-key\"=\"a_key\"\n",
        "'sign-return-address-key' present without `sign-return-address`\n",
    ),
    (
        "declare ptr @f(i32) vscale_range(1,3)\n",
        "'vscale_range' maximum must be power-of-two value\nptr @f\n",
    ),
    (
        "declare ptr @f(i32) vscale_range(2,1)\n",
        "'vscale_range' minimum cannot be greater than maximum\nptr @f\n",
    ),
    (
        "declare ptr @f(i32) vscale_range(0,1)\n",
        "'vscale_range' minimum must be greater than 0\nptr @f\n",
    ),
    (
        "declare ptr @f(i32) vscale_range(3,0)\n",
        "'vscale_range' minimum must be power-of-two value\nptr @f\n",
    ),
    (
        "declare align 1 i32 @f()\n",
        "Attribute 'align 1' applied to incompatible type!\nptr @f\n",
    ),
    (
        "%S = type { i32 }\n%Op = type opaque\ndeclare %Op @g()\ndefine void @f() {\n  %r = call align 8 %Op @g()\n  ret void\n}\n",
        "Attribute 'align 8' applied to incompatible type!\n  %r = call align 8 %Op @g()\nInstruction returns a non-scalar type!\n  %r = call align 8 %Op @g()\n",
    ),
    (
        "declare ptr @f(i32) #0\nattributes #0 = { builtin \"z\" cold }\n",
        "Attribute 'builtin' can only be applied to a callsite.\nptr @f\n",
    ),
    (
        "declare void @f(ptr byval({ { <vscale x 4 x i32> } }))\n",
        "Attribute 'byval' does not support unsized types!\nptr @f\n",
    ),
    (
        "declare nocapture ptr @f()\n",
        "Attribute 'captures(none)' does not apply to function return values\nptr @f\n",
    ),
    (
        "declare void @f(ptr captures(ret: address))\n",
        "Attribute 'captures(ret: ...)' requires a pointer return type\nptr @f\n",
    ),
    (
        "declare elementtype(i32) inreg ptr @f()\n",
        "Attribute 'elementtype' can only be applied to a callsite.\nptr @f\n",
    ),
    (
        "declare void @g(ptr)\ndefine void @f(ptr %p) {\n  call void @g(ptr elementtype(i32) nest %p)\n  ret void\n}\n",
        "Attribute 'elementtype' can only be applied to intrinsics and inline asm.\n  call void @g(ptr nest elementtype(i32) %p)\n",
    ),
    (
        "declare void @f(ptr elementtype(i32) nest)\n",
        "Attribute 'elementtype' can only be applied to intrinsics and inline asm.\nptr @f\nAttribute 'elementtype' can only be applied to a callsite.\nptr @f\n",
    ),
    (
        "declare ptr @f(i32) jumptable\n",
        "Attribute 'jumptable' requires 'unnamed_addr'\nptr @f\n",
    ),
    (
        "declare void @f(i32 nest returned)\n",
        "Attribute 'nest' applied to incompatible type!\nptr @f\nIncompatible argument and return types for 'returned' attribute\nptr @f\n",
    ),
    (
        "%S = type { i32 }\n%Op = type opaque\ndeclare void @g(...)\ndefine void @f() {\n  call void (...) @g(ptr sret(i32) poison)\n  ret void\n}\n",
        "Attribute 'sret' cannot be used for vararg call arguments!\n  call void (...) @g(ptr sret(i32) poison)\n",
    ),
    (
        "declare void @f(ptr writable) memory(none)\n",
        "Attribute writable and memory without argmem: write are incompatible!\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"aarch64_new_za\"=\"true\" \"aarch64_in_za\"=\"none\"\n",
        "Attributes 'aarch64_new_za', 'aarch64_in_za', 'aarch64_out_za', 'aarch64_inout_za', 'aarch64_preserves_za' and 'aarch64_za_state_agnostic' are mutually exclusive\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"aarch64_new_zt0\"=\"true\" \"aarch64_in_zt0\"=\"none\"\n",
        "Attributes 'aarch64_new_zt0', 'aarch64_in_zt0', 'aarch64_out_zt0', 'aarch64_inout_zt0', 'aarch64_preserves_zt0' and 'aarch64_za_state_agnostic' are mutually exclusive\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"aarch64_pstate_sm_enabled\"=\"true\" \"aarch64_pstate_sm_compatible\"=\"none\"\n",
        "Attributes 'aarch64_pstate_sm_enabled and aarch64_pstate_sm_compatible' are incompatible!\nptr @f\n",
    ),
    (
        "declare void @f(ptr inreg nest)\n",
        "Attributes 'byval', 'inalloca', 'preallocated', 'inreg', 'nest', 'byref', and 'sret' are incompatible!\nptr @f\n",
    ),
    (
        "declare ptr @f(i32) #0\nattributes #0 = { hot \"z\" cold }\n",
        "Attributes 'hot' and 'cold' are incompatible\n",
    ),
    (
        "declare void @f(ptr inalloca(i32) readonly)\n",
        "Attributes 'inalloca and readonly' are incompatible!\nptr @f\n",
    ),
    (
        "define void @f(i32 %x) unnamed_addr optdebug minsize {\n  ret void\n}\n",
        "Attributes 'minsize and optdebug' are incompatible!\nptr @f\n",
    ),
    (
        "define void @f(i32 %x) unnamed_addr optnone minsize {\n  ret void\n}\n",
        "Attributes 'minsize and optnone' are incompatible!\nptr @f\n",
    ),
    (
        "define void @f(i32 %x) unnamed_addr noinline alwaysinline {\n  ret void\n}\n",
        "Attributes 'noinline and alwaysinline' are incompatible!\nptr @f\n",
    ),
    (
        "define void @f(i32 %x) unnamed_addr optnone optdebug {\n  ret void\n}\n",
        "Attributes 'optdebug and optnone' are incompatible!\nptr @f\n",
    ),
    (
        "define void @f(i32 %x) unnamed_addr optsize optdebug {\n  ret void\n}\n",
        "Attributes 'optsize and optdebug' are incompatible!\nptr @f\n",
    ),
    (
        "define void @f(i32 %x) unnamed_addr optnone optsize {\n  ret void\n}\n",
        "Attributes 'optsize and optnone' are incompatible!\nptr @f\n",
    ),
    (
        "declare void @f(ptr readnone readonly)\n",
        "Attributes 'readnone and readonly' are incompatible!\nptr @f\n",
    ),
    (
        "declare void @f(ptr readnone writeonly)\n",
        "Attributes 'readnone and writeonly' are incompatible!\nptr @f\n",
    ),
    (
        "declare void @f(ptr readonly writeonly)\n",
        "Attributes 'readonly and writeonly' are incompatible!\nptr @f\n",
    ),
    (
        "define void @f(i32 %x) unnamed_addr sanitize_realtime_blocking sanitize_realtime {\n  ret void\n}\n",
        "Attributes 'sanitize_realtime and sanitize_realtime_blocking' are incompatible!\nptr @f\n",
    ),
    (
        "define void @f(i32 %x) unnamed_addr sanitize_concurrency sanitize_thread {\n  ret void\n}\n",
        "Attributes 'sanitize_thread and sanitize_concurrency' are incompatible!\nptr @f\n",
    ),
    (
        "declare signext zeroext ptr @f()\n",
        "Attributes 'zeroext and signext' are incompatible!\nptr @f\n",
    ),
    (
        "declare void @f(ptr readnone writable)\n",
        "Attributes writable and readnone are incompatible!\nptr @f\n",
    ),
    (
        "declare void @f(ptr readonly writable)\n",
        "Attributes writable and readonly are incompatible!\nptr @f\n",
    ),
    (
        "define void @t(ptr %p) {\n  call void asm \"\", \"r\"(ptr elementtype(i32) %p) \n  ret void\n}\n",
        "Elementtype attribute can only be applied for indirect constraints\n  call void asm \"\", \"r\"(ptr elementtype(i32) %p)\n",
    ),
    (
        "declare void @f(ptr nest returned)\n",
        "Incompatible argument and return types for 'returned' attribute\nptr @f\n",
    ),
    (
        "%S = type { i32 }\n%Op = type opaque\ndeclare %Op @g()\ndefine void @f() {\n  %r = call inreg %Op @g()\n  ret void\n}\n",
        "Instruction returns a non-scalar type!\n  %r = call inreg %Op @g()\n",
    ),
    (
        "define void @t(ptr %p) {\n  call void asm \"\", \"*m\"(ptr %p) \n  ret void\n}\n",
        "Operand for indirect constraint must have elementtype attribute\n  call void asm \"\", \"*m\"(ptr %p)\n",
    ),
    (
        "define i64 @f(i32 %x, i32 %y) naked {\n  %z = add i32 %x, 1\n  ret i64 0\n}\n",
        "cannot use argument of naked function\ni32 %x\n",
    ),
    (
        "declare void @f(ptr byref([536870912 x i64]))\n",
        "huge 'byref' arguments are unsupported\nptr @f\n",
    ),
    (
        "declare void @f(ptr byval([536870912 x i64]))\n",
        "huge 'byval' arguments are unsupported\nptr @f\n",
    ),
    (
        "declare void @f(ptr inalloca([536870912 x i64]))\n",
        "huge 'inalloca' arguments are unsupported\nptr @f\n",
    ),
    (
        "declare void @f(ptr preallocated([536870912 x i64]))\n",
        "huge 'preallocated' arguments are unsupported\nptr @f\n",
    ),
    (
        "define void @t(ptr %p) {\n  call void asm \"\", \"r\"(ptr immarg %p) \n  ret void\n}\n",
        "immarg attribute only applies to intrinsics\n  call void asm \"\", \"r\"(ptr immarg %p)\nimmarg may not apply only to call sites\nptr %p\n  call void asm \"\", \"r\"(ptr immarg %p)\n",
    ),
    (
        "declare void @f(ptr nest immarg)\n",
        "immarg attribute only applies to intrinsics\nptr @f\n",
    ),
    (
        "declare void @llvm.fake.thing(b32 immarg )\ndefine void @t() {\n  call void @llvm.fake.thing(b32 5)\n  ret void\n}\n",
        "immarg operand has non-immediate parameter\nb32 5\n  call void @llvm.fake.thing(b32 5)\n",
    ),
    (
        "declare void @llvm.fake.thing(i32 immarg range(i32 0, 0))\ndefine void @t() {\n  call void @llvm.fake.thing(i32 0)\n  ret void\n}\n",
        "immarg value 0 for arg 0 out of range empty-set\n  call void @llvm.fake.thing(i32 0)\n",
    ),
    (
        "declare void @c(ptr inalloca(i32))\ndefine void @t(ptr %q, ptr swifterror %s) {\n  %a = alloca ptr\n  %g = getelementptr inbounds i8, ptr %a, i64 0\n  call void @c(ptr inalloca(i32) %g)\n  ret void\n}\n",
        "inalloca argument for call has mismatched alloca\n  %a = alloca ptr, align 8\n  call void @c(ptr inalloca(i32) %g)\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"allow_direct_access_in_hot_patch_function\"=\"x\"\n",
        "invalid value for 'allow_direct_access_in_hot_patch_function' attribute: x\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"branch-protection-pauth-lr\"=\"x\"\n",
        "invalid value for 'branch-protection-pauth-lr' attribute: x\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"branch-target-enforcement\"=\"x\"\n",
        "invalid value for 'branch-target-enforcement' attribute: x\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"frame-pointer\"=\"\"\n",
        "invalid value for 'frame-pointer' attribute: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"guarded-control-stack\"=\"x\"\n",
        "invalid value for 'guarded-control-stack' attribute: x\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"loader-replaceable\"=\"x\"\n",
        "invalid value for 'loader-replaceable' attribute: x\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"marked_for_windows_hot_patching\"=\"x\"\n",
        "invalid value for 'marked_for_windows_hot_patching' attribute: x\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"no-inline-line-tables\"=\"x\"\n",
        "invalid value for 'no-inline-line-tables' attribute: x\n",
    ),
    (
        "declare \"no-jump-tables\"=\"x\" void @f()\n",
        "invalid value for 'no-jump-tables' attribute: x\n",
    ),
    (
        "declare signext \"no-jump-tables\"=\"x\" ptr @f()\n",
        "invalid value for 'no-jump-tables' attribute: x\nAttribute 'signext' applied to incompatible type!\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"no-signed-zeros-fp-math\"=\"x\"\n",
        "invalid value for 'no-signed-zeros-fp-math' attribute: x\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"profile-sample-accurate\"=\"x\"\n",
        "invalid value for 'profile-sample-accurate' attribute: x\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"sign-return-address\"=\"\"\n",
        "invalid value for 'sign-return-address' attribute: \nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"sign-return-address-harden\"=\"true\" \"ptrauth-returns\"=\"none\"\n",
        "invalid value for 'sign-return-address-harden' attribute: true\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"sign-return-address-key\"=\"true\" \"sign-return-address\"=\"none\"\n",
        "invalid value for 'sign-return-address-key' attribute: true\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"use-sample-profile\"=\"x\"\n",
        "invalid value for 'use-sample-profile' attribute: x\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"mnop-mcount\"=\"\"\n",
        "mnop-mcount only supported with fentry-call\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"modular-format\"=\"p,1,x,a,b\"\n",
        "modular-format attribute first arg index is not an integer\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"modular-format\"=\"p,1,9,a,b\"\n",
        "modular-format attribute first arg index is out of bounds\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"modular-format\"=\"p,x,1,a,b\"\n",
        "modular-format attribute format string index is not an integer\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"modular-format\"=\"p,9,1,a,b\"\n",
        "modular-format attribute format string index is out of bounds\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"modular-format\"=\"p,0,1,a,b\"\n",
        "modular-format attribute format string index must be greater than 0\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"modular-format\"=\"p,1,1,a,\"\n",
        "modular-format attribute implementation name cannot be empty\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"modular-format\"=\"p,1,1,,b\"\n",
        "modular-format attribute modular implementation function name cannot be empty\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"modular-format\"=\"\"\n",
        "modular-format attribute requires at least 5 arguments\nptr @f\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"mrecord-mcount\"=\"\"\n",
        "mrecord-mcount only supported with fentry-call\n",
    ),
    (
        "define internal i64 @f(ptr %p) nounwind nosync willreturn memory(read) \"oracle-function\" {\n  ret i64 0\n}\n",
        "oracle function must be nounwind, nosync and willreturn, must not have side effects and may only read memory through its arguments\nptr @f\n",
    ),
    (
        "define internal i64 @f(ptr %p, ...) nounwind nosync willreturn memory(argmem: read) \"oracle-function\" {\n  ret i64 0\n}\n",
        "oracle function must have a fixed argument list\nptr @f\n",
    ),
    (
        "define i64 @f(ptr %p) nounwind nosync willreturn memory(argmem: read) \"oracle-function\" {\n  ret i64 0\n}\n",
        "oracle function must have local linkage\nptr @f\n",
    ),
    (
        "define internal i32 @f(ptr %p) nounwind nosync willreturn memory(argmem: read) \"oracle-function\" {\n  ret i32 0\n}\n",
        "oracle function must return i64\nptr @f\n",
    ),
    (
        "declare void @c() \ndefine void @t() {\n  call void @c() preallocated(i32)\n  ret void\n}\n",
        "preallocated as a call site attribute can only be on llvm.call.preallocated.arg\n",
    ),
    (
        "declare void @g(ptr)\ndefine void @f(ptr %p) {\n  call void @g(ptr noext preallocated(i32) %p)\n  ret void\n}\n",
        "preallocated operand either requires a preallocated bundle or the call to be musttail (but not both)\nptr %p\n  call void @g(ptr noext preallocated(i32) %p)\n",
    ),
    (
        "declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg)\ndeclare void @llvm.prefetch.p0(ptr readonly captures(none), i32 immarg range(i32 0, 2), i32 immarg range(i32 0, 4), i32 immarg range(i32 0, 2))\ndefine void @t(ptr %p, i32 %x) {\n  call void @llvm.prefetch.p0(ptr %p, i32 range(i32 0, 2) 0, i32 0, i32 0)\n  ret void\n}\n",
        "range for immarg cannot be specified at call-site\n  call void @llvm.prefetch.p0(ptr %p, i32 range(i32 0, 2) 0, i32 0, i32 0)\n",
    ),
    (
        "declare void @f(ptr byval([2 x <vscale x 4 x i32>]))\n",
        "scalable 'byval' arguments are unsupported\nptr @f\n",
    ),
    (
        "declare void @c(ptr swifterror)\ndefine void @t(ptr %q, ptr swifterror %s) {\n  %a = alloca ptr\n  %g = getelementptr inbounds i8, ptr %a, i64 0\n  call void @c(ptr swifterror %g)\n  ret void\n}\n",
        "swifterror argument for call has mismatched alloca\n  %a = alloca ptr, align 8\n  call void @c(ptr swifterror %g)\n",
    ),
    (
        "declare void @g(ptr)\ndefine void @f(ptr %p) {\n  call void @g(ptr nest swifterror %p)\n  ret void\n}\n",
        "swifterror argument for call has mismatched parameter\nptr %p\n  call void @g(ptr nest swifterror %p)\n",
    ),
    (
        "%S = type { i32 }\n%Op = type opaque\ndefine void @f(ptr %fp) {\n  call void %fp(ptr swifterror poison)\n  ret void\n}\n",
        "swifterror argument should come from an alloca or parameter\nptr poison\n  call void %fp(ptr swifterror poison)\n",
    ),
    (
        "declare ptr @v(i32) allockind(\"alloc,zeroed\") \"alloc-family\"=\"fam\"\ndeclare ptr @g(i32) \"alloc-family\"=\"fam\"\ndeclare ptr @f(i32) \"target-features\"=\"x\"\n",
        "target feature 'x' must start with a '+' or '-'\nptr @f\n",
    ),
];

#[rustfmt::skip]
const PARSER_CASES: &[(&str, &str)] = &[
    (
        "declare align 0 ptr @f()\n",
        "1:15: alignment is not a power of two",
    ),
    (
        "declare align 8589934592 ptr @f()\n",
        "1:15: huge alignments are not supported yet",
    ),
    (
        "declare range(ptr 0, 5) ptr @f()\n",
        "1:15: the range must have integer type!",
    ),
    (
        "declare nofpclass(s0x3) ptr @f()\n",
        "1:19: expected nofpclass test mask",
    ),
    (
        "declare nofpclass(0) ptr @f()\n",
        "1:20: invalid mask value for 'nofpclass'",
    ),
    (
        "declare ptr @f(i32) builtin\n",
        "1:21: 'builtin' attribute not valid on function",
    ),
    (
        "declare range(i8 0, 340282366920938463463374607431768211456) ptr @f()\n",
        "1:21: integer is too large for the bit width of specified type",
    ),
    (
        "declare ptr @f(i32) nest\n",
        "1:21: this attribute does not apply to functions",
    ),
    (
        "declare range(i32 5, 5) ptr @f()\n",
        "1:23: the range represent the empty set but limits aren't 0!",
    ),
    (
        "declare dead_on_return(0) ptr @f()\n",
        "1:24: byte count specified must be non-zero",
    ),
    (
        "declare initializes((4,0)) ptr @f()\n",
        "1:28: Invalid (unordered or overlapping) range list",
    ),
    (
        "declare void @f(ptr align 4 hot noundef)\n",
        "1:29: this attribute does not apply to parameters",
    ),
    (
        "declare ptr @f(i32, ptr, i64) allocsize(0,0)\n",
        "1:43: 'allocsize' indices can't refer to the same parameter",
    ),
    (
        "declare ptr @f(i32 captures(ret: none, none))\n",
        "1:44: cannot use 'none' with other component",
    ),
    (
        "declare nest void @f()\n",
        "1:9: this attribute does not apply to return values",
    ),
    (
        "%O = type opaque\ndeclare void @f(%T)\n%T = type { i32 }\n",
        "2:17: invalid type for function argument",
    ),
    (
        "%O = type opaque\ndeclare void @f(void)\n%T = type { i32 }\n",
        "2:17: void type only allowed for function results",
    ),
    (
        "declare void @f() #0\nattributes #0 = { alignstack=0 }\n",
        "2:1: attribute group has no attributes",
    ),
    (
        "declare void @f() #0\nattributes #0 = { align=4294967296 }\n",
        "2:25: expected 32-bit integer (too large)",
    ),
];

#[rustfmt::skip]
const TEXT_CASES: &[(&str, &str)] = &[
    (
        "declare void @f() align(8)\n",
        "declare void @f() align 8",
    ),
    (
        "declare void @f() align (8)\n",
        "declare void @f() align 8",
    ),
    (
        "declare void @f() align 8 align(16)\n",
        "declare void @f() align 16",
    ),
    (
        "declare void @f() nounwind align(8) cold\n",
        "declare void @f()",
    ),
    (
        "declare void @f() #0 align(8)\nattributes #0 = { nounwind }\n",
        "declare void @f()",
    ),
    (
        "declare void @f() align(16) align 8\n",
        "declare void @f() align 8",
    ),
    (
        "declare void @f(ptr nocapture captures(address))\n",
        "declare void @f(ptr captures(address))",
    ),
    (
        "declare void @f(ptr captures(address) nocapture)\n",
        "declare void @f(ptr captures(none))",
    ),
    (
        "declare void @f(ptr nocapture)\n",
        "declare void @f(ptr captures(none))",
    ),
    (
        "declare void @f(ptr nonnull dereferenceable(4) nocapture)\n",
        "declare void @f(ptr nonnull captures(none) dereferenceable(4))",
    ),
    (
        "declare void @f(ptr nocapture noalias)\n",
        "declare void @f(ptr noalias captures(none))",
    ),
    (
        "declare ptr @f(ptr captures(none, ret: address))\n",
        "declare ptr @f(ptr captures(ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(none, ret: provenance))\n",
        "declare ptr @f(ptr captures(ret: provenance))",
    ),
    (
        "declare ptr @f(ptr captures(address, ret: address))\n",
        "declare ptr @f(ptr captures(address))",
    ),
    (
        "declare ptr @f(ptr captures(provenance, ret: provenance))\n",
        "declare ptr @f(ptr captures(provenance))",
    ),
    (
        "declare ptr @f(ptr captures(address, address))\n",
        "declare ptr @f(ptr captures(address))",
    ),
    (
        "declare ptr @f(ptr captures(address, address, ret: address))\n",
        "declare ptr @f(ptr captures(address))",
    ),
    (
        "declare ptr @f(ptr captures(address, address, ret: provenance))\n",
        "declare ptr @f(ptr captures(address, ret: provenance))",
    ),
    (
        "declare ptr @f(ptr captures(address, address_is_null))\n",
        "declare ptr @f(ptr captures(address))",
    ),
    (
        "declare ptr @f(ptr captures(address, address_is_null, ret: address))\n",
        "declare ptr @f(ptr captures(address))",
    ),
    (
        "declare ptr @f(ptr captures(address, address_is_null, ret: provenance))\n",
        "declare ptr @f(ptr captures(address, ret: provenance))",
    ),
    (
        "declare ptr @f(ptr captures(address_is_null, address))\n",
        "declare ptr @f(ptr captures(address))",
    ),
    (
        "declare ptr @f(ptr captures(address_is_null, address, ret: address))\n",
        "declare ptr @f(ptr captures(address))",
    ),
    (
        "declare ptr @f(ptr captures(address_is_null, address, ret: provenance))\n",
        "declare ptr @f(ptr captures(address, ret: provenance))",
    ),
    (
        "declare ptr @f(ptr captures(address_is_null, address_is_null, ret: address))\n",
        "declare ptr @f(ptr captures(address_is_null, ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(address_is_null, address_is_null, ret: provenance))\n",
        "declare ptr @f(ptr captures(address_is_null, ret: provenance))",
    ),
    (
        "declare ptr @f(ptr captures(provenance, address, ret: address))\n",
        "declare ptr @f(ptr captures(address, provenance, ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(provenance, address, ret: provenance))\n",
        "declare ptr @f(ptr captures(address, provenance, ret: provenance))",
    ),
    (
        "declare ptr @f(ptr captures(provenance, address_is_null, ret: address))\n",
        "declare ptr @f(ptr captures(address_is_null, provenance, ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(provenance, address_is_null, ret: provenance))\n",
        "declare ptr @f(ptr captures(address_is_null, provenance, ret: provenance))",
    ),
    (
        "declare ptr @f(ptr captures(provenance, provenance, ret: address))\n",
        "declare ptr @f(ptr captures(provenance, ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(provenance, provenance, ret: provenance))\n",
        "declare ptr @f(ptr captures(provenance))",
    ),
    (
        "declare ptr @f(ptr captures(provenance, read_provenance, ret: address))\n",
        "declare ptr @f(ptr captures(provenance, ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(provenance, read_provenance, ret: provenance))\n",
        "declare ptr @f(ptr captures(provenance))",
    ),
    (
        "declare ptr @f(ptr captures(read_provenance, address, ret: address))\n",
        "declare ptr @f(ptr captures(address, read_provenance, ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(read_provenance, address, ret: provenance))\n",
        "declare ptr @f(ptr captures(address, read_provenance, ret: provenance))",
    ),
    (
        "declare ptr @f(ptr captures(read_provenance, address_is_null, ret: address))\n",
        "declare ptr @f(ptr captures(address_is_null, read_provenance, ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(read_provenance, address_is_null, ret: provenance))\n",
        "declare ptr @f(ptr captures(address_is_null, read_provenance, ret: provenance))",
    ),
    (
        "declare ptr @f(ptr captures(read_provenance, provenance, ret: address))\n",
        "declare ptr @f(ptr captures(provenance, ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(read_provenance, provenance, ret: provenance))\n",
        "declare ptr @f(ptr captures(provenance))",
    ),
    (
        "declare ptr @f(ptr captures(read_provenance, read_provenance, ret: address))\n",
        "declare ptr @f(ptr captures(read_provenance, ret: address))",
    ),
    (
        "declare ptr @f(ptr captures(read_provenance, read_provenance, ret: provenance))\n",
        "declare ptr @f(ptr captures(read_provenance, ret: provenance))",
    ),
    (
        "declare void @f(ptr align(8))\n",
        "declare void @f(ptr align 8)",
    ),
    (
        "declare void @f(ptr align (8))\n",
        "declare void @f(ptr align 8)",
    ),
    (
        "declare void @f(ptr align u0x8)\n",
        "declare void @f(ptr align 8)",
    ),
    (
        "declare void @f(ptr alignstack (8))\n",
        "declare void @f(ptr alignstack(8))",
    ),
    (
        "declare void @f(float alignstack (8))\n",
        "declare void @f(float alignstack(8))",
    ),
    (
        "declare void @f(ptr dereferenceable (4))\n",
        "declare void @f(ptr dereferenceable(4))",
    ),
    (
        "declare void @f(float nofpclass(u0x3))\n",
        "declare void @f(float nofpclass(nan))",
    ),
    (
        "declare void @f(float nofpclass( nan  inf ))\n",
        "declare void @f(float nofpclass(nan inf))",
    ),
    (
        "declare void @f(ptr initializes( (0 , 4) , (8,12) ))\n",
        "declare void @f(ptr initializes((0, 4), (8, 12)))",
    ),
    (
        "declare void @f(float nofpclass(u0x3ff))\n",
        "declare void @f(float nofpclass(all))",
    ),
];

#[test]
fn align_loops_must_be_a_small_power_of_two() {
    let source = r#"
define void @f() "align-loops"="24" {
  ret void
}
"#;
    assert_eq!(
        verifier_output(source),
        "\"align-loops\" must be a power of two: 24\nptr @f\n"
    );
}
