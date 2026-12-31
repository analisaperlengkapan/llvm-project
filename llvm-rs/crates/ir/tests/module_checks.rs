//! The module-level metadata that the verifier checks: module flags,
//! `llvm.ident`, `llvm.commandline` and `llvm.raw.sections`. The messages are
//! those of C++ llvm-as; the metadata numbers are left out because the parser
//! creates the nodes in a different order.

use llvm_rust_ir::{parse_module, verify_module};

fn verify(source: &str) -> String {
    let module = parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    let mut output = String::new();
    for error in verify_module(&module).err().unwrap_or_default() {
        for line in std::iter::once(&error.message).chain(&error.notes) {
            output.push_str(line);
            output.push('\n');
        }
    }
    let mut parts = output.split('!');
    let mut unnumbered = parts.next().unwrap_or_default().to_string();
    for part in parts {
        unnumbered.push('!');
        let rest = part.trim_start_matches(|digit: char| digit.is_ascii_digit());
        unnumbered.push_str(if rest.len() < part.len() { "_" } else { "" });
        unnumbered.push_str(rest);
    }
    unnumbered
}

#[test]
fn module_flag_structure_matches_cxx() {
    let source = r#"!0 = !{i32 1}
!1 = !{!"foo", !"foo", i32 42}
!2 = !{i32 999, !"foo", i32 43}
!3 = !{i32 1, i32 1, i32 44}
!4 = !{i32 3, !"bla", i32 45}
!5 = !{i32 3, !"bla", !{i32 46}}
!6 = !{i32 3, !"bla", !{i32 47, i32 48}}
!7 = !{i32 1, !"foo", i32 49}
!8 = !{i32 2, !"foo", i32 50}
!9 = !{i32 2, !"bar", i32 51}
!10 = !{i32 3, !"bar", !{!"bar", i32 51}}
!16 = !{i32 5, !"flag-2", i32 56}
!17 = !{i32 5, !"flag-3", i32 57}
!18 = !{i32 5, !"flag-4", !{i32 57}}
!19 = !{i32 7, !"max", !"max"}
!20 = !{i32 8, !"min", !"min"}
!21 = !{i32 8, !"min", i32 -1}
!11 = !{i32 3, !"bar", !{!"no-such-flag", i32 52}}
!12 = !{i32 1, !"flag-0", i32 53}
!13 = !{i32 3, !"bar", !{!"flag-0", i32 54}}
!14 = !{i32 1, !"flag-1", i32 55}
!15 = !{i32 3, !"bar", !{!"flag-1", i32 55}}
!llvm.module.flags = !{!0, !1, !2, !3, !4, !5, !6, !7, !8, !9, !10, !11, !12, !13, !14, !15, !16, !17, !18, !19, !20, !21}
"#;
    let expected = "incorrect number of operands in module flag\n!_ = !{i32 1}\ninvalid behavior operand in module flag (expected constant integer)\n!\"foo\"\ninvalid behavior operand in module flag (unexpected constant)\ni32 999\ninvalid ID operand in module flag (expected metadata string)\ni32 1\ninvalid value for 'require' module flag (expected metadata pair)\ni32 45\ninvalid value for 'require' module flag (expected metadata pair)\n!_ = !{i32 46}\ninvalid value for 'require' module flag (first value operand should be a string)\ni32 47\nmodule flag identifiers must be unique (or of 'require' type)\n!\"foo\"\ninvalid value for 'append'-type module flag (expected a metadata node)\ni32 56\ninvalid value for 'append'-type module flag (expected a metadata node)\ni32 57\ninvalid value for 'max' module flag (expected constant integer)\n!\"max\"\ninvalid value for 'min' module flag (expected constant non-negative integer)\n!\"min\"\ninvalid value for 'min' module flag (expected constant non-negative integer)\ni32 -1\ninvalid requirement on flag, flag is not present in module\n!\"no-such-flag\"\ninvalid requirement on flag, flag does not have the required value\n!\"flag-0\"\n";
    assert_eq!(verify(source), expected);
}

#[test]
fn module_flag_values_match_cxx() {
    let source = r#"!llvm.module.flags = !{!0, !1, !2, !3, !4, !5, !6}
!0 = !{i32 1, !"wchar_size", i32 0}
!1 = !{i32 1, !"long-double-type", !"bogus"}
!2 = !{i32 1, !"float-abi", !"softfp"}
!3 = !{i32 1, !"thread-model", !"multi"}
!4 = !{i32 1, !"target-abi", !""}
!5 = !{i32 1, !"exception-model", !"seh"}
!6 = !{i32 1, !"debugger-tuning", i32 1}
"#;
    let expected = "wchar_size metadata requires constant positive integer argument\ninvalid long-double-type metadata value\n!_ = !{i32 1, !\"long-double-type\", !\"bogus\"}\ninvalid float-abi metadata value\n!_ = !{i32 1, !\"float-abi\", !\"softfp\"}\ninvalid thread-model metadata value\n!_ = !{i32 1, !\"thread-model\", !\"multi\"}\ntarget-abi metadata requires a non-empty string argument\n!_ = !{i32 1, !\"target-abi\", !\"\"}\ninvalid exception-model metadata value\n!_ = !{i32 1, !\"exception-model\", !\"seh\"}\ndebugger-tuning metadata requires a non-empty string argument\n!_ = !{i32 1, !\"debugger-tuning\", i32 1}\n";
    assert_eq!(verify(source), expected);
}

#[test]
fn module_flag_behavior_and_requirements_match_cxx() {
    let source = r#"!llvm.module.flags = !{!0, !1, !2}
!0 = !{i32 2, !"long-double-type", !"fp128"}
!1 = !{i32 1, !"SemanticInterposition", float 1.}
!2 = !{i32 1, !"aarch64-elf-pauthabi-platform", i32 2}
"#;
    let expected = "long-double-type module flag must use 'error' merge behavior\n!_ = !{i32 2, !\"long-double-type\", !\"fp128\"}\nSemanticInterposition metadata requires constant integer argument\neither both or no 'aarch64-elf-pauthabi-platform' and 'aarch64-elf-pauthabi-version' module flags must be present\n";
    assert_eq!(verify(source), expected);
}

#[test]
fn a_cg_profile_entry_must_be_a_triple_of_a_function_and_an_integer() {
    let source = r#"declare void @b()
declare void @a()
!llvm.module.flags = !{!0}
!0 = !{i32 5, !"CG Profile", !1}
!1 = !{!2, !"", !3, !4, !5, !6, !7, !8}
!2 = !{ptr @a, ptr @b, i64 32}
!3 = !{ptr @a, ptr @b}
!4 = !{ptr @a, ptr @b, i64 32, i64 32}
!5 = !{!"a", ptr @b, i64 32}
!6 = !{ptr @a, !"b", i64 32}
!7 = !{ptr @a, ptr @b, !""}
!8 = !{ptr @a, ptr @b, null}
"#;
    let expected = "expected a MDNode triple\n!\"\"\nexpected a MDNode triple\n!_ = !{ptr @a, ptr @b}\nexpected a MDNode triple\n!_ = !{ptr @a, ptr @b, i64 32, i64 32}\nexpected a Function or null\n!\"a\"\nexpected a Function or null\n!\"b\"\nexpected an integer constant\n!\"\"\nexpected an integer constant\n";
    assert_eq!(verify(source), expected);
}

#[test]
fn ident_commandline_and_raw_sections_match_cxx() {
    let source = r#"!llvm.ident = !{!0, !1}
!llvm.commandline = !{!2}
!llvm.raw.sections = !{!3, !4, !5}
!0 = !{!"ok"}
!1 = !{!"a", !"b"}
!2 = !{i32 1}
!3 = !{!"__mydata", i32 0, i32 0, !"data"}
!4 = !{!"__mydata", i32 8, i32 1, !"data"}
!5 = !{i32 0, i32 8, i32 0, !"data"}
"#;
    let expected = "incorrect number of operands in llvm.ident metadata\n!_ = !{!\"a\", !\"b\"}\ninvalid value for llvm.commandline metadata entry operand(the operand should be a string)\ni32 1\nllvm.raw.sections entry operand 1 must be a power of two (alignment)\n!_ = !{!\"__mydata\", i32 0, i32 0, !\"data\"}\nllvm.raw.sections entry operand 2 must be zero (flags are reserved for future use)\n!_ = !{!\"__mydata\", i32 8, i32 1, !\"data\"}\nllvm.raw.sections entry operand 0 must be a string (section name)\n!_ = !{i32 0, i32 8, i32 0, !\"data\"}\n";
    assert_eq!(verify(source), expected);
}

#[test]
fn a_cg_profile_value_that_is_not_a_node_is_accepted() {
    // divergence D-0058: C++ fails an assertion on the cast to MDNode.
    let source = "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"CG Profile\", !\"\"}\n";
    assert_eq!(verify(source), "");
}

#[test]
fn well_formed_module_metadata_verifies() {
    for source in [
        "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"wchar_size\", i32 4}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"debugger-tuning\", !\"wombat\"}\n",
        "!llvm.module.flags = !{!0, !1}\n!0 = !{i32 1, !\"wchar_size\", i32 4}\n!1 = !{i32 3, !\"bar\", !{!\"wchar_size\", i32 4}}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"long-double-type\", !\"x86_fp80\"}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"float-abi\", !\"hard\"}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"thread-model\", !\"single\"}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"target-abi\", !\"aapcs\"}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"exception-model\", !\"wasm\"}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"SemanticInterposition\", i32 0}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 1, !\"amdgpu.xnack\", i32 1}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 7, !\"amdgpu.buffer.oob.mode\", i32 2}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 5, !\"x\", !1}\n!1 = !{!\"a\"}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 6, !\"x\", !1}\n!1 = !{!\"a\"}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 7, !\"x\", i32 0}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 8, !\"x\", i32 0}\n",
        "!llvm.module.flags = !{!0}\n!0 = !{i32 6, !\"Linker Options\", !1}\n!1 = !{!\"-x\"}\n!llvm.linker.options = !{!1}\n",
        "!llvm.ident = !{!0}\n!0 = !{!\"clang version\"}\n",
        "!llvm.raw.sections = !{!0}\n!0 = !{!\"__mydata\", i32 8, i64 0, !\"data\"}\n",
    ] {
        assert_eq!(verify(source), "", "{source}");
    }
}

#[test]
fn require_logical_pointer_rejects_gep_and_alloca() {
    let source = r#"
define void @f(ptr %src) {
entry:
  %ptr = getelementptr i8, ptr %src, i32 0
  %tmp = alloca i32
  ret void
}

!llvm.module.flags = !{!0}
!0 = !{i32 1, !"require-logical-pointer", i32 1}
"#;
    assert_eq!(
        verify(source),
        "Non-logical getelementptr disallowed for this module.\n  %ptr = getelementptr i8, \
         ptr %src, i32 0\nNon-logical alloca disallowed for this module.\n  %tmp = alloca \
         i32, align 4\n"
    );
}

#[test]
fn errno_tbaa_requires_a_struct_tag_root() {
    assert_eq!(
        verify("!llvm.errno.tbaa = !{}\n").lines().next(),
        Some("llvm.errno.tbaa must have at least one operand")
    );
    let source = r#"
!llvm.errno.tbaa = !{!0}
!0 = !{!1, i64 0, !1}
!1 = !{!"int", !2, i64 0}
!2 = !{!"omnipotent char", !3, i64 0}
!3 = !{!"Simple C/C++ TBAA"}
"#;
    assert_eq!(
        verify(source).lines().next(),
        Some(
            "Malformed struct tag metadata: base and access-type should be non-null and point to Metadata nodes"
        )
    );
}
