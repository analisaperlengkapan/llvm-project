use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use llvm_rust_bitcode::{read_bitcode, write_bitcode};
use llvm_rust_ir::{
    BinOp, ConstExpr, ConstKind, Constant, DebugLocation, InstKind, Instruction, Metadata,
    MetadataAttachment, Module, Operand, parse_module, print_module, verify_module,
};

fn corpus() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
    let mut files: Vec<PathBuf> = fs::read_dir(root)
        .expect("corpus directory")
        .map(|entry| entry.expect("corpus entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "ll"))
        .collect();
    files.sort();
    files
}

/// Replaces `#N` attribute-group references with the group body so that a
/// round trip through bitcode can be compared without preserving the original
/// grouping layout.
/// Rewrites group-only spellings (`alignstack=16`) to the inline spelling
/// (`alignstack(16)`) used after groups are expanded.
fn normalize_group_body(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut quoted = false;
    let mut escaped = false;
    while index < bytes.len() {
        let ch = text[index..]
            .chars()
            .next()
            .expect("index is a char boundary");
        if quoted {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            index += ch.len_utf8();
            continue;
        }
        if ch == '"' {
            quoted = true;
            out.push('"');
            index += 1;
            continue;
        }
        if text[index..].starts_with("alignstack=") {
            let value_start = index + "alignstack=".len();
            let mut value_end = value_start;
            while value_end < bytes.len() && bytes[value_end].is_ascii_digit() {
                value_end += 1;
            }
            if value_end > value_start {
                out.push_str("alignstack(");
                out.push_str(&text[value_start..value_end]);
                out.push(')');
                index = value_end;
                continue;
            }
        }
        if text[index..].starts_with("align=") {
            out.push_str("align ");
            index += "align=".len();
            continue;
        }
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn inline_attr_groups(text: &str) -> String {
    let mut groups = HashMap::new();
    let mut body = Vec::new();
    for line in text.lines() {
        if line.starts_with("; Function Attrs:") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("attributes #")
            && let Some((id, tail)) = rest.split_once(" = { ")
            && let Some(inner) = tail.strip_suffix(" }")
        {
            groups.insert(format!("#{id}"), normalize_group_body(inner));
            continue;
        }
        body.push(line);
    }
    let result = collapse_alignments(replace_group_refs(&body.join("\n"), &groups));
    result.trim_end().to_string()
}

fn collapse_alignments(text: String) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut quoted = false;
    let mut escaped = false;
    while index < bytes.len() {
        let ch = text[index..]
            .chars()
            .next()
            .expect("index is a char boundary");
        if quoted {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            index += ch.len_utf8();
            continue;
        }
        if ch == '"' {
            quoted = true;
            out.push('"');
            index += 1;
            continue;
        }
        if text[index..].starts_with("align ") {
            let value_start = index + "align ".len();
            let mut value_end = value_start;
            while value_end < bytes.len() && bytes[value_end].is_ascii_digit() {
                value_end += 1;
            }
            if value_end > value_start {
                let mut tail_start = value_end;
                while tail_start < bytes.len() && bytes[tail_start].is_ascii_whitespace() {
                    tail_start += 1;
                }
                if text[tail_start..].starts_with("align ") {
                    index = tail_start;
                    continue;
                }
            }
        }
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn replace_group_refs(text: &str, groups: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut chars = text.char_indices().peekable();
    let mut quoted = false;
    while let Some((index, ch)) = chars.next() {
        if ch == '"' {
            quoted = !quoted;
            out.push(ch);
            continue;
        }
        if ch == '\\' && quoted {
            out.push(ch);
            if let Some((_, next)) = chars.next() {
                out.push(next);
            }
            continue;
        }
        if ch == '#' && !quoted {
            let mut end = index + 1;
            for (offset, next) in text[index + 1..].char_indices() {
                if !next.is_ascii_digit() {
                    break;
                }
                end = index + 1 + offset + next.len_utf8();
            }
            let reference = &text[index..end];
            if let Some(expansion) = groups.get(reference) {
                out.push_str(expansion);
                while let Some((next_index, _)) = chars.peek() {
                    if *next_index < end {
                        chars.next();
                    } else {
                        break;
                    }
                }
                continue;
            }
        }
        out.push(ch);
    }
    out
}

#[test]
fn rust_bitcode_round_trip_matches_text() {
    let files = corpus();
    assert!(!files.is_empty(), "corpus is empty");
    for path in files {
        // Repeated memory effects and AArch64 target clauses are
        // canonicalized. Distinct locations share a DEBUG_LOC record, so their
        // textual identity changes by design.
        if path.file_name().is_some_and(|name| {
            matches!(
                name.to_str(),
                Some(
                    "memory_effects.ll"
                        | "memory_groups.ll"
                        | "aarch64_memory.ll"
                        | "distinct_location.ll"
                )
            )
        }) {
            continue;
        }
        let source = fs::read_to_string(&path).expect("read corpus file");
        let mut module = parse_module(&source).expect("parse corpus file");
        let before = print_module(&module);
        let bytes = write_bitcode(&mut module).expect("write bitcode");
        let read = read_bitcode(&bytes).expect("read bitcode");
        let after = print_module(&read);
        assert_eq!(
            inline_attr_groups(&before),
            inline_attr_groups(&after),
            "round trip changed {}",
            path.display()
        );
    }
}

#[test]
fn round_trips_exception_handling() {
    let source = r#"
declare i32 @may_throw()
declare i32 @__gxx_personality_v0(...)

define i32 @f() personality ptr @__gxx_personality_v0 {
entry:
  %r = invoke i32 @may_throw() to label %normal unwind label %lpad

normal:
  ret i32 %r

lpad:
  %lp = landingpad { ptr, i32 } cleanup catch ptr null filter [0 x ptr] zeroinitializer
  resume { ptr, i32 } %lp
}
"#;
    let mut module = parse_module(source).expect("parse exception handling");
    let bytes = write_bitcode(&mut module).expect("write exception handling");
    let read = read_bitcode(&bytes).expect("read exception handling");
    let text = print_module(&read);
    assert!(
        text.contains("personality ptr @__gxx_personality_v0"),
        "{text}"
    );
    assert!(
        text.contains(
            "%r = invoke i32 @may_throw()\n          to label %normal unwind label %lpad"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "landingpad { ptr, i32 }\n          cleanup\n          catch ptr null\n          filter [0 x ptr] zeroinitializer"
        ),
        "{text}"
    );
    assert!(text.contains("resume { ptr, i32 } %lp"), "{text}");
}

#[test]
fn round_trips_gc_names_numbered_by_first_use() {
    // MODULE_GCNAME records list each name once, in the order functions
    // first use it; a function record gives its 1-based index, 0 for none.
    let source = r#"
declare void @a() gc "second"
define void @b() gc "first" {
  ret void
}
declare void @c()
define void @d() gc "second" {
  ret void
}
declare void @e() gc "first"
"#;
    let mut module = parse_module(source).expect("parse gc names");
    let bytes = write_bitcode(&mut module).expect("write gc names");
    let read = read_bitcode(&bytes).expect("read gc names");
    let text = print_module(&read);
    for expected in [
        "declare void @a() gc \"second\"",
        "define void @b() gc \"first\" {",
        "declare void @c()\n",
        "define void @d() gc \"second\" {",
        "declare void @e() gc \"first\"",
    ] {
        assert!(text.contains(expected), "missing `{expected}` in\n{text}");
    }
}

#[test]
fn round_trips_windows_exception_handling() {
    let source = r#"
declare void @may_throw()
declare i32 @__CxxFrameHandler3(...)
declare void @dtor(ptr)

define void @f() personality ptr @__CxxFrameHandler3 {
entry:
  invoke void @may_throw() to label %cont unwind label %dispatch

dispatch:
  %cs = catchswitch within none [label %catch1, label %catch2] unwind label %cleanup

catch1:
  %cp1 = catchpad within %cs [ptr null, i32 64, ptr null]
  catchret from %cp1 to label %cont

catch2:
  %cp2 = catchpad within %cs [ptr null, i32 64, ptr null]
  catchret from %cp2 to label %cont

cleanup:
  %lp = cleanuppad within none [ptr @dtor]
  cleanupret from %lp unwind to caller

cont:
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse windows exception handling");
    let bytes = write_bitcode(&mut module).expect("write windows exception handling");
    let read = read_bitcode(&bytes).expect("read windows exception handling");
    let text = print_module(&read);
    assert!(
        text.contains(
            "%cs = catchswitch within none [label %catch1, label %catch2] unwind label %cleanup"
        ),
        "{text}"
    );
    assert!(
        text.contains("%cp1 = catchpad within %cs [ptr null, i32 64, ptr null]"),
        "{text}"
    );
    assert!(text.contains("catchret from %cp1 to label %cont"), "{text}");
    assert!(
        text.contains("%lp = cleanuppad within none [ptr @dtor]"),
        "{text}"
    );
    assert!(
        text.contains("cleanupret from %lp unwind to caller"),
        "{text}"
    );
}

#[test]
fn scoped_memory_overrides_are_visible_after_round_trip() {
    let source = r#"declare void @callee()
declare void @inline_legacy(ptr) readnone #0
declare void @inline_modern(ptr) memory(argmem: write) #1

define void @caller() {
entry:
  call void @callee() readnone #0
  ret void
}

attributes #0 = { memory(argmem: write) }
attributes #1 = { readnone }
"#;
    let mut module = parse_module(source).expect("parse scoped memory");
    let bytes = write_bitcode(&mut module).expect("write scoped memory");
    let read = read_bitcode(&bytes).expect("read scoped memory");
    let text = print_module(&read);
    assert!(
        text.contains("declare void @inline_legacy(ptr) #0"),
        "{text}"
    );
    assert!(
        text.contains("declare void @inline_modern(ptr) #1"),
        "{text}"
    );
    assert!(
        text.contains("attributes #0 = { memory(argmem: write) }"),
        "{text}"
    );
    assert!(text.contains("attributes #1 = { memory(none) }"), "{text}");
    assert!(text.contains("call void @callee() #0"), "{text}");
}

#[test]
fn aarch64_target_memory_survives_disassemble_assemble() {
    let source = r#"target triple = "aarch64-unknown-linux-gnu"
declare void @callee()
declare void @read_default_write_inaccessible() memory(read, inaccessiblemem: write, target_mem: write)

define void @caller() {
entry:
  call void @callee() memory(read, inaccessiblemem: write, target_mem: write)
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse AArch64 memory");
    let bytes = write_bitcode(&mut module).expect("write AArch64 memory");
    let read = read_bitcode(&bytes).expect("read AArch64 memory");
    let text = print_module(&read);
    assert!(
        text.contains("declare void @read_default_write_inaccessible() #0"),
        "{text}"
    );
    assert!(
        text.contains(
            "attributes #0 = { memory(read, inaccessiblemem: write, target_mem: write) }"
        ),
        "{text}"
    );
    assert!(text.contains("call void @callee() #0"), "{text}");

    let mut reparsed = parse_module(&text).expect("reparse AArch64 disassembly");
    let second = write_bitcode(&mut reparsed).expect("rewrite AArch64 memory");
    let second_read = read_bitcode(&second).expect("reread AArch64 memory");
    assert_eq!(text, print_module(&second_read));
}

#[test]
fn disassemble_assemble_preserves_unnamed_slots() {
    let source = "declare void @0()\n\n@1 = global i32 1\n";
    let mut module = parse_module(source).expect("parse numeric slots");
    let text = print_module(&module);
    assert!(text.contains("@0 = global i32 1"), "{text}");
    assert!(text.contains("declare void @1()"), "{text}");

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    let after = print_module(&read);
    assert_eq!(text, after);
    assert!(
        !after.contains("@\"0\""),
        "slot became a quoted name: {after}"
    );

    let mut reparsed = parse_module(&after).expect("reparse disassembly");
    let second = write_bitcode(&mut reparsed).expect("rewrite bitcode");
    let second_read = read_bitcode(&second).expect("reread bitcode");
    assert_eq!(after, print_module(&second_read));
}

#[test]
fn mixed_named_and_unnamed_slots_match_ir_order() {
    let source = r#"
define i32 @f(i32 %named, i32) {
named_block:
  %x = add i32 %0, 1
  br label %next
next:
  %2 = add i32 %x, 2
  %y = add i32 %2, 3
  ret i32 %y
}
"#;
    let mut module = parse_module(source).expect("parse mixed slots");
    let before = print_module(&module);
    assert!(before.contains("i32 %named, i32 %0"), "{before}");
    assert!(before.contains("%1 = add i32 %x, 2"), "{before}");

    let bytes = write_bitcode(&mut module).expect("write mixed slots");
    let read = read_bitcode(&bytes).expect("read mixed slots");
    let after = print_module(&read);
    assert!(after.contains("i32 %named, i32 %0"), "{after}");
    assert!(after.contains("%1 = add i32 %x, 2"), "{after}");
    assert!(!after.contains("%2 = add i32 %x, 2"), "{after}");
}

#[test]
fn repeated_group_memory_and_vscale_survive_bitcode() {
    let source = r#"
declare i32 @load(ptr) #0
declare void @f() #1

attributes #0 = { readnone }
attributes #0 = { memory(read) }
attributes #1 = { nounwind }
attributes #1 = { vscale_range(2) vscale_range(0) }
"#;
    let mut module = parse_module(source).expect("parse repeated groups");
    let before = print_module(&module);
    assert!(before.contains("memory(read)"), "{before}");
    assert!(!before.contains("memory(none)"), "{before}");
    assert!(before.contains("vscale_range(2,2)"), "{before}");

    let bytes = write_bitcode(&mut module).expect("write repeated groups");
    let read = read_bitcode(&bytes).expect("read repeated groups");
    let after = print_module(&read);
    assert!(after.contains("memory(read)"), "{after}");
    assert!(!after.contains("memory(none)"), "{after}");
    assert!(after.contains("vscale_range(2,2)"), "{after}");
}

#[test]
fn empty_parameter_name_is_unnamed_through_bitcode() {
    let source = r#"
define void @f(i32 %"") {
  br label %2

2:
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse empty parameter name");
    let text = print_module(&module);
    assert!(text.contains("define void @f(i32 %0)"), "{text}");
    assert!(text.contains("br label %2"), "{text}");
    assert!(text.contains("2:"), "{text}");
    assert!(!text.contains("%\"\""), "{text}");

    let bytes = write_bitcode(&mut module).expect("write empty parameter name");
    let read = read_bitcode(&bytes).expect("read empty parameter name");
    assert_eq!(text, print_module(&read));

    let mut reparsed = parse_module(&print_module(&read)).expect("reparse disassembly");
    let second = write_bitcode(&mut reparsed).expect("rewrite disassembly");
    let second_read = read_bitcode(&second).expect("reread disassembly");
    assert_eq!(text, print_module(&second_read));
}

#[test]
fn explicit_numeric_names_stay_quoted() {
    let source = "declare void @\"0\"()\n";
    let module = parse_module(source).expect("parse quoted numeric name");
    let text = print_module(&module);
    assert!(text.contains("declare void @\"0\"()"), "{text}");
}

#[test]
fn shared_attribute_lists_are_not_charged_per_declaration() {
    let params = (0..128)
        .map(|index| {
            format!("ptr noalias nocapture nonnull readonly align 8 dereferenceable(8) %p{index}")
        })
        .collect::<Vec<_>>()
        .join(", ");
    let source = (0..100)
        .map(|index| format!("declare void @f{index}({params})"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut module = parse_module(&source).expect("parse shared attribute corpus");
    let bytes = write_bitcode(&mut module).expect("write shared attribute corpus");
    assert!(
        bytes.len() < 100_000,
        "writer did not share attribute lists"
    );
    let read = read_bitcode(&bytes).expect("read shared attribute corpus");
    assert_eq!(read.functions.len(), 100);
    let first = read
        .functions
        .iter()
        .next()
        .expect("function")
        .1
        .param_attrs_arc(0)
        .expect("attrs")
        .clone();
    for (_, function) in read.functions.iter() {
        assert!(std::sync::Arc::ptr_eq(
            &first,
            function.param_attrs_arc(0).expect("attrs")
        ));
    }
}

#[test]
fn collapse_alignments_ignores_quoted_strings() {
    let quoted = "declare void @f() \"align 16 align 32\"";
    assert_eq!(collapse_alignments(quoted.to_string()), quoted);
    assert_eq!(
        collapse_alignments("declare void @f() align 16 align 32".to_string()),
        "declare void @f() align 32"
    );
}

#[test]
fn round_trips_function_local_aggregate_constants() {
    let source = r#"
define i32 @literal_extract() {
entry:
  %x = extractvalue { i32, i32 } { i32 7, i32 8 }, 1
  ret i32 %x
}

define { i32, i32 } @literal_insert() {
entry:
  %x = insertvalue { i32, i32 } { i32 7, i32 8 }, i32 9, 0
  ret { i32, i32 } %x
}
"#;
    let mut module = parse_module(source).expect("parse local aggregate constants");
    let bytes = write_bitcode(&mut module).expect("write local aggregate constants");
    let read = read_bitcode(&bytes).expect("read local aggregate constants");
    let text = print_module(&read);
    assert!(
        text.contains("%x = extractvalue { i32, i32 } { i32 7, i32 8 }, 1"),
        "{text}"
    );
    assert!(
        text.contains("%x = insertvalue { i32, i32 } { i32 7, i32 8 }, i32 9, 0"),
        "{text}"
    );
}

#[test]
fn round_trips_va_arg() {
    let source = r#"
%struct.S = type { i32, i64 }

define void @f(ptr %ap) {
entry:
  %a = va_arg ptr %ap, i32
  %b = va_arg ptr %ap, <4 x i32>
  %c = va_arg ptr %ap, %struct.S
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse va_arg");
    let bytes = write_bitcode(&mut module).expect("write va_arg");
    let read = read_bitcode(&bytes).expect("read va_arg");
    let text = print_module(&read);
    assert!(text.contains("%a = va_arg ptr %ap, i32"), "{text}");
    assert!(text.contains("%b = va_arg ptr %ap, <4 x i32>"), "{text}");
    assert!(text.contains("%c = va_arg ptr %ap, %struct.S"), "{text}");
}

/// A label's name is required: an empty one is stored as no string, as in
/// C++, and printed as `name: ""` so that the text reads back. C++ prints no
/// name and then rejects its own output (divergence D-0015).
#[test]
fn empty_label_name_reads_back_through_bitcode() {
    let source = r#"!named = !{!0}

!0 = !DILabel(scope: !1, name: "", file: !2, line: 1)
!1 = distinct !DISubprogram(name: "f", scope: !2, file: !2, type: !3, spFlags: 0)
!2 = !DIFile(filename: "a.c", directory: "d")
!3 = !DISubroutineType(types: !4)
!4 = !{}
"#;
    let mut module = parse_module(source).expect("parse empty label name");
    verify_module(&module).expect("verify empty label name");
    assert!(print_module(&module).ends_with(source));
    let bytes = write_bitcode(&mut module).expect("write empty label name");
    let read = read_bitcode(&bytes).expect("read empty label name");
    let text = print_module(&read);
    assert!(text.ends_with(source), "{text}");
    parse_module(&text).expect("reparse empty label name");
}

#[test]
fn round_trips_forward_element_operands() {
    let source = r#"
define i32 @f(i32 %n) {
entry:
  br label %def
use:
  %x = extractelement <2 x i32> %v, i32 0
  ret i32 %x
def:
  %v = insertelement <2 x i32> zeroinitializer, i32 %n, i32 0
  ret i32 0
}
"#;
    let mut module = parse_module(source).expect("parse forward element operand");
    let bytes = write_bitcode(&mut module).expect("write forward element operand");
    let read = read_bitcode(&bytes).expect("read forward element operand");
    let text = print_module(&read);
    assert!(
        text.contains("%x = extractelement <2 x i32> %v, i32 0"),
        "{text}"
    );
    assert!(
        text.contains("%v = insertelement <2 x i32> zeroinitializer, i32 %n, i32 0"),
        "{text}"
    );
}

#[test]
fn round_trips_scalable_extractelement_constant_expression() {
    let source = r#"
@e = global i32 extractelement (<vscale x 2 x i32> zeroinitializer, i32 2)
"#;
    let mut module = parse_module(source).expect("parse scalable extractelement expression");
    let bytes = write_bitcode(&mut module).expect("write scalable extractelement expression");
    let read = read_bitcode(&bytes).expect("read scalable extractelement expression");
    let text = print_module(&read);
    assert!(
        text.contains("@e = global i32 extractelement (<vscale x 2 x i32> zeroinitializer, i32 2)"),
        "{text}"
    );
}

#[test]
fn round_trips_extended_scalable_shuffle_constant_expression() {
    let source = r#"
define <vscale x 8 x i32> @widen() {
  ret <vscale x 8 x i32> shufflevector (<vscale x 4 x i32> insertelement (<vscale x 4 x i32> poison, i32 5, i32 1), <vscale x 4 x i32> poison, <vscale x 8 x i32> zeroinitializer)
}

define <vscale x 2 x i32> @narrow() {
  ret <vscale x 2 x i32> shufflevector (<vscale x 4 x i32> insertelement (<vscale x 4 x i32> poison, i32 5, i32 1), <vscale x 4 x i32> poison, <vscale x 2 x i32> zeroinitializer)
}
"#;
    let mut module = parse_module(source).expect("parse extended scalable shuffles");
    let bytes = write_bitcode(&mut module).expect("write extended scalable shuffles");
    let read = read_bitcode(&bytes).expect("read extended scalable shuffles");
    let text = print_module(&read);
    assert!(text.contains("ret <vscale x 8 x i32> poison"), "{text}");
    assert!(text.contains("ret <vscale x 2 x i32> poison"), "{text}");
}

#[test]
fn round_trips_no_cfi_constant_expression() {
    let source = r#"
@a = global ptr no_cfi @f
define void @g() {
entry:
  call void no_cfi @f()
  ret void
}
declare void @f()
"#;
    let mut module = parse_module(source).expect("parse no_cfi expression");
    let bytes = write_bitcode(&mut module).expect("write no_cfi expression");
    let read = read_bitcode(&bytes).expect("read no_cfi expression");
    let text = print_module(&read);
    assert!(text.contains("@a = global ptr no_cfi @f"), "{text}");
    assert!(text.contains("call void no_cfi @f()"), "{text}");
    assert!(text.contains("declare void @f()"), "{text}");
}

#[test]
fn round_trips_short_form_forward_indirect_call() {
    let source = r#"
define void @caller() {
entry:
  br label %def
call:
  call void %fp(ptr %fp)
  ret void
def:
  %fp = load ptr, ptr null
  br label %call
}
"#;
    let mut module = parse_module(source).expect("parse short-form forward call");
    let bytes = write_bitcode(&mut module).expect("write short-form forward call");
    let read = read_bitcode(&bytes).expect("read short-form forward call");
    let text = print_module(&read);
    assert!(text.contains("call void %fp(ptr %fp)"), "{text}");
}

#[test]
fn round_trips_blockaddress_and_indirectbr() {
    let source = r#"
@dispatch = global ptr blockaddress(@f, %case_a)
@dispatch_aligned = global ptr blockaddress(@f, %case_b), align 8

define void @f(i1 %c) {
entry:
  br i1 %c, label %case_a, label %case_b

case_a:
  br label %exit

case_b:
  br label %exit

exit:
  %target = phi ptr [ blockaddress(@f, %case_a), %case_a ], [ blockaddress(@f, %case_b), %case_b ]
  indirectbr ptr %target, [label %case_a, label %case_b]
}

define void @empty(ptr %target) {
entry:
  indirectbr ptr %target, []
}
"#;
    let mut module = parse_module(source).expect("parse blockaddress");
    let bytes = write_bitcode(&mut module).expect("write blockaddress");
    let read = read_bitcode(&bytes).expect("read blockaddress");
    let text = print_module(&read);
    assert!(
        text.contains("@dispatch = global ptr blockaddress(@f, %case_a)"),
        "{text}"
    );
    assert!(
        text.contains("@dispatch_aligned = global ptr blockaddress(@f, %case_b), align 8"),
        "{text}"
    );
    assert!(
        text.contains(
            "%target = phi ptr [ blockaddress(@f, %case_a), %case_a ], [ blockaddress(@f, %case_b), %case_b ]"
        ),
        "{text}"
    );
    assert!(
        text.contains("indirectbr ptr %target, [label %case_a, label %case_b]"),
        "{text}"
    );
    assert!(text.contains("indirectbr ptr %target, []"), "{text}");
}

#[test]
fn ignores_unknown_gep_flag_bits() {
    let source = r#"
define ptr @f(ptr %p) {
entry:
  %q = getelementptr i8, ptr %p, i64 1
  ret ptr %q
}
"#;
    let mut module = parse_module(source).expect("parse gep");
    let name = module.intern("f");
    let function = module.function_named(name).expect("function");
    let block = module.functions[function]
        .blocks_in_order()
        .next()
        .expect("entry block")
        .1;
    let instruction = block.insts[0];
    match &mut module.functions[function].insts[instruction].kind {
        InstKind::Gep { flags, .. } => *flags = 0b1000,
        other => panic!("expected gep, found {other:?}"),
    }

    let bytes = write_bitcode(&mut module).expect("write gep");
    let read = read_bitcode(&bytes).expect("read gep");
    let text = print_module(&read);
    assert!(text.contains("getelementptr i8, ptr %p, i64 1"), "{text}");
    assert!(!text.contains("inbounds"), "{text}");
    assert!(!text.contains("nusw"), "{text}");
    assert!(!text.contains("nuw"), "{text}");
}

#[test]
fn blockaddress_keeps_the_decoded_block_identity() {
    let source = r#"
define void @f() {
entry:
  ret void
}
@a = global ptr blockaddress(@f, %entry)
"#;
    let mut module = parse_module(source).expect("parse blockaddress");
    let function_name = module.intern("f");
    let function = module.function_named(function_name).expect("function");
    let symbol = module.intern("\u{1}0");
    let entry = module.functions[function]
        .blocks_in_order()
        .next()
        .expect("entry block")
        .0;
    module.functions[function].set_block_name(entry, symbol);
    module.functions[function].blocks[entry].set_name_is_slot(false);
    let unnamed = module.functions[function].add_block(Some(symbol));
    module.functions[function].blocks[unnamed].set_name_is_slot(true);
    // Every block needs a terminator: the reader rejects a function that
    // declares more blocks than it has records (divergence D-0003).
    module.functions[function].add_inst(unnamed, Instruction::new(InstKind::Unreachable));
    let global_name = module.intern("a");
    let global = module.global_named(global_name).expect("global");
    let initializer = module.globals[global].init.expect("initializer");
    module.constants[initializer].kind = ConstKind::BlockAddress {
        function,
        block: unnamed,
    };

    let printed = print_module(&module);
    assert!(
        printed.contains("blockaddress(@f, %0)"),
        "text printer lost the block identity: {printed}"
    );

    let bytes = write_bitcode(&mut module).expect("write blockaddress");
    let read = read_bitcode(&bytes).expect("read blockaddress");
    let text = print_module(&read);
    assert!(
        text.contains("blockaddress(@f, %0)"),
        "bitcode round trip lost the block identity: {text}"
    );
}

#[test]
fn round_trips_inline_asm_and_callbr() {
    let source = r#"
define void @jump() {
entry:
  callbr void asm sideeffect "jmp ${0:l}", "!i"() to label %fallthrough [label %indirect]

fallthrough:
  ret void

indirect:
  ret void
}

define i32 @with_result(i32 %x) {
entry:
  %r = callbr i32 asm "add $0, $1", "=r,r,!i"(i32 %x) to label %fallthrough [label %indirect]

fallthrough:
  ret i32 %r

indirect:
  ret i32 0
}

define void @asm_call() {
entry:
  call void asm sideeffect "nop", ""()
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse inline asm");
    let bytes = write_bitcode(&mut module).expect("write inline asm");
    let read = read_bitcode(&bytes).expect("read inline asm");
    let text = print_module(&read);
    assert!(
        text.contains(
            "callbr void asm sideeffect \"jmp ${0:l}\", \"!i\"()\n          to label %fallthrough [label %indirect]"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "%r = callbr i32 asm \"add $0, $1\", \"=r,r,!i\"(i32 %x)\n          to label %fallthrough [label %indirect]"
        ),
        "{text}"
    );
    assert!(
        text.contains("call void asm sideeffect \"nop\", \"\"()"),
        "{text}"
    );
}

#[test]
fn comdat_records_survive_roundtrip() {
    use llvm_rust_ir::ComdatSelection;

    let source = r#"
$any = comdat any
$exact = comdat exactmatch
$largest = comdat largest
$nodedup = comdat nodeduplicate
$samesize = comdat samesize
$"quoted name" = comdat any

@any = global i32 0, comdat
@exact = global i32 1, comdat($exact)
@largest = global i32 2, comdat($largest)
@nodedup = global i32 3, comdat($nodedup)
@samesize = global i32 4, comdat($samesize)
@"quoted global" = global i32 5, comdat($"quoted name")

define void @f() comdat($any) {
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse comdat module");
    let expected = [
        ("any", ComdatSelection::Any),
        ("exact", ComdatSelection::ExactMatch),
        ("largest", ComdatSelection::Largest),
        ("nodedup", ComdatSelection::NoDeduplicate),
        ("samesize", ComdatSelection::SameSize),
        ("quoted name", ComdatSelection::Any),
    ];
    assert_eq!(module.comdats.len(), expected.len());

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(read.comdats.len(), expected.len());
    for (id, (name, selection)) in expected.iter().enumerate() {
        let comdat = read
            .comdat_at(id as u32 + 1)
            .expect("comdat survives roundtrip");
        assert_eq!(read.name(comdat.name), *name);
        assert_eq!(comdat.selection, *selection);
    }

    let printed = print_module(&read);
    assert!(printed.contains("$largest = comdat largest"));
    assert!(printed.contains("@\"quoted global\" = global i32 5, comdat($\"quoted name\")"));
    assert!(printed.contains("define void @f() comdat($any) {"));
}

#[test]
fn operand_bundles_survive_roundtrip() {
    let source = r#"
declare void @f()
declare void @g(i32)

define void @caller(i32 %x) {
entry:
  call void @f() [ "deopt"(i32 %x) ]
  call void @g(i32 %x) [ "tag"(i32 %x), "deopt"(i32 %x) ]
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse operand bundles");
    let before = print_module(&module);
    assert!(
        before.contains(r#"call void @f() [ "deopt"(i32 %x) ]"#),
        "{before}"
    );
    assert!(
        before.contains(r#"call void @g(i32 %x) [ "tag"(i32 %x), "deopt"(i32 %x) ]"#),
        "{before}"
    );

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn custom_sync_scopes_survive_roundtrip() {
    let source = r#"
define void @f(ptr %p) {
entry:
  %v = load atomic i32, ptr %p syncscope("agent") monotonic, align 4
  store atomic i32 %v, ptr %p syncscope("agent") release, align 4
  fence syncscope("agent-one-as") seq_cst
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse custom sync scopes");
    let before = print_module(&module);
    assert!(
        before.contains(r#"load atomic i32, ptr %p syncscope("agent") monotonic, align 4"#),
        "{before}"
    );
    assert!(
        before.contains(r#"fence syncscope("agent-one-as") seq_cst"#),
        "{before}"
    );

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn call_calling_conventions_survive_roundtrip() {
    let source = r#"
declare fastcc void @f(i32)

define void @g(i32 %x) {
entry:
  call fastcc void @f(i32 %x)
  call cc200 void @f(i32 %x)
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse call calling conventions");
    let before = print_module(&module);
    assert!(before.contains("call fastcc void @f(i32 %x)"), "{before}");
    assert!(before.contains("call cc200 void @f(i32 %x)"), "{before}");

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn forward_alias_references_resolve_to_the_alias() {
    let source = r#"
@a = alias void (), ptr @f

define void @f() {
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse forward alias");
    let before = print_module(&module);
    assert!(before.contains("@a = alias void (), ptr @f"), "{before}");

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn forward_calls_bind_to_alias_records() {
    let source = r#"
define void @caller() {
entry:
  call void @a()
  ret void
}

@a = alias void (), ptr @g

define void @g() {
entry:
  ret void
}

define void @later_caller() {
entry:
  call void @a()
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse forward alias call");
    let before = print_module(&module);
    assert!(!before.contains("declare void @a()"), "{before}");
    let bytes = write_bitcode(&mut module).expect("write alias call bitcode");
    let read = read_bitcode(&bytes).expect("read alias call bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn forward_prefix_and_prologue_bind_to_functions() {
    let source = r#"
target datalayout = "P1"

define void @f() prefix ptr addrspace(1) @later prologue ptr addrspace(1) @later {
entry:
  ret void
}

define void @later() {
entry:
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse forward prefix");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write prefix bitcode");
    let read = read_bitcode(&bytes).expect("read prefix bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn program_address_space_survives_roundtrip() {
    let source = r#"
target datalayout = "P1"

define void @f() {
entry:
  ret void
}

define void @g() addrspace(0) {
entry:
  ret void
}

declare void @d()
declare void @e() addrspace(0)
"#;
    let mut module = parse_module(source).expect("parse program address space");
    let before = print_module(&module);
    assert!(before.contains("define void @f() addrspace(1)"), "{before}");
    assert!(before.contains("define void @g() addrspace(0)"), "{before}");
    assert!(
        before.contains("declare void @d() addrspace(1)"),
        "{before}"
    );
    assert!(
        before.contains("declare void @e() addrspace(0)"),
        "{before}"
    );
    let bytes = write_bitcode(&mut module).expect("write address space bitcode");
    let read = read_bitcode(&bytes).expect("read address space bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn last_program_address_space_entry_survives_roundtrip() {
    let source = r#"
target datalayout = "P1-P0"

define void @f() {
entry:
  ret void
}

define void @g() addrspace(1) {
entry:
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse reversed program address space");
    let before = print_module(&module);
    assert!(before.contains("define void @f() {"), "{before}");
    assert!(before.contains("define void @g() addrspace(1)"), "{before}");
    let bytes = write_bitcode(&mut module).expect("write reversed layout bitcode");
    let read = read_bitcode(&bytes).expect("read reversed layout bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn quoted_numeric_block_labels_survive_roundtrip() {
    let source = r#"
define i32 @f() {
  %1 = alloca i32
  br label %2

2:
  br label %"2"

"2":
  br label %-3

-3:
  %3 = add i32 1, 1
  ret i32 %3
}
"#;
    let mut module = parse_module(source).expect("parse quoted block labels");
    let before = print_module(&module);
    assert!(before.contains("br label %2"), "{before}");
    assert!(before.contains(r#"br label %"2""#), "{before}");
    assert!(before.contains(r#""2":"#), "{before}");

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn zero_vscale_group_does_not_override_range_in_bitcode() {
    let source = r#"
declare void @f() #0 #1
attributes #0 = { vscale_range(2) }
attributes #1 = { vscale_range(0) nounwind }
"#;
    let mut module = parse_module(source).expect("parse zero vscale group");
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    let printed = print_module(&read);
    assert!(printed.contains("vscale_range(2,2)"), "{printed}");
    assert!(!printed.contains("vscale_range(0,0)"), "{printed}");
    verify_module(&read).expect("merged range verifies");

    let invalid = r#"
declare void @f() #0 #1
attributes #0 = { vscale_range(3) }
attributes #1 = { vscale_range(0) nounwind }
"#;
    let mut module = parse_module(invalid).expect("parse invalid range with zero group");
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    let errors = verify_module(&read).expect_err("zero must not hide an earlier range");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("minimum must be power-of-two")),
        "{errors:?}"
    );
}

#[test]
fn byte_escaped_bundle_and_syncscope_names_survive_roundtrip() {
    let source = r#"
declare void @g()
define void @f() {
  call void @g() [ "\FF"(i32 1) ]
  fence syncscope("\FE") seq_cst
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse byte escapes");
    let before = print_module(&module);
    assert!(before.contains(r#""\FF"(i32 1)"#), "{before}");
    assert!(before.contains(r#"syncscope("\FE")"#), "{before}");

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn forward_bundle_function_preserves_address_space() {
    let source = r#"
declare void @g()
define void @f() {
  call void @g() [ "tag"(ptr addrspace(1) @later) ]
  ret void
}
declare void @later() addrspace(1)
"#;
    let mut module = parse_module(source).expect("parse bundle address space");
    let before = print_module(&module);
    assert!(before.contains("ptr addrspace(1) @later"), "{before}");

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn bitcode_attribute_groups_use_equals_spelling() {
    let source = r#"
declare void @aligned() alignstack(16)
"#;
    let mut module = parse_module(source).expect("parse alignstack");
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    let printed = print_module(&read);
    assert!(
        printed.contains("attributes #0 = { alignstack=16 }"),
        "{printed}"
    );
}

#[test]
fn unique_function_attribute_groups_roundtrip() {
    let mut source = String::new();
    for index in 0..8 {
        source.push_str(&format!(
            "define void @f{index}() \"rust.attr.{index}\" {{\nentry:\n  ret void\n}}\n"
        ));
    }
    let mut module = parse_module(&source).expect("parse unique attribute groups");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(read.attr_groups().len(), 8);
    assert_eq!(before, print_module(&read));
}

#[test]
fn module_metadata_bitcode_roundtrip() {
    let source = r#"
!llvm.module.flags = !{!0, !1}
!llvm.ident = !{!2}

!0 = !{i32 2, !"Debug Info Version", i32 3}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{!"llvm-rust"}
"#;
    let mut module = parse_module(source).expect("parse metadata");
    verify_module(&module).expect("verify metadata");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    verify_module(&read).expect("verify read metadata");
    assert_eq!(before, print_module(&read));
}

#[test]
fn function_local_metadata_bitcode_roundtrip() {
    let source = r#"
declare i64 @llvm.read_register.i64(metadata)

define i64 @f(i64 %x) {
entry:
  %a = add i64 %x, 1
  %r = call i64 @llvm.read_register.i64(metadata i64 %a)
  ret i64 %r
}

define i64 @g(i64 %y) {
entry:
  %r = call i64 @llvm.read_register.i64(metadata i64 %y)
  ret i64 %r
}
"#;
    let mut module = parse_module(source).expect("parse local metadata");
    verify_module(&module).expect("verify local metadata");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write local metadata bitcode");
    let read = read_bitcode(&bytes).expect("read local metadata bitcode");
    verify_module(&read).expect("verify read local metadata");
    assert_eq!(before, print_module(&read));
}

#[test]
fn instruction_metadata_attachments_survive_bitcode() {
    let source = r#"
define i32 @f(i32 %a) {
entry:
  %x = load i32, ptr null, !range !{i32 0, i32 10}, !custom !0
  call void @g(), !foo !1
  ret i32 %x, !bar !2
}

declare void @g()

!0 = !{!"custom"}
!1 = !{!"foo"}
!2 = !{!"bar"}
"#;
    let mut module = parse_module(source).expect("parse attachments");
    verify_module(&module).expect("verify attachments");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write attachment bitcode");
    let read = read_bitcode(&bytes).expect("read attachment bitcode");
    verify_module(&read).expect("verify read attachments");
    assert_eq!(before, print_module(&read));
}

#[test]
fn attachments_after_phi_and_void_instructions_keep_ordinals() {
    let source = r#"
define i32 @f(i1 %c) {
entry:
  br i1 %c, label %a, label %b
a:
  br label %join
b:
  br label %join
join:
  %x = phi i32 [ 1, %a ], [ 2, %b ], !phi !0
  call void @g()
  call void @g(), !void !1
  ret i32 %x, !ret !2
}

declare void @g()

!0 = !{!"phi"}
!1 = !{!"void"}
!2 = !{!"ret"}
"#;
    let mut module = parse_module(source).expect("parse phi and void attachments");
    verify_module(&module).expect("verify phi and void attachments");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write phi and void attachment bitcode");
    let read = read_bitcode(&bytes).expect("read phi and void attachment bitcode");
    verify_module(&read).expect("verify read phi and void attachments");
    assert_eq!(before, print_module(&read));
}

#[test]
fn object_metadata_attachments_survive_bitcode() {
    let source = r#"
@g = global i32 0, !custom !0, !other !1

declare !decl !3 void @h()

define i32 @f() !function !2 {
entry:
  %x = load i32, ptr @g, !inst !2
  ret i32 %x, !ret !1
}

!0 = !{!"g"}
!1 = !{!"one"}
!2 = !{!"two"}
!3 = !{!"decl"}
"#;
    let mut module = parse_module(source).expect("parse object attachments");
    verify_module(&module).expect("verify object attachments");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write object attachment bitcode");
    let read = read_bitcode(&bytes).expect("read object attachment bitcode");
    verify_module(&read).expect("verify read object attachments");
    assert_eq!(before, print_module(&read));
}

#[test]
fn global_properties_survive_bitcode() {
    let source = r#"
$g = comdat any
@g = global i32 0, section "s", partition "p", code_model "large", no_sanitize_address, no_sanitize_hwaddress, sanitize_memtag, sanitize_address_dyninit, comdat, align 8
@a = alias i32, ptr @g, partition "alias-part"
"#;
    let mut module = parse_module(source).expect("parse global properties");
    verify_module(&module).expect("verify global properties");
    let bytes = write_bitcode(&mut module).expect("write global property bitcode");
    let read = read_bitcode(&bytes).expect("read global property bitcode");
    verify_module(&read).expect("verify read global properties");
    let printed = print_module(&read);
    assert!(
        printed.contains(
            r#"@g = global i32 0, section "s", partition "p", code_model "large", no_sanitize_address, no_sanitize_hwaddress, sanitize_memtag, sanitize_address_dyninit, comdat, align 8"#
        ),
        "{printed}"
    );
    assert!(
        printed.contains(r#"@a = alias i32, ptr @g, partition "alias-part""#),
        "{printed}"
    );
}

#[test]
fn allocation_parameter_attributes_survive_bitcode() {
    let source = r#"
declare ptr @alloc(i64 allocalign, ptr allocptr)

define ptr @f(i64 %n, ptr %p) {
entry:
  %r = call ptr @alloc(i64 %n, ptr %p)
  ret ptr %r
}
"#;
    let mut module = parse_module(source).expect("parse allocation parameter attributes");
    verify_module(&module).expect("verify allocation parameter attributes");
    let bytes = write_bitcode(&mut module).expect("write allocation parameter bitcode");
    let read = read_bitcode(&bytes).expect("read allocation parameter bitcode");
    verify_module(&read).expect("verify read allocation parameter attributes");
    let printed = print_module(&read);
    assert!(printed.contains("i64 allocalign"), "{printed}");
    assert!(printed.contains("ptr allocptr"), "{printed}");
}

#[test]
fn wide_float_constants_survive_bitcode() {
    let source = r#"
@fp128_zero = global fp128 0xL00000000000000000000000000000000
@fp128_one = global fp128 0xL00000000000000003FFF000000000000
@x86_zero = global x86_fp80 0xK00000000000000000000
@x86_one = global x86_fp80 0xK3FFF8000000000000000
@ppc_zero = global ppc_fp128 0xM00000000000000000000000000000000
@ppc_one = global ppc_fp128 0xM3FF00000000000000000000000000000
"#;
    let mut module = parse_module(source).expect("parse wide floats");
    verify_module(&module).expect("verify wide floats");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write wide float bitcode");
    let read = read_bitcode(&bytes).expect("read wide float bitcode");
    verify_module(&read).expect("verify read wide floats");
    let after = print_module(&read);
    assert_eq!(before, after);
    for expected in [
        "@fp128_one = global fp128 1.000000e+00",
        "@x86_one = global x86_fp80 1.000000e+00",
        "@ppc_one = global ppc_fp128 1.000000e+00",
    ] {
        assert!(after.contains(expected), "{after}");
    }
    let mut reassembled = parse_module(&after).expect("reparse wide float text");
    verify_module(&reassembled).expect("verify reparsed wide floats");
    let reassembled_bytes = write_bitcode(&mut reassembled).expect("rewrite wide float bitcode");
    assert_eq!(bytes, reassembled_bytes);
}

#[test]
fn ppc_subnormal_midpoint_preserves_both_words() {
    let source = r#"
@x = global ppc_fp128 7.4109846876186975e-324
@y = global ppc_fp128 -7.4109846876186975e-324
"#;
    for bits_after_roundtrip in [false, true] {
        let mut module = parse_module(source).expect("parse ppc subnormal midpoint");
        if bits_after_roundtrip {
            let bytes = write_bitcode(&mut module).expect("write ppc subnormal midpoint");
            assert!(!bytes.is_empty());
            module = read_bitcode(&bytes).expect("read ppc subnormal midpoint");
        }
        for (name, high) in [("x", 0x1u64), ("y", 0x8000_0000_0000_0001)] {
            let symbol = module.intern(name);
            let global = module.global_named(symbol).expect("global");
            let initializer = module.globals[global].init.expect("initializer");
            let ConstKind::Float128(bits) = module.constants[initializer].kind else {
                panic!("expected ppc_fp128 constant");
            };
            assert_eq!(bits >> 64, u128::from(high), "{name} high word");
            assert_eq!(bits as u64, 0, "{name} low word");
        }
    }
}

#[test]
fn ppc_special_payloads_survive_bitcode_and_text() {
    let source = r#"
@signaling = global ppc_fp128 f0x00000000000000007FF0000000000001
@quiet = global ppc_fp128 f0x00000000000000007FF8000000000001
"#;
    let mut module = parse_module(source).expect("parse ppc specials");
    verify_module(&module).expect("verify ppc specials");
    let before = print_module(&module);
    assert!(
        before.contains("@signaling = global ppc_fp128 f0x00000000000000007FF0000000000001"),
        "{before}"
    );
    assert!(
        before.contains("@quiet = global ppc_fp128 f0x00000000000000007FF8000000000001"),
        "{before}"
    );
    let bytes = write_bitcode(&mut module).expect("write ppc specials");
    let read = read_bitcode(&bytes).expect("read ppc specials");
    assert_eq!(before, print_module(&read));
    let reassembled = parse_module(&before).expect("reparse ppc special text");
    assert_eq!(before, print_module(&reassembled));
}

#[test]
fn retained_subprogram_declaration_survives_debug_validation() {
    let source = r#"
define void @f() !dbg !4 {
  ret void
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, retainedTypes: !{!5})
!1 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, type: !6, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubprogram(name: "decl", scope: !1, file: !1, type: !6, containingType: !8, spFlags: 0)
!6 = !DISubroutineType(types: !7)
!7 = !{}
!8 = !DICompositeType(tag: DW_TAG_structure_type, name: "S", scope: !1, file: !1, size: 32)
"#;
    let mut module = parse_module(source).expect("parse retained subprogram");
    let parsed = print_module(&module);
    assert!(parsed.contains("retainedTypes: !"), "{parsed}");
    assert!(parsed.contains("DISubprogram(name: \"decl\""), "{parsed}");
    assert!(parsed.contains("containingType: !"), "{parsed}");
    assert!(parsed.contains("define void @f() !dbg !"), "{parsed}");
    verify_module(&module).expect("verify retained subprogram");
    let bytes = write_bitcode(&mut module).expect("write retained subprogram");
    let read = read_bitcode(&bytes).expect("read retained subprogram");
    verify_module(&read).expect("verify read retained subprogram");
    let text = print_module(&read);
    assert!(text.contains("retainedTypes: !"), "{text}");
    assert!(text.contains("DISubprogram(name: \"decl\""), "{text}");
    assert!(text.contains("containingType: !"), "{text}");
    assert!(text.contains("define void @f() !dbg !"), "{text}");
}

#[test]
fn retained_subprogram_with_invalid_containing_type_drops_debug_info() {
    let source = r#"
define void @f() !dbg !4 {
  ret void
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, retainedTypes: !{!5})
!1 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, type: !6, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubprogram(name: "decl", scope: !1, file: !1, type: !6, containingType: !1, spFlags: 0)
!6 = !DISubroutineType(types: !7)
!7 = !{}
"#;
    let mut module = parse_module(source).expect("parse invalid containing type");
    let parsed = print_module(&module);
    assert!(!parsed.contains("retainedTypes:"), "{parsed}");
    assert!(!parsed.contains("define void @f() !dbg"), "{parsed}");
    let bytes = write_bitcode(&mut module).expect("write invalid containing type");
    let read = read_bitcode(&bytes).expect("read invalid containing type");
    verify_module(&read).expect("verify invalid containing type");
    let text = print_module(&read);
    assert!(!text.contains("retainedTypes:"), "{text}");
    assert!(!text.contains("define void @f() !dbg"), "{text}");
}

#[test]
fn unused_subprogram_with_invalid_containing_type_keeps_live_debug_info() {
    let source = r#"
define void @f() !dbg !4 {
  ret void
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, retainedTypes: !{!5})
!1 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, type: !6, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubprogram(name: "decl", scope: !1, file: !1, type: !6, spFlags: 0)
!6 = !DISubroutineType(types: !7)
!7 = !{}
!8 = !DISubprogram(name: "unused", scope: !1, file: !1, type: !6, containingType: !1, spFlags: 0)
"#;
    let mut module = parse_module(source).expect("parse unused invalid subprogram");
    let parsed = print_module(&module);
    assert!(parsed.contains("retainedTypes: !"), "{parsed}");
    assert!(parsed.contains("define void @f() !dbg !"), "{parsed}");
    assert!(!parsed.contains("\"unused\""), "{parsed}");
    verify_module(&module).expect("verify unused invalid subprogram");
    let bytes = write_bitcode(&mut module).expect("write unused invalid subprogram");
    let read = read_bitcode(&bytes).expect("read unused invalid subprogram");
    verify_module(&read).expect("verify read unused invalid subprogram");
    let text = print_module(&read);
    assert!(text.contains("retainedTypes: !"), "{text}");
    assert!(text.contains("define void @f() !dbg !"), "{text}");
    assert!(!text.contains("\"unused\""), "{text}");
}

#[test]
fn retained_subprogram_definition_still_drops_invalid_debug_info() {
    let source = r#"
define void @f() !dbg !4 {
  ret void
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, retainedTypes: !{!5})
!1 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, type: !6, spFlags: DISPFlagDefinition, unit: !0)
!5 = distinct !DISubprogram(name: "decl", scope: !1, file: !1, type: !6, spFlags: DISPFlagDefinition, unit: !0)
!6 = !DISubroutineType(types: !7)
!7 = !{}
"#;
    let mut module = parse_module(source).expect("parse invalid retained definition");
    let parsed = print_module(&module);
    assert!(!parsed.contains("retainedTypes:"), "{parsed}");
    assert!(!parsed.contains("define void @f() !dbg"), "{parsed}");
    let bytes = write_bitcode(&mut module).expect("write invalid retained definition");
    let read = read_bitcode(&bytes).expect("read invalid retained definition");
    verify_module(&read).expect("verify invalid retained definition");
    let text = print_module(&read);
    assert!(!text.contains("retainedTypes:"), "{text}");
}

#[test]
fn unnamed_opaque_types_do_not_collide_with_user_named_types() {
    let source = r#"
%0 = type opaque
%__unnamed_type_0 = type opaque

@g = external global %0
@h = external global %__unnamed_type_0
"#;
    let mut module = parse_module(source).expect("parse opaque types");
    let bytes = write_bitcode(&mut module).expect("write opaque types");
    let read = read_bitcode(&bytes).expect("read opaque types");
    verify_module(&read).expect("verify opaque types");
    let text = print_module(&read);
    assert!(text.contains("%0 = type opaque"), "{text}");
    assert!(text.contains("%__unnamed_type_0 = type opaque"), "{text}");
    assert!(text.contains("@g = external global %0"), "{text}");
    assert!(
        text.contains("@h = external global %__unnamed_type_0"),
        "{text}"
    );
}

#[test]
fn missing_debug_version_drops_attachments_on_bitcode_read() {
    let source = r#"
@G = global i32 0, !dbg !0
!named = !{!0, !1, !2, !3}
!0 = distinct !DIGlobalVariableExpression(var: !1, expr: !DIExpression())
!1 = !DIGlobalVariable(name: "G", scope: null, type: !2, isLocal: false, isDefinition: false)
!2 = !DICompositeType(tag: DW_TAG_structure_type, name: "T", file: !3, identifier: "T")
!3 = !DIFile(filename: "a.c", directory: "/")
"#;
    let mut module = parse_module(source).expect("parse debug without version");
    assert!(print_module(&module).contains("@G = global i32 0, !dbg !0"));
    let bytes = write_bitcode(&mut module).expect("write debug without version");
    let read = read_bitcode(&bytes).expect("read debug without version");
    let printed = print_module(&read);
    assert!(printed.contains("@G = global i32 0\n"), "{printed}");
    assert!(!printed.contains("!dbg"), "{printed}");
    assert!(printed.contains("!named = !{!0, !1, !2, !3}"), "{printed}");
    assert!(
        printed.contains("!0 = distinct !DIGlobalVariableExpression"),
        "{printed}"
    );
}

#[test]
fn distinct_wide_parameter_lists_survive_content_deduplication() {
    // LLParser takes no attribute group in a parameter list: the wide lists
    // are written out.
    let source = r#"
declare void @f(ptr noundef "a" "b" "c" "d" "e" "f" "g" "h" "i", ptr noundef "a" "b" "c" "d" "e" "f" "g" "h" "i", ptr nonnull "a" "b" "c" "d" "e" "f" "g" "h" "i")
"#;
    let mut module = parse_module(source).expect("parse wide parameter lists");
    verify_module(&module).expect("verify wide parameter lists");
    let bytes = write_bitcode(&mut module).expect("write wide parameter lists");
    let read = read_bitcode(&bytes).expect("read wide parameter lists");
    verify_module(&read).expect("verify read wide parameter lists");
    let printed = print_module(&read);
    let declaration = printed
        .lines()
        .find(|line| line.starts_with("declare void @f("))
        .unwrap_or_else(|| panic!("missing declaration: {printed}"));
    assert_eq!(declaration.matches("noundef").count(), 2, "{printed}");
    assert_eq!(declaration.matches("nonnull").count(), 1, "{printed}");
}

#[test]
fn target_type_attribute_name_keeps_literal_escapes() {
    // The target name contains a literal backslash followed by `54`. Printing
    // the decoded name unescaped would make the type-text parser read `\54`
    // as the escape for `T` and select the other, pointer-sized target type.
    let source = r#"
@g = external global target("spirv.Type", 0, 16, 8)
declare void @f(ptr byval(target("spirv.\5C54ype", 0, 16, 8)))
"#;
    let mut module = parse_module(source).expect("parse target type attribute");
    verify_module(&module).expect("verify target type attribute");
    let bytes = write_bitcode(&mut module).expect("write target type attribute");
    let mut read = read_bitcode(&bytes).expect("read target type attribute");
    verify_module(&read).expect("verify read target type attribute");
    let printed = print_module(&read);
    assert!(
        printed.contains(r#"byval(target("spirv.\\54ype", 0, 16, 8))"#),
        "{printed}"
    );
    assert!(
        printed.contains(r#"target("spirv.Type", 0, 16, 8)"#),
        "{printed}"
    );
    let bytes = write_bitcode(&mut read).expect("rewrite target type attribute");
    let reread = read_bitcode(&bytes).expect("reread target type attribute");
    assert_eq!(printed, print_module(&reread));
}

#[test]
fn aggregate_type_attribute_with_quoted_name_roundtrips() {
    let source = r#"
%"with space" = type { i8 }
declare void @f(ptr byval({ {}, %"with space" }))
"#;
    let mut module = parse_module(source).expect("parse aggregate type attribute");
    verify_module(&module).expect("verify aggregate type attribute");
    let bytes = write_bitcode(&mut module).expect("write aggregate type attribute");
    let mut read = read_bitcode(&bytes).expect("read aggregate type attribute");
    verify_module(&read).expect("verify read aggregate type attribute");
    let printed = print_module(&read);
    assert!(
        printed.contains(r#"byval({ {}, %"with space" })"#),
        "{printed}"
    );
    let bytes = write_bitcode(&mut read).expect("rewrite aggregate type attribute");
    let reread = read_bitcode(&bytes).expect("reread aggregate type attribute");
    assert_eq!(printed, print_module(&reread));
}

#[test]
fn a_long_attribute_type_is_printed_in_full() {
    // An attribute keeps a key for such a type; the text must never show it.
    // As `llvm-as -disable-verify | llvm-dis` prints it.
    let long = format!("target(\"a\"{})", ", i8".repeat(200));
    let named = format!("%{}", "n".repeat(300));
    let source = format!(
        r#"{named} = type {{ i32 }}

@g = global i8 0 #0

declare void @r(ptr sret({long}) align 8, ptr byval({named}))

; Function Attrs: nounwind
define void @f(ptr %a) #1 {{
  call void @r(ptr sret({long}) align 8 %a, ptr byval({named}) %a)
  call void asm sideeffect "", "*m"(ptr elementtype({long}) %a)
  ret void
}}

attributes #0 = {{ "x"="(type 2)" }}
attributes #1 = {{ nounwind "k"="sret(type 1)" }}
"#
    );
    let mut module = parse_module(&source).expect("parse");
    let printed = print_module(&module);
    assert!(printed.ends_with(&source), "{printed}");
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(print_module(&read), printed);
}

#[test]
fn attribute_groups_are_numbered_as_in_cxx() {
    // `SlotTracker`: variables, then functions, then calls. The expected
    // numbers are `llvm-as | llvm-dis`'s.
    let source = r#"
@g = global i8 0 #7
@h = global i8 0 #6
@i = global i8 0, !x !0 #7
declare void @d() #9
define void @f() #6 {
  call void @d() #5
  call void @d() #3
  ret void
}
attributes #3 = { "a3" }
attributes #5 = { "a5" }
attributes #6 = { "a6" }
attributes #7 = { "a7" }
attributes #9 = { "a9" }
!0 = !{}
"#;
    let mut module = parse_module(source).expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    for module in [module, read_bitcode(&bytes).expect("read")] {
        let printed = print_module(&module);
        for expected in [
            "@g = global i8 0 #0",
            "@h = global i8 0 #1",
            "@i = global i8 0, !x !0 #0",
            "declare void @d() #2",
            "define void @f() #1 {",
            "call void @d() #3",
            "call void @d() #4",
            "attributes #0 = { \"a7\" }",
            "attributes #3 = { \"a5\" }",
        ] {
            assert!(printed.contains(expected), "{expected}\n{printed}");
        }
    }
}

#[test]
fn an_attribute_type_is_not_spelled_out() {
    // The spelling of `%t60` has 2^60 types. An empty name must not make a
    // type count for nothing when the spelling is measured.
    for name in ["a", ""] {
        let mut source = format!("%t0 = type target(\"{name}\")\n");
        for k in 1..=60 {
            writeln!(
                source,
                "%t{k} = type target(\"{name}\", %t{0}, %t{0})",
                k - 1
            )
            .expect("write alias");
        }
        source.push_str("declare void @f(ptr sret(%t60))\n");
        let mut module = parse_module(&source).expect("parse");
        verify_module(&module).expect("verify");
        let bytes = write_bitcode(&mut module).expect("write");
        let mut read = read_bitcode(&bytes).expect("read");
        verify_module(&read).expect("verify what was read");
        let again = write_bitcode(&mut read).expect("write again");
        assert!(bytes.len() < 1024 && again.len() < 1024);
    }
}

#[test]
fn a_type_that_only_an_attribute_names_is_written() {
    // The writer drops named types without a body that nothing uses.
    let name = "n".repeat(300);
    for (body, attribute) in [
        ("{}", "byval"),
        ("opaque", "elementtype"),
        ("opaque", "preallocated"),
    ] {
        let source = format!(
            "%{name} = type {body}\ndeclare void @f(ptr {attribute}(%{name}))\n\
             define void @g() #0 {{\n  ret void\n}}\n\
             %m{name} = type {body}\n\
             attributes #0 = {{ preallocated(%m{name}) }}\n"
        );
        let mut module = parse_module(&source).expect("parse");
        let bytes = write_bitcode(&mut module).expect("write");
        let printed = print_module(&read_bitcode(&bytes).expect("read"));
        assert!(
            printed.contains(&format!("(ptr {attribute}(%{name}))")),
            "{printed}"
        );
        assert!(
            printed.contains(&format!("{{ preallocated(%m{name}) }}")),
            "{printed}"
        );
    }
}

#[test]
fn verifier_messages_spell_a_long_attribute_type() {
    let long = format!("target(\"a\"{})", ", i8".repeat(200));
    for ty in [&long, "{ i8 }"] {
        let module = parse_module(&format!("declare void @f(i32 byval({ty}))\n")).expect("parse");
        let errors = verify_module(&module).expect_err("byval on an integer");
        let error = errors[0].to_string();
        assert!(
            error.contains(&format!("'byval({ty})' applied to incompatible type")),
            "{error}"
        );
    }
}

#[test]
fn an_attribute_names_an_unnamed_struct_by_its_number() {
    // The reader numbers such structs last. The attributes were spelled
    // before that, with the name the reader had given: `%"\00unnamed_type_1"`,
    // which no parser accepts.
    let source = "\
%0 = type { i32 }
%1 = type { [2 x %0] }

declare void @f(ptr sret(%1), ptr byval([2 x %0]))

define void @g(ptr %p) {
  call void @f(ptr sret(%1) %p, ptr byval([2 x %0]) %p)
  ret void
}
";
    let mut module = parse_module(source).expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    let printed = print_module(&read_bitcode(&bytes).expect("read"));
    for line in ["declare void @f(", "  call void @f("] {
        let line = printed
            .lines()
            .find(|text| text.starts_with(line))
            .expect(line);
        assert!(
            line.contains("sret(%0)") && line.contains("byval([2 x %1])"),
            "{printed}"
        );
    }
    let again = parse_module(&printed).expect("parse what was printed");
    assert!(print_module(&again).ends_with(&printed), "{printed}");
}

#[test]
fn a_replaced_call_leaves_no_attribute_group() {
    // The upgrade replaces the first call and drops its attributes.
    let source = "\
declare i32 @llvm.nvvm.abs.i(i32)
declare void @d()
define i32 @f(i32 %x) {
  %r = call i32 @llvm.nvvm.abs.i(i32 %x) #4
  call void @d() #6
  ret i32 %r
}
attributes #4 = { \"a4\" }
attributes #6 = { \"a6\" }
";
    let printed = print_module(&parse_module(source).expect("parse"));
    assert!(!printed.contains("\"a4\""), "{printed}");
    assert!(printed.contains("{ \"a6\" }"), "{printed}");
}

#[test]
fn a_backslash_in_a_string_attribute_roundtrips() {
    // `UnEscapeLexed`: the first `"` ends a string, `\\` is one backslash,
    // and one that starts no escape stands for itself. The expected text is
    // `llvm-as | llvm-dis`'s.
    let source = r#"
declare void @f(ptr "k1"="a\\b" "k2"="\41\\" "k3"="a\22b" "k4"="\" "k5"="a\\22" "k6"="\0Ay\qz")
"#;
    let expected = r#""k1"="a\\b" "k2"="A\\" "k3"="a\22b" "k4"="\\" "k5"="a\\22" "k6"="\0Ay\\qz")"#;
    let mut module = parse_module(source).expect("parse");
    assert!(print_module(&module).contains(expected));
    let bytes = write_bitcode(&mut module).expect("write");
    let mut read = read_bitcode(&bytes).expect("read");
    let printed = print_module(&read);
    assert!(printed.contains(expected), "{printed}");
    write_bitcode(&mut read).expect("write again");
    parse_module(&printed).expect("parse what was printed");
}

#[test]
fn typed_attribute_does_not_expand_unrelated_type_graph() {
    let mut source = String::from(
        "declare void @take(ptr byval(i8))\n%t0 = type { i8, i8 }\nattributes #0 = { memory(argmem: read) }\ndefine void @use() #0 { ret void }\n",
    );
    for k in 1..=32 {
        writeln!(source, "%t{k} = type [1 x {{ %t{}, %t{} }}]", k - 1, k - 1).expect("write alias");
    }
    let mut module = parse_module(&source).expect("parse doubling type graph");
    assert!(module.attribute_type("i8").is_some());
    let bytes = write_bitcode(&mut module).expect("write doubling type graph");
    let mut read = read_bitcode(&bytes).expect("read doubling type graph");
    verify_module(&read).expect("verify doubling type graph");
    let printed = print_module(&read);
    assert!(printed.contains("byval(i8)"), "{printed}");
    write_bitcode(&mut read).expect("rewrite doubling type graph");
}

#[test]
fn escaped_type_attribute_name_uses_the_parsed_type() {
    let source = r#"
%"Q\22" = type { i8 }
%"Q\5C22" = type { i64 }
@a = external global %"Q\22"
@b = external global %"Q\5C22"
declare void @take(ptr byval(%"Q\22"))
"#;
    let mut module = parse_module(source).expect("parse escaped type attribute");
    verify_module(&module).expect("verify escaped type attribute");
    let bytes = write_bitcode(&mut module).expect("write escaped type attribute");
    let read = read_bitcode(&bytes).expect("read escaped type attribute");
    let printed = print_module(&read);
    assert!(
        printed.contains(r#"declare void @take(ptr byval(%"Q\22"))"#),
        "{printed}"
    );
    assert!(printed.contains(r#"%"Q\\22" = type { i64 }"#), "{printed}");
}
#[test]
fn legacy_range_and_initializes_attributes_survive_bitcode() {
    let source = r#"
declare void @writeback(ptr dead_on_unwind writable sret(i32) align 4)
declare void @bounded(i32 range(i32 0, 10))
declare void @initialized(ptr initializes((0, 4), (8, 12)))
declare range(i32 -5, 5) i32 @ret_bounded()
declare void @wide_range(i128 range(i128 0, 10))
declare void @wide_high(i128 range(i128 0, 9223372036854775808))
declare void @wide_negative(i128 range(i128 -5, 5))
declare void @narrow(i8 range(i8 128, 130))
declare void @signed_hex(i32 range(i32 0, s0xF))
declare void @signed_hex_init(ptr initializes((s0x0, u0x4)))
"#;
    let mut module = parse_module(source).expect("parse legacy attributes");
    verify_module(&module).expect("verify legacy attributes");
    let bytes = write_bitcode(&mut module).expect("write legacy attribute bitcode");
    let read = read_bitcode(&bytes).expect("read legacy attribute bitcode");
    verify_module(&read).expect("verify read legacy attributes");
    let printed = print_module(&read);
    for expected in [
        "ptr dead_on_unwind writable sret(i32) align 4",
        "i32 range(i32 0, 10)",
        "ptr initializes((0, 4), (8, 12))",
        "declare range(i32 -5, 5) i32 @ret_bounded()",
        "i128 range(i128 0, 10)",
        "i128 range(i128 0, 9223372036854775808)",
        "i128 range(i128 -5, 5)",
        "i8 range(i8 -128, -126)",
        "i32 range(i32 0, -1)",
        "initializes((0, 4))",
    ] {
        assert!(printed.contains(expected), "{printed}");
    }
}

#[test]
fn repeated_global_and_function_attachments_survive_bitcode() {
    let source = r#"
@v = constant i8 0, !type !0, !type !1
define void @f() !type !0 !type !1 {
  ret void
}
declare !type !0 !type !1 void @g()
!0 = !{i32 1}
!1 = !{i32 2}
"#;
    let mut module = parse_module(source).expect("parse repeated attachments");
    verify_module(&module).expect("verify repeated attachments");
    let bytes = write_bitcode(&mut module).expect("write repeated attachments");
    let read = read_bitcode(&bytes).expect("read repeated attachments");
    verify_module(&read).expect("verify read repeated attachments");
    let printed = print_module(&read);
    assert!(
        printed.contains("@v = constant i8 0, !type !0, !type !1"),
        "{printed}"
    );
    assert!(
        printed.contains("define void @f() !type !0 !type !1"),
        "{printed}"
    );
    assert!(
        printed.contains("declare !type !0 !type !1 void @g()"),
        "{printed}"
    );
}

#[test]
fn instruction_metadata_uses_last_attachment_like_llvm() {
    let source = r#"
define i32 @f(ptr %p) {
  %x = load i32, ptr %p, !foo !0
  ret i32 %x
}
!n = !{!0, !1}
!0 = !{i32 1}
!1 = !{i32 2}
"#;
    let mut module = parse_module(source).expect("parse instruction attachment");
    let (function_id, instruction_id) = module
        .functions
        .iter()
        .find_map(|(function_id, function)| {
            function
                .insts
                .iter()
                .find(|&(id, _)| function.inst_metadata.has_metadata(id))
                .map(|(instruction_id, _)| (function_id, instruction_id))
        })
        .expect("instruction with metadata");
    let last_node = module.named_metadata[0].1[1];
    let inst_metadata = &mut module.functions[function_id].inst_metadata;
    let mut attachments = inst_metadata.all_metadata(instruction_id);
    attachments.push(MetadataAttachment {
        kind: "foo".to_string(),
        node: last_node,
    });
    inst_metadata.set_metadata(instruction_id, attachments);

    let bytes = write_bitcode(&mut module).expect("write duplicate instruction attachments");
    let read = read_bitcode(&bytes).expect("read duplicate instruction attachments");
    let (_, function) = read.functions.iter().next().expect("function");
    let (instruction, _) = function.insts.iter().next().expect("instruction");
    let attachments = function.inst_metadata.all_metadata(instruction);
    assert_eq!(attachments.len(), 1, "{attachments:?}");
    assert_eq!(attachments[0].kind, "foo");
    assert_eq!(attachments[0].node, read.named_metadata[0].1[1]);
}

#[test]
fn duplicate_function_singleton_attachments_fail_after_read() {
    let source = r#"
define void @f() !prof !0 !prof !1 {
  ret void
}
!0 = !{!"function_entry_count", i64 1}
!1 = !{!"function_entry_count", i64 2}
"#;
    let mut module = parse_module(source).expect("parse duplicate !prof attachments");
    verify_module(&module).expect_err("duplicate !prof must fail before writing");
    let bytes = write_bitcode(&mut module).expect("write duplicate !prof attachments");
    let read = read_bitcode(&bytes).expect("read duplicate !prof attachments");
    let errors = verify_module(&read).expect_err("duplicate !prof must fail after reading");
    assert!(
        errors.iter().any(
            |error| format!("{error}").contains("function must have a single !prof attachment")
        ),
        "{errors:?}"
    );
}

#[test]
fn repeated_group_keeps_target_memory_for_validation() {
    let source = r#"
target triple = "x86_64-unknown-linux-gnu"
declare void @f() #0
attributes #0 = { nounwind }
attributes #0 = { memory(argmem: read, target_mem: write) }
"#;
    let mut module = parse_module(source).expect("parse repeated memory group");
    let bytes = write_bitcode(&mut module).expect("write target memory");
    let read = read_bitcode(&bytes).expect("read target memory");
    let printed = print_module(&read);
    assert!(
        printed.contains("memory(argmem: read, target_mem: write)"),
        "{printed}"
    );
}

#[test]
fn metadata_attachment_kind_bytes_survive_bitcode() {
    let source = r#"
define void @f(ptr %p) {
entry:
  %v = load i32, ptr %p, !r\61nge !0, !with\20space !1, !x\FF !2
  ret void
}
!0 = !{i32 0, i32 10}
!1 = !{i32 1}
!2 = !{i32 2}
"#;
    let mut module = parse_module(source).expect("parse metadata kind bytes");
    verify_module(&module).expect("verify metadata kind bytes");
    let bytes = write_bitcode(&mut module).expect("write metadata kind bytes");
    let read = read_bitcode(&bytes).expect("read metadata kind bytes");
    verify_module(&read).expect("verify read metadata kind bytes");
    let printed = print_module(&read);
    assert!(printed.contains("!range"), "{printed}");
    assert!(printed.contains(r#"!with\20space"#), "{printed}");
    assert!(printed.contains(r#"!x\FF"#), "{printed}");
}

#[test]
fn sign_rotated_i64_constants_near_minint_survive_bitcode() {
    let source = r#"
@g = global i64 -9223372036854775807
@h = global i64 -9223372036854775808
define i64 @f(ptr %p) {
  %a = load i64, ptr %p, !range !0
  %b = load i64, ptr %p, !range !1
  %c = add i64 %a, %b
  ret i64 %c
}
!0 = !{i64 0, i64 -9223372036854775807}
!1 = !{i64 0, i64 -9223372036854775808}
"#;
    let mut module = parse_module(source).expect("parse i64 min constants");
    verify_module(&module).expect("verify i64 min constants");
    let bytes = write_bitcode(&mut module).expect("write i64 min constants");
    let read = read_bitcode(&bytes).expect("read i64 min constants");
    verify_module(&read).expect("verify read i64 min constants");
    let printed = print_module(&read);
    assert!(
        printed.contains("@g = global i64 -9223372036854775807"),
        "{printed}"
    );
    assert!(
        printed.contains("@h = global i64 -9223372036854775808"),
        "{printed}"
    );
    assert!(
        printed.contains("!0 = !{i64 0, i64 -9223372036854775807}"),
        "{printed}"
    );
    assert!(
        printed.contains("!1 = !{i64 0, i64 -9223372036854775808}"),
        "{printed}"
    );
}

#[test]
fn duplicate_metadata_attachments_keep_last() {
    let source = r#"
define void @f() {
entry:
  ret void, !foo !0, !foo !1
}
!0 = !{i32 0}
!1 = !{i32 1}
"#;
    let mut module = parse_module(source).expect("parse duplicate attachments");
    let bytes = write_bitcode(&mut module).expect("write duplicate attachments");
    let read = read_bitcode(&bytes).expect("read duplicate attachments");
    let printed = print_module(&read);
    assert_eq!(printed.matches("!foo").count(), 1, "{printed}");
}

#[test]
fn ifunc_partition_and_attachment_survive_bitcode() {
    let source = r#"
define ptr @resolver() {
entry:
  ret ptr null
}
@f = ifunc i32 (), ptr @resolver, partition "p", !custom !0
!0 = !{i32 1}
"#;
    let mut module = parse_module(source).expect("parse ifunc properties");
    verify_module(&module).expect("verify ifunc properties");
    let bytes = write_bitcode(&mut module).expect("write ifunc properties");
    let read = read_bitcode(&bytes).expect("read ifunc properties");
    verify_module(&read).expect("verify read ifunc properties");
    let printed = print_module(&read);
    assert!(
        printed.contains(r#"@f = ifunc i32 (), ptr @resolver, partition "p", !custom !0"#),
        "{printed}"
    );
}

#[test]
fn partition_names_preserve_bytes_in_bitcode() {
    let source = r#"
@g = global i32 0, partition "p\FF"
"#;
    let mut module = parse_module(source).expect("parse partition bytes");
    let bytes = write_bitcode(&mut module).expect("write partition bytes");
    let read = read_bitcode(&bytes).expect("read partition bytes");
    let printed = print_module(&read);
    assert!(printed.contains(r#"partition "p\FF""#), "{printed}");
}

#[test]
fn allockind_repeated_flags_survive_bitcode() {
    let source = r#"
declare ptr @alloc(i64) allockind("alloc,alloc,zeroed")
"#;
    let mut module = parse_module(source).expect("parse repeated allockind");
    let bytes = write_bitcode(&mut module).expect("write repeated allockind");
    let read = read_bitcode(&bytes).expect("read repeated allockind");
    let printed = print_module(&read);
    assert!(
        printed.contains(r#"allockind("alloc,zeroed")"#),
        "{printed}"
    );
}

#[test]
fn allockind_survives_bitcode() {
    let source = r#"
declare ptr @alloc(i64) allockind("alloc,zeroed,aligned")

define ptr @f(i64 %n) {
entry:
  %p = call ptr @alloc(i64 %n) allockind("realloc,aligned")
  ret ptr %p
}
"#;
    let mut module = parse_module(source).expect("parse allockind");
    verify_module(&module).expect("verify allockind");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write allockind bitcode");
    let read = read_bitcode(&bytes).expect("read allockind bitcode");
    verify_module(&read).expect("verify read allockind");
    let after = print_module(&read);
    assert!(
        before.contains(r#"allockind("alloc,zeroed,aligned")"#),
        "{before}"
    );
    assert!(
        before.contains(r#"allockind("realloc,aligned")"#),
        "{before}"
    );
    assert!(
        after.contains(r#"allockind("alloc,zeroed,aligned")"#),
        "{after}"
    );
    assert!(after.contains(r#"allockind("realloc,aligned")"#), "{after}");
}

#[test]
fn distinct_metadata_bitcode_roundtrip() {
    let source = r#"
!rust.metadata = !{!0, !1}

!0 = distinct !{!1, !"later"}
!1 = !{i8 1}
"#;
    let mut module = parse_module(source).expect("parse distinct metadata");
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    verify_module(&read).expect("verify read metadata");
    let printed = print_module(&read);
    assert!(printed.contains("distinct !{"), "{printed}");
    assert!(printed.contains("!\"later\""), "{printed}");
}

#[test]
fn metadata_only_named_struct_survives_bitcode() {
    let source = r#"
%S = type { i32 }
!root = !{!0}
!0 = !{%S zeroinitializer}
"#;
    let mut module = parse_module(source).expect("parse metadata-only struct");
    verify_module(&module).expect("verify metadata-only struct");
    let before = print_module(&module);
    assert!(before.contains("%S = type { i32 }"), "{before}");

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    verify_module(&read).expect("verify read metadata-only struct");
    let after = print_module(&read);
    assert!(after.contains("%S = type { i32 }"), "{after}");
    parse_module(&after).expect("reparse metadata-only struct");
}

#[test]
fn escaped_metadata_names_survive_bitcode() {
    let source = r#"
!llvm\2Emodule.flags = !{!0}
!0 = !{i32 1}
"#;
    let mut module = parse_module(source).expect("parse escaped metadata name");
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    let printed = print_module(&read);
    assert!(printed.contains("!llvm.module.flags = !{!0}"), "{printed}");
}

#[test]
fn byte_escaped_metadata_strings_survive_bitcode() {
    let source = r#"
!root = !{!0}
!0 = !{!"\FF", !"\00"}
"#;
    let mut module = parse_module(source).expect("parse byte metadata strings");
    let before = print_module(&module);
    assert!(before.contains(r#"!"\FF""#), "{before}");

    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn inline_metadata_tuples_are_numbered_after_bitcode() {
    let source = r#"
!root = !{!0}
!0 = !{!{i32 1}}
"#;
    let mut module = parse_module(source).expect("parse inline metadata tuple");
    let bytes = write_bitcode(&mut module).expect("write inline metadata bitcode");
    let read = read_bitcode(&bytes).expect("read inline metadata bitcode");
    let printed = print_module(&read);
    assert!(printed.contains("!0 = !{!1}"), "{printed}");
    assert!(printed.contains("!1 = !{i32 1}"), "{printed}");
}

#[test]
fn identical_metadata_nodes_stay_uniqued_after_bitcode() {
    let source = r#"
!named = !{!0, !1, !2}
!0 = !{i32 1}
!1 = !{i32 1}
!2 = distinct !{i32 1}
"#;
    let mut module = parse_module(source).expect("parse identical metadata nodes");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write uniqued metadata bitcode");
    let read = read_bitcode(&bytes).expect("read uniqued metadata bitcode");
    verify_module(&read).expect("verify read metadata");
    assert_eq!(before, print_module(&read));
    assert_eq!(
        before.matches("!{i32 1}").count(),
        2,
        "one uniqued node plus one distinct node: {before}"
    );
}

#[test]
fn quoted_metadata_call_arguments_survive_bitcode() {
    let source = r#"
declare i1 @llvm.type.test(ptr, metadata)

define i1 @f(ptr %p) {
entry:
  %a = call i1 @llvm.type.test(ptr %p, metadata !"vtable1")
  %b = call i1 @llvm.type.test(ptr %p, metadata !"\FF")
  %c = and i1 %a, %b
  ret i1 %c
}
"#;
    let mut module = parse_module(source).expect("parse metadata call arguments");
    verify_module(&module).expect("verify metadata call arguments");
    let bytes = write_bitcode(&mut module).expect("write metadata call bitcode");
    let read = read_bitcode(&bytes).expect("read metadata call bitcode");
    verify_module(&read).expect("verify read metadata call");
    let printed = print_module(&read);
    assert!(printed.contains("metadata !\"vtable1\""), "{printed}");
    assert!(printed.contains("metadata !\"\\FF\""), "{printed}");
    parse_module(&printed).expect("reparse printed metadata call");
}

#[test]
fn repeated_metadata_call_strings_emit_one_record() {
    let source = r#"
declare i1 @llvm.type.test(ptr, metadata)

define i1 @f(ptr %p) {
entry:
  %a = call i1 @llvm.type.test(ptr %p, metadata !"vtable")
  %b = call i1 @llvm.type.test(ptr %p, metadata !"vtable")
  %c = and i1 %a, %b
  ret i1 %c
}
"#;
    let mut module = parse_module(source).expect("parse repeated metadata strings");
    let bytes = write_bitcode(&mut module).expect("write repeated metadata bitcode");
    let read = read_bitcode(&bytes).expect("read repeated metadata bitcode");
    let strings = read
        .metadata
        .iter()
        .filter(|(_, metadata)| matches!(metadata, Metadata::String(_)))
        .count();
    assert_eq!(strings, 1, "bitcode must not duplicate an identical string");
    let printed = print_module(&read);
    assert_eq!(
        printed.matches(r#"metadata !"vtable""#).count(),
        2,
        "{printed}"
    );
}

#[test]
fn unrooted_metadata_order_survives_bitcode() {
    let source = r#"
!0 = !{!1, !2, !3}
!1 = !{!4}
!2 = !{i32 7}
!3 = !{i32 8}
!4 = !{i32 7}
"#;
    let mut module = parse_module(source).expect("parse unrooted metadata");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write unrooted metadata");
    let read = read_bitcode(&bytes).expect("read unrooted metadata");
    let after = print_module(&read);
    assert_eq!(before, after, "bitcode roundtrip reordered metadata");
}

#[test]
fn shared_acyclic_metadata_is_one_node_in_bitcode() {
    let source = r#"
!n = !{!0, !2}
!0 = !{!1}
!1 = !{}
!2 = !{!1}
"#;
    let mut module = parse_module(source).expect("parse shared acyclic metadata");
    let bytes = write_bitcode(&mut module).expect("write shared acyclic metadata");
    let read = read_bitcode(&bytes).expect("read shared acyclic metadata");
    let printed = print_module(&read);
    assert!(printed.contains("!n = !{!0, !0}"), "{printed}");
    assert!(!printed.contains("!2 ="), "{printed}");
}

#[test]
fn invoke_only_metadata_is_emitted() {
    let source = r#"
declare void @g(metadata)
declare i32 @__gxx_personality_v0(...)

define void @f() personality ptr @__gxx_personality_v0 {
entry:
  invoke void @g(metadata !"tag") to label %normal unwind label %lpad
normal:
  ret void
lpad:
  %lp = landingpad { ptr, i32 } cleanup
  resume { ptr, i32 } %lp
}
"#;
    // No invoke that verifies takes metadata: this is for -disable-verify.
    let mut module = parse_module(source).expect("parse invoke metadata");
    let bytes = write_bitcode(&mut module).expect("write invoke metadata");
    let read = read_bitcode(&bytes).expect("read invoke metadata");
    let printed = print_module(&read);
    assert!(printed.contains("metadata !\"tag\""), "{printed}");
}

#[test]
fn equal_metadata_strings_survive_bitcode() {
    let source = r#"
!named = !{!0}
!0 = !{!"same", !"same"}
"#;
    let mut module = parse_module(source).expect("parse metadata strings");
    let bytes = write_bitcode(&mut module).expect("write metadata strings");
    let read = read_bitcode(&bytes).expect("read metadata strings");
    let strings = read
        .metadata
        .iter()
        .filter(|(_, metadata)| matches!(metadata, Metadata::String(_)))
        .count();
    assert_eq!(strings, 1, "bitcode must keep one string");
    let root = read.named_metadata[0].1[0];
    let Metadata::Node { operands, .. } = read.metadata(root) else {
        panic!("named root is not a node");
    };
    assert_eq!(operands[0], operands[1], "string operands must share an id");
}

#[test]
fn identical_aggregate_metadata_values_survive_bitcode() {
    let source = r#"
!named = !{!0, !1}
!0 = !{[2 x i32] [i32 1, i32 2]}
!1 = !{[2 x i32] [i32 1, i32 2]}
"#;
    let mut module = parse_module(source).expect("parse aggregate metadata values");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write aggregate metadata values");
    let read = read_bitcode(&bytes).expect("read aggregate metadata values");
    assert_eq!(before, print_module(&read));
}

#[test]
fn keeps_named_result_after_overflow_result_map() {
    let mut source = String::with_capacity(2_000_000);
    source.push_str("define i32 @f() {\nentry:\n");
    for index in 0..u32::from(u16::MAX) {
        writeln!(source, "  %{index} = add i32 0, 1").expect("format instruction");
    }
    source.push_str("  %last = add i32 0, 1\n  ret i32 %last\n}\n");

    let mut module = parse_module(&source).expect("parse overflow result function");
    let bytes = write_bitcode(&mut module).expect("write overflow result function");
    let read = read_bitcode(&bytes).expect("read overflow result function");
    let printed = print_module(&read);
    assert!(printed.contains("%last = add i32 0, 1"), "{printed}");
    assert!(printed.contains("ret i32 %last"), "{printed}");
}

#[test]
fn reads_cpp_debug_locations_from_function_records() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_info.bc");
    let bytes = fs::read(path).expect("read debug bitcode fixture");
    let module = read_bitcode(&bytes).expect("read debug bitcode fixture");
    verify_module(&module).expect("verify debug bitcode fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DILocation(line: 2, column: 3"),
        "{printed}"
    );
    assert!(printed.contains("!DILexicalBlockFile("), "{printed}");
    assert!(printed.contains("!dbg"), "{printed}");
}

#[test]
fn distinct_instruction_debug_location_uses_shared_record() {
    fn check(module: &llvm_rust_ir::Module) {
        let (_, keep) = module
            .named_metadata
            .iter()
            .find(|(name, _)| module.name(*name) == "keep")
            .expect("keep named metadata");
        let kept = keep[0];
        let function = module.functions.iter().next().expect("function").1;
        let inst = function.insts.iter().next().expect("instruction").0;
        let dbg = function
            .inst_metadata
            .debug_loc(inst)
            .expect("dbg attachment");
        assert_ne!(dbg, kept);
        let Metadata::Location { distinct, .. } = module.metadata(dbg) else {
            panic!("dbg attachment is not a location");
        };
        assert!(!distinct);
        let Metadata::Location { distinct, .. } = module.metadata(kept) else {
            panic!("kept metadata is not a location");
        };
        assert!(distinct);
    }

    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/distinct_location.ll");
    let source = fs::read_to_string(path).expect("read distinct location source");

    let mut module = parse_module(&source).expect("parse distinct location source");
    let bytes = write_bitcode(&mut module).expect("write native distinct location");
    check(&read_bitcode(&bytes).expect("read native distinct location"));
}

#[test]
fn distinct_debug_location_keeps_separate_identity() {
    fn check(module: &llvm_rust_ir::Module) {
        let function = module.functions.iter().next().expect("function").1;
        let inst = function.insts.iter().next().expect("instruction").0;
        let dbg = function
            .inst_metadata
            .debug_loc(inst)
            .expect("dbg attachment");
        let Metadata::Location { distinct, .. } = module.metadata(dbg) else {
            panic!("dbg attachment is not a location");
        };
        assert!(
            !distinct,
            "inline location must not borrow the distinct metadata node"
        );
        let mut distinct = 0;
        let mut shared = 0;
        for (_, metadata) in module.metadata.iter() {
            if let Metadata::Location {
                distinct: is_distinct,
                location:
                    DebugLocation {
                        line: 1, column: 1, ..
                    },
            } = metadata
            {
                if *is_distinct {
                    distinct += 1;
                } else {
                    shared += 1;
                }
            }
        }
        assert_eq!((distinct, shared), (1, 1));
    }

    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/distinct_location.bc");
    let bytes = fs::read(path).expect("read distinct location fixture");
    let mut module = read_bitcode(&bytes).expect("read distinct location fixture");
    verify_module(&module).expect("verify distinct location fixture");
    check(&module);

    let bytes = write_bitcode(&mut module).expect("write distinct location fixture");
    let module = read_bitcode(&bytes).expect("read written distinct location fixture");
    check(&module);
}

#[test]
fn debug_records_survive_text_and_bitcode_roundtrip() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/v2/debug_records.ll");
    let source = fs::read_to_string(path).expect("read debug record fixture");
    let mut module = parse_module(&source).expect("parse debug record fixture");
    verify_module(&module).expect("verify debug record fixture");
    let printed = print_module(&module);
    for record in [
        "#dbg_declare(",
        "#dbg_value(",
        "#dbg_assign(",
        "#dbg_label(",
    ] {
        assert!(printed.contains(record), "missing {record}: {printed}");
    }
    let bytes = write_bitcode(&mut module).expect("write debug record fixture");
    let read = read_bitcode(&bytes).expect("read debug record fixture");
    verify_module(&read).expect("verify debug record bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn wide_di_enumerator_survives_text_and_bitcode_roundtrip() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/wide_enumerator.ll");
    let source = fs::read_to_string(path).expect("read wide enumerator fixture");
    let mut module = parse_module(&source).expect("parse wide enumerator fixture");
    verify_module(&module).expect("verify wide enumerator fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains(
            "!DIEnumerator(name: \"big\", value: 18446744073709551616, isUnsigned: true)"
        ),
        "{printed}"
    );
    assert!(
        printed.contains("!DIEnumerator(name: \"neg\", value: -9223372036854775809)"),
        "{printed}"
    );
    assert!(
        printed.contains(
            "!DIEnumerator(name: \"unsigned_2_131\", value: 2722258935367507707706996859454145691648, isUnsigned: true)"
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            "!DIEnumerator(name: \"signed_2_130\", value: -1361129467683753853853498429727072845824)"
        ),
        "{printed}"
    );
    let bytes = write_bitcode(&mut module).expect("write wide enumerator fixture");
    let read = read_bitcode(&bytes).expect("read wide enumerator fixture");
    verify_module(&read).expect("verify wide enumerator bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn debug_arg_list_survives_text_and_bitcode_roundtrip() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_arglist.ll");
    let source = fs::read_to_string(path).expect("read debug arg-list fixture");
    let mut module = parse_module(&source).expect("parse debug arg-list fixture");
    verify_module(&module).expect("verify debug arg-list fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("#dbg_value(!DIArgList(i32 %a, i32 %b, i32 7),"),
        "{printed}"
    );
    assert!(
        printed.contains("#dbg_value(!DIArgList(i64 %w),"),
        "{printed}"
    );
    let bytes = write_bitcode(&mut module).expect("write debug arg-list fixture");
    let read = read_bitcode(&bytes).expect("read debug arg-list fixture");
    verify_module(&read).expect("verify debug arg-list bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn reads_cpp_debug_arg_list_from_function_records() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_arglist.bc");
    let bytes = fs::read(path).expect("read C++ debug arg-list fixture");
    let module = read_bitcode(&bytes).expect("read C++ debug arg-list fixture");
    verify_module(&module).expect("verify C++ debug arg-list fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("#dbg_value(!DIArgList(i32 %a, i32 %b, i32 7),"),
        "{printed}"
    );
    assert!(
        printed.contains("#dbg_value(!DIArgList(i64 %w),"),
        "{printed}"
    );
}

#[test]
fn macro_and_template_parameter_roundtrip() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_macro.ll");
    let source = fs::read_to_string(path).expect("read macro fixture");
    let mut module = parse_module(&source).expect("parse macro fixture");
    verify_module(&module).expect("verify macro fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DIMacro(type: DW_MACINFO_define, line: 1, name: \"FOO\", value: \"1\")"),
        "{printed}"
    );
    assert!(
        printed.contains("!DIMacroFile(file: !1, nodes: !4)"),
        "{printed}"
    );
    assert!(
        printed.contains("!DITemplateTypeParameter(name: \"T\", type: !9)"),
        "{printed}"
    );
    assert!(
        printed.contains(
            "!DITemplateValueParameter(name: \"N\", type: !9, defaulted: true, value: i32 4)"
        ),
        "{printed}"
    );
    let bytes = write_bitcode(&mut module).expect("write macro fixture");
    let read = read_bitcode(&bytes).expect("read macro fixture");
    verify_module(&read).expect("verify macro bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn reads_cpp_macro_and_template_parameters() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_macro.bc");
    let bytes = fs::read(path).expect("read C++ macro fixture");
    let module = read_bitcode(&bytes).expect("read C++ macro fixture");
    verify_module(&module).expect("verify C++ macro fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("type: DW_MACINFO_define")
            && printed.contains("!DITemplateTypeParameter(name: \"T\"")
            && printed.contains("value: i32 4"),
        "{printed}"
    );
}

#[test]
fn namespace_and_imported_entity_roundtrip() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_namespace.ll");
    let source = fs::read_to_string(path).expect("read namespace fixture");
    let mut module = parse_module(&source).expect("parse namespace fixture");
    verify_module(&module).expect("verify namespace fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DINamespace(name: \"ns\", scope: !0, exportSymbols: true)"),
        "{printed}"
    );
    assert!(
        printed.contains(
            "!DIImportedEntity(tag: DW_TAG_imported_module, name: \"ns\", scope: !0, \
             entity: !4, file: !1, line: 3, elements: !5)"
        ),
        "{printed}"
    );
    let bytes = write_bitcode(&mut module).expect("write namespace fixture");
    let read = read_bitcode(&bytes).expect("read namespace fixture");
    verify_module(&read).expect("verify namespace bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn reads_cpp_namespace_and_imported_entity() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_namespace.bc");
    let bytes = fs::read(path).expect("read C++ namespace fixture");
    let module = read_bitcode(&bytes).expect("read C++ namespace fixture");
    verify_module(&module).expect("verify C++ namespace fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DINamespace(name: \"ns\"")
            && printed.contains("tag: DW_TAG_imported_module")
            && printed.contains("exportSymbols: true"),
        "{printed}"
    );
}

#[test]
fn global_variable_debug_info_roundtrip() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_global.ll");
    let source = fs::read_to_string(path).expect("read global debug fixture");
    let mut module = parse_module(&source).expect("parse global debug fixture");
    verify_module(&module).expect("verify global debug fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains(
            "!DIGlobalVariable(name: \"g\", linkageName: \"g\", scope: !2, file: !3, \
             line: 1, type: !5, isLocal: false, isDefinition: true, align: 32)"
        ),
        "{printed}"
    );
    assert!(
        printed.contains("!DIGlobalVariableExpression(var: !1, expr: !DIExpression())"),
        "{printed}"
    );
    let bytes = write_bitcode(&mut module).expect("write global debug fixture");
    let read = read_bitcode(&bytes).expect("read global debug fixture");
    verify_module(&read).expect("verify global debug bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn reads_cpp_global_variable_debug_info() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_global.bc");
    let bytes = fs::read(path).expect("read C++ global debug fixture");
    let module = read_bitcode(&bytes).expect("read C++ global debug fixture");
    verify_module(&module).expect("verify C++ global debug fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DIGlobalVariable(name: \"g\"")
            && printed.contains("!DIGlobalVariableExpression(var:")
            && printed.contains("globals: !"),
        "{printed}"
    );
}

/// The fixture's member with an expression for `extraData` breaks the
/// C++ Verifier's `visitDIDerivedType`, a debug-info check; the rest of the
/// module verifies.
fn assert_only_extra_data_error(result: Result<(), Vec<llvm_rust_support::Error>>) {
    let errors = result.expect_err("an expression is not a valid extraData");
    let messages: Vec<&str> = errors.iter().map(|error| error.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "extraData must be ConstantAsMetadata, MDString, DIObjCProperty, or MDTuple with single ConstantAsMetadata operand"
        ]
    );
    assert!(errors[0].is_debug_info());
}

#[test]
fn derived_type_roundtrip() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/debug_derived_type.ll");
    let source = fs::read_to_string(path).expect("read derived type fixture");
    let mut module = parse_module(&source).expect("parse derived type fixture");
    assert_only_extra_data_error(verify_module(&module));
    let printed = print_module(&module);
    assert!(
        printed.contains(
            "!DIDerivedType(tag: DW_TAG_pointer_type, name: \"ptr\", scope: !2, \
             file: !2, line: 1, baseType: !0, size: 64, align: 64, \
             dwarfAddressSpace: 3)"
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            "!DIDerivedType(tag: DW_TAG_member, name: \"m\", baseType: !0, \
             size: 32, align: 32, offset: 8, flags: DIFlagPublic, \
             extraData: !DIExpression(DW_OP_plus_uconst, 4))"
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            "!DIDerivedType(tag: DW_TAG_member, name: \"dyn\", baseType: !0, \
             size: !DIExpression(DW_OP_plus_uconst, 4), align: 8, \
             offset: !DIExpression(DW_OP_plus_uconst, 4))"
        ),
        "{printed}"
    );
    let bytes = write_bitcode(&mut module).expect("write derived type fixture");
    let read = read_bitcode(&bytes).expect("read derived type fixture");
    assert_only_extra_data_error(verify_module(&read));
    assert_eq!(printed, print_module(&read));
}

#[test]
fn reads_cpp_derived_type() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/debug_derived_type.bc");
    let bytes = fs::read(path).expect("read C++ derived type fixture");
    let module = read_bitcode(&bytes).expect("read C++ derived type fixture");
    assert_only_extra_data_error(verify_module(&module));
    let printed = print_module(&module);
    assert!(
        printed.contains("tag: DW_TAG_pointer_type")
            && printed.contains("size: 64")
            && printed.contains("dwarfAddressSpace: 3")
            && printed.contains("extraData: !DIExpression(DW_OP_plus_uconst, 4)"),
        "{printed}"
    );
}

#[test]
fn enumerator_roundtrip_preserves_signed_and_unsigned_values() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_enumerator.ll");
    let source = fs::read_to_string(path).expect("read enumerator fixture");
    let mut module = parse_module(&source).expect("parse enumerator fixture");
    verify_module(&module).expect("verify enumerator fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DIEnumerator(name: \"A\", value: 0)"),
        "{printed}"
    );
    assert!(
        printed.contains("!DIEnumerator(name: \"B\", value: -1)"),
        "{printed}"
    );
    assert!(
        printed
            .contains("!DIEnumerator(name: \"C\", value: 18446744073709551615, isUnsigned: true)"),
        "{printed}"
    );
    let bytes = write_bitcode(&mut module).expect("write enumerator fixture");
    let read = read_bitcode(&bytes).expect("read enumerator fixture");
    verify_module(&read).expect("verify enumerator bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn reads_cpp_enumerator() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_enumerator.bc");
    let bytes = fs::read(path).expect("read C++ enumerator fixture");
    let module = read_bitcode(&bytes).expect("read C++ enumerator fixture");
    verify_module(&module).expect("verify C++ enumerator fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DIEnumerator(name: \"B\", value: -1)")
            && printed.contains("value: 18446744073709551615, isUnsigned: true"),
        "{printed}"
    );
}

#[test]
fn subrange_and_array_type_roundtrip() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_subrange.ll");
    let source = fs::read_to_string(path).expect("read subrange fixture");
    let mut module = parse_module(&source).expect("parse subrange fixture");
    verify_module(&module).expect("verify subrange fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DISubrange(count: 4, lowerBound: 1)"),
        "{printed}"
    );
    assert!(
        printed.contains("!DISubrange(lowerBound: 0, upperBound: 5, stride: 2)"),
        "{printed}"
    );
    assert!(printed.contains("tag: DW_TAG_array_type"), "{printed}");
    let bytes = write_bitcode(&mut module).expect("write subrange fixture");
    let read = read_bitcode(&bytes).expect("read subrange fixture");
    verify_module(&read).expect("verify subrange bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn reads_cpp_subrange_and_array_type() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_subrange.bc");
    let bytes = fs::read(path).expect("read C++ subrange fixture");
    let module = read_bitcode(&bytes).expect("read C++ subrange fixture");
    verify_module(&module).expect("verify C++ subrange fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DISubrange(count: 4, lowerBound: 1)")
            && printed.contains("!DISubrange(lowerBound: 0, upperBound: 5, stride: 2)"),
        "{printed}"
    );
}

#[test]
fn composite_type_survives_text_and_bitcode_roundtrip() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_composite.ll");
    let source = fs::read_to_string(path).expect("read composite type fixture");
    let mut module = parse_module(&source).expect("parse composite type fixture");
    verify_module(&module).expect("verify composite type fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains(
            "!DICompositeType(tag: DW_TAG_class_type, name: \"C\", scope: !1, file: !1, \
             line: 3, size: 64, align: 64, offset: 8, flags: DIFlagTypePassByValue, \
             elements: !2, runtimeLang: DW_LANG_C_plus_plus, identifier: \"C\", \
             annotations: !5)"
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            "!DICompositeType(tag: DW_TAG_structure_type, name: \"C\", scope: !1, file: !1, \
             line: 3, flags: DIFlagFwdDecl, identifier: \"C\")"
        ),
        "{printed}"
    );
    let bytes = write_bitcode(&mut module).expect("write composite type fixture");
    let read = read_bitcode(&bytes).expect("read composite type fixture");
    verify_module(&read).expect("verify composite type bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn reads_cpp_composite_type() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_composite.bc");
    let bytes = fs::read(path).expect("read C++ composite type fixture");
    let module = read_bitcode(&bytes).expect("read C++ composite type fixture");
    verify_module(&module).expect("verify C++ composite type fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("tag: DW_TAG_class_type") && printed.contains("size: 64"),
        "{printed}"
    );
}

#[test]
fn legacy_debug_intrinsics_upgrade_to_debug_records() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_intrinsics.ll");
    let source = fs::read_to_string(path).expect("read debug intrinsic fixture");
    let mut module = parse_module(&source).expect("parse debug intrinsic fixture");
    verify_module(&module).expect("verify debug intrinsic fixture");
    let printed = print_module(&module);
    for record in [
        "#dbg_declare(ptr %p",
        "#dbg_value(i32 %x",
        "#dbg_value(ptr %p, !8, !DIExpression(DW_OP_deref)",
        "#dbg_assign(i32 %x",
        "#dbg_label(",
    ] {
        assert!(printed.contains(record), "missing {record}: {printed}");
    }
    assert!(!printed.contains("declare void @llvm.dbg."), "{printed}");
    let bytes = write_bitcode(&mut module).expect("write debug intrinsic fixture");
    let read = read_bitcode(&bytes).expect("read debug intrinsic fixture");
    verify_module(&read).expect("verify debug intrinsic bitcode");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn written_bitcode_carries_a_guid_list() {
    // C++ treats bitcode without MODULE_CODE_GUIDLIST as legacy and attaches
    // `!guid` to every definition; our own output must not trigger that.
    let mut module = parse_module(
        "source_filename = \"g.c\"\n@g = global i32 0\ndefine internal void @f() {\n  ret void\n}\n",
    )
    .expect("parse module");
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let read = read_bitcode(&bytes).expect("read bitcode");
    assert!(!print_module(&read).contains("!guid"));
}

#[test]
fn reads_cpp_legacy_debug_intrinsics() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_intrinsics.bc");
    let bytes = fs::read(path).expect("read C++ debug intrinsic fixture");
    let module = read_bitcode(&bytes).expect("read C++ debug intrinsic fixture");
    verify_module(&module).expect("verify C++ debug intrinsic fixture");
    let printed = print_module(&module);
    // The fixture predates MODULE_CODE_GUIDLIST, so the reader assigns @f a
    // `!guid` (as C++ does), which shifts the later metadata numbers.
    assert!(
        printed.contains("define i32 @f(i32 %x) !dbg !4 !guid !8 {"),
        "{printed}"
    );
    assert!(
        printed.contains(
            "#dbg_assign(i32 %x, !9, !DIExpression(), !11, ptr %p, !DIExpression(), !10)"
        ),
        "{printed}"
    );
    assert!(
        printed.contains("#dbg_value(ptr %p, !9, !DIExpression(DW_OP_deref), !10)"),
        "{printed}"
    );
}

#[test]
fn reads_cpp_debug_records_from_function_records() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/debug_records.bc");
    let bytes = fs::read(path).expect("read C++ debug record fixture");
    let module = read_bitcode(&bytes).expect("read C++ debug record fixture");
    verify_module(&module).expect("verify C++ debug record fixture");
    let printed = print_module(&module);
    // The fixture predates MODULE_CODE_GUIDLIST, so the reader assigns @f a
    // `!guid` (as C++ does), which shifts the later metadata numbers.
    assert!(
        printed.contains("define i32 @f(i32 %x) !dbg !4 !guid !8 {"),
        "{printed}"
    );
    assert!(printed.contains("#dbg_declare(ptr %p"), "{printed}");
    assert!(printed.contains("#dbg_value(i32 %x"), "{printed}");
    assert!(
        printed.contains(
            "#dbg_assign(i32 %x, !9, !DIExpression(), !11, ptr %p, !DIExpression(), !10)"
        ),
        "{printed}"
    );
    assert!(printed.contains("#dbg_label(!12, !10)"), "{printed}");
}

#[test]
fn wide_decimal_and_composite_debug_fields_survive_bitcode() {
    let source = r#"
@next = global fp128 1.0000000000000000000000000000000002
@tenth = global fp128 0.1
@g = global i32 0, !type !0
!0 = !DICompositeType(tag: DW_TAG_array_type, size: 32, align: 64, num_extra_inhabitants: 7, specification: !1, enumKind: DW_APPLE_ENUM_KIND_Open, bitStride: !2)
!1 = !DICompositeType(tag: DW_TAG_structure_type, name: "S")
!2 = !DIExpression()
"#;
    let mut module = parse_module(source).expect("parse wide decimal and debug fields");
    let before = print_module(&module);
    assert!(
        before.contains("@next = global fp128 f0x3FFF0000000000000000000000000001"),
        "{before}"
    );
    assert!(
        before.contains("@tenth = global fp128 1.000000e-01"),
        "{before}"
    );
    assert!(before.contains("num_extra_inhabitants: 7"), "{before}");
    assert!(
        before.contains("enumKind: DW_APPLE_ENUM_KIND_Open"),
        "{before}"
    );
    let bytes = write_bitcode(&mut module).expect("write wide decimal and debug fields");
    let read = read_bitcode(&bytes).expect("read wide decimal and debug fields");
    verify_module(&read).expect("verify wide decimal and debug fields");
    assert_eq!(before, print_module(&read));
}

#[test]
fn common_block_module_objc_and_generic_debug_nodes_survive_bitcode() {
    let source = r#"
!named = !{!0, !1, !2, !3, !4, !5}
!0 = !DIFile(filename: "a.c", directory: "/tmp")
!1 = !DICommonBlock(scope: null, declaration: null, name: "a", file: !0, line: 4)
!2 = !DIModule(scope: null, name: "M", configMacros: "-DNDEBUG", includePath: "/inc", apinotes: "/m.apinotes", file: !0, line: 1, isDecl: true)
!3 = !DIObjCProperty(name: "p", file: !0, line: 7, setter: "setP", getter: "getP", attributes: 7, type: null)
!4 = !GenericDINode(tag: DW_TAG_entry_point, header: "h", operands: {!0})
!5 = !DIExpression(DW_OP_LLVM_convert, 16, DW_ATE_unsigned, DW_OP_LLVM_convert, 32, DW_ATE_signed)
"#;
    let mut module = parse_module(source).expect("parse new debug nodes");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write new debug nodes");
    let read = read_bitcode(&bytes).expect("read new debug nodes");
    verify_module(&read).expect("verify new debug nodes");
    assert_eq!(before, print_module(&read));
}

#[test]
fn roundtrips_fastmath_casts_and_ptrtoaddr() {
    let source = r#"
@i = global i32 0
@g = global i64 ptrtoaddr (ptr @i to i64)
define i64 @f(ptr %p, float %x, i32 %n) {
  %a = ptrtoaddr ptr %p to i64
  %b = fpext nnan float %x to double
  %c = uitofp nsz nneg i32 %n to float
  ret i64 %a
}
"#;
    let mut module = parse_module(source).expect("parse fastmath/ptrtoaddr fixture");
    verify_module(&module).expect("verify fastmath/ptrtoaddr fixture");
    let printed = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write fastmath/ptrtoaddr fixture");
    let read = read_bitcode(&bytes).expect("read fastmath/ptrtoaddr fixture");
    verify_module(&read).expect("verify fastmath/ptrtoaddr bitcode");
    assert_eq!(printed, print_module(&read));
    assert!(printed.contains("fpext nnan float"), "{printed}");
    assert!(printed.contains("uitofp nsz nneg i32"), "{printed}");
    assert!(
        printed.contains("%a = ptrtoaddr ptr %p to i64"),
        "{printed}"
    );
}

#[test]
fn roundtrips_riscv_vls_calling_convention() {
    let source = r#"
declare riscv_vls_cc(64) void @g()
define riscv_vls_cc(32) void @f() {
  call riscv_vls_cc(64) void @g()
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse RISC-V VLS calling convention");
    verify_module(&module).expect("verify RISC-V VLS calling convention");
    let printed = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write RISC-V VLS calling convention");
    let read = read_bitcode(&bytes).expect("read RISC-V VLS calling convention");
    verify_module(&read).expect("verify RISC-V VLS bitcode");
    assert_eq!(printed, print_module(&read));
    assert!(printed.contains("define riscv_vls_cc(32)"), "{printed}");
    assert!(printed.contains("call riscv_vls_cc(64)"), "{printed}");
}

#[test]
fn round_trips_use_list_orders() {
    let source = r#"
define i32 @f(i32 %a, i32 %b, i32 %c, i32 %d) {
entry:
  br label %first

0:
  %eh = mul i32 %e, %1
  %sum = add i32 %eh, %ef
  br label %preexit

preexit:
  %product = phi i32 [ %ef, %first ], [ %sum, %0 ]
  %backto0 = icmp slt i32 %product, -9
  br i1 %backto0, label %0, label %exit

exit:
  ret i32 %product

first:
  %e = add i32 %a, 7
  %f = add i32 %b, 7
  %g = add i32 %c, 8
  %1 = add i32 %d, 8
  %ef = mul i32 %e, %f
  %g1 = mul i32 %g, %1
  %goto0 = icmp slt i32 %g1, -9
  br i1 %goto0, label %0, label %preexit

  uselistorder i32 7, { 1, 0 }
  uselistorder i32 %1, { 1, 0 }
  uselistorder i32 %e, { 1, 0 }
  uselistorder label %0, { 1, 0 }
  uselistorder label %preexit, { 1, 0 }
}
"#;
    let mut module = parse_module(source).expect("parse use-list orders");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write use-list orders");
    let read = read_bitcode(&bytes).expect("read use-list orders");
    let after = print_module(&read);
    assert_eq!(before, after);
    assert!(after.contains("; preds = %preexit, %first"), "{after}");
    assert!(after.contains("; preds = %0, %first"), "{after}");
}

#[test]
fn a_use_list_order_of_an_undeclared_intrinsic_is_written() {
    // The order names the function the calls refer to, so a name called with
    // one type keeps its forward reference as the declaration.
    let source = "define i64 @f() {\n  %a = call i64 @llvm.vscale.i64()\n  \
                  %b = call i64 @llvm.vscale.i64()\n  %s = sub i64 %a, %b\n  ret i64 %s\n}\n\
                  uselistorder ptr @llvm.vscale.i64, { 1, 0 }\n";
    let mut module = parse_module(source).expect("parse");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(before, print_module(&read));
}

#[test]
fn uselistorder_follows_a_forward_reference_to_its_definition() {
    // LLParser moves the uses made before a definition to the new value,
    // which reverses them, except for two uses in one constant. The records
    // are checked against the use lists C++ builds for the same text.
    let source = |definition: &str| {
        format!(
            "define void @f() {{\n  store ptr @b, ptr @b\n  ret void\n}}\n\
             @s = global {{ ptr, i32, ptr }} {{ ptr @b, i32 1, ptr @b }}\n\
             uselistorder ptr @b, {{ 3, 0, 2, 1 }}\n{definition}\n\
             define ptr @r() {{\n  ret ptr @b\n}}\n\
             uselistorder ptr @b, {{ 1, 0, 2, 4, 3 }}\n"
        )
    };
    for definition in [
        "@b = global i32 0",
        "@z = global i32 0\n@b = alias i32, ptr @z",
        "@b = ifunc void (), ptr @z\ndefine ptr @z() {\n  ret ptr null\n}",
        "declare void @b()",
        "define void @b() {\n  ret void\n}",
    ] {
        let module = parse_module(&source(definition)).expect(definition);
        let records: Vec<_> = module
            .use_list_orders
            .iter()
            .map(|order| module.bitcode_use_list_record(order))
            .collect();
        assert_eq!(records, [Some(vec![1, 0, 2, 4, 3])], "{definition}");
    }
}

#[test]
fn uselistorder_of_an_intrinsic_without_a_declaration() {
    // The declaration is made at the end of the module, as a definition
    // that replaces the forward reference.
    let source = |declaration: &str| {
        format!(
            "{declaration}define i32 @f(i32 %a) {{\n  \
             %x = call i32 @llvm.umax.i32(i32 %a, i32 1)\n  \
             %y = call i32 @llvm.umax.i32(i32 %x, i32 2)\n  \
             %z = call i32 @llvm.umax.i32(i32 %y, i32 3)\n  ret i32 %z\n}}\n\
             uselistorder ptr @llvm.umax.i32, {{ 1, 2, 0 }}\n"
        )
    };
    let record = |source: &str| {
        let module = parse_module(source).expect(source);
        module.bitcode_use_list_record(&module.use_list_orders[0])
    };
    let declared = record(&source("declare i32 @llvm.umax.i32(i32, i32)\n"));
    assert_eq!(declared, Some(vec![1, 2, 0]));
    assert_eq!(record(&source("")), Some(vec![1, 0, 2]));
}

#[test]
fn uselistorder_of_a_function_an_upgrade_removes_is_dropped() {
    // The calls become debug records, so the declaration has no uses left
    // and is not written.
    let source = r#"define void @f() !dbg !3 {
  %a = alloca i32
  %b = alloca i32
  call void @llvm.dbg.declare(metadata ptr %a, metadata !5, metadata !DIExpression()), !dbg !7
  call void @llvm.dbg.declare(metadata ptr %b, metadata !6, metadata !DIExpression()), !dbg !7
  ret void
}
declare void @llvm.dbg.declare(metadata, metadata, metadata)
uselistorder ptr @llvm.dbg.declare, { 1, 0 }
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2}
!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 2, !"Debug Info Version", i32 3}
!3 = distinct !DISubprogram(name: "f", file: !1, unit: !0, type: !4, spFlags: DISPFlagDefinition)
!4 = !DISubroutineType(types: !{})
!5 = !DILocalVariable(name: "a", scope: !3, file: !1)
!6 = !DILocalVariable(name: "b", scope: !3, file: !1)
!7 = !DILocation(line: 1, scope: !3)
"#;
    let mut module = parse_module(source).expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert!(read.use_list_orders.is_empty());
}

#[test]
fn a_later_call_keeps_the_final_uselistorder_in_bitcode() {
    // The directive covers the two initializers, then the call below it adds
    // a third use at the front of the list. The bitcode carries the final
    // permutation, including that later use.
    let source = "declare void @g()\n@a = global ptr @g\n@b = global ptr @g\n\
                  uselistorder ptr @g, { 1, 0 }\n\
                  define void @f() {\n  call void @g()\n  ret void\n}\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![1, 2, 0]);
    // The reader materializes the initializers before the call, so the
    // serialized ranks must leave that order unchanged.
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![0, 1, 2])
    );
    // C++ writes no record for a list the reader already builds in order.
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert!(
        read.use_list_orders.is_empty(),
        "{:?}",
        read.use_list_orders
    );
}

#[test]
fn a_use_list_the_reader_already_builds_gets_no_record() {
    // The directive puts @g's uses in the order the reader creates them, so
    // predictValueUseListOrderImpl finds the list sorted and writes nothing;
    // an identity record was written before.
    let source = "@g = global i32 0\n@a = global ptr @g\n@b = global ptr @g\n\
                  define void @f() {\n  store i32 1, ptr @g\n  ret void\n}\n\
                  uselistorder ptr @g, { 0, 2, 1 }\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![0, 1, 2])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert!(
        read.use_list_orders.is_empty(),
        "{:?}",
        read.use_list_orders
    );
    // Another order still gets its record.
    let source = source.replace("{ 0, 2, 1 }", "{ 1, 0, 2 }");
    let mut module = parse_module(&source).expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders.len(), 1);
}

#[test]
fn metadata_references_are_not_uses_for_uselistorder() {
    // ValueAsMetadata and LocalAsMetadata do not use the value: the
    // directive counts the two stores only, wherever the metadata is.
    for source in [
        "@g = global i32 0\n!named = !{!1}\n!1 = !{ptr @g}\n\
         define void @f() {\n  store i32 1, ptr @g\n  store i32 2, ptr @g\n  ret void\n}\n\
         uselistorder ptr @g, { 1, 0 }\n",
        "@g = global i32 0\n\
         define void @f() {\n  store i32 1, ptr @g\n  store i32 2, ptr @g, !foo !0\n  ret void\n}\n\
         uselistorder ptr @g, { 1, 0 }\n!0 = !{ptr @g}\n",
        "declare void @llvm.dbg.value(metadata, metadata, metadata)\n\
         define void @f(i32 %x) {\n  %a = add i32 %x, 1\n\
         call void @llvm.dbg.value(metadata i32 %x, metadata !1, metadata !DIExpression())\n\
         %b = add i32 %x, 2\n  ret void\n  uselistorder i32 %x, { 1, 0 }\n}\n!1 = !{}\n",
    ] {
        let mut module = parse_module(source).expect("parse");
        assert_eq!(
            module.bitcode_use_list_record(&module.use_list_orders[0]),
            Some(vec![1, 0]),
            "{source}"
        );
        let bytes = write_bitcode(&mut module).expect("write");
        let read = read_bitcode(&bytes).expect("read");
        assert_eq!(read.use_list_orders.len(), 1, "{source}");
    }
}

#[test]
fn uselistorder_applies_to_a_constant_expression() {
    // LLParser uniques the expression, so both stores use one value whose
    // use list the directive orders, at module level or in the function.
    let body = "@g = global i32 0\n\
                define void @f() {\n  store i32 1, ptr getelementptr (i8, ptr @g, i64 1)\n\
                store i32 2, ptr getelementptr (i8, ptr @g, i64 1)\n  ret void\n";
    let directive = "uselistorder ptr getelementptr (i8, ptr @g, i64 1), { 1, 0 }\n";
    for source in [
        format!("{body}}}\n{directive}"),
        format!("{body}  {directive}}}\n"),
    ] {
        let mut module = parse_module(&source).expect("parse");
        assert_eq!(module.use_list_orders.len(), 1, "{source}");
        assert_eq!(
            module.bitcode_use_list_record(&module.use_list_orders[0]),
            Some(vec![1, 0]),
            "{source}"
        );
        let bytes = write_bitcode(&mut module).expect("write");
        let read = read_bitcode(&bytes).expect("read");
        assert_eq!(read.use_list_orders.len(), 1, "{source}");
    }
}

#[test]
fn a_repeated_constant_expression_uses_its_operands_once() {
    // @g has two uses: the uniqued expression and the last store.
    let source = "@g = global i32 0\n\
                  define void @f() {\n  store i32 1, ptr getelementptr (i8, ptr @g, i64 1)\n\
                  store i32 2, ptr getelementptr (i8, ptr @g, i64 1)\n  store i32 3, ptr @g\n\
                  ret void\n}\nuselistorder ptr @g, { 1, 0 }\n";
    let module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    // Ranks in creation order: the expression's use, then the store's.
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1]);
}

#[test]
fn uselistorder_on_constant_data_aggregate_is_ignored() {
    // [2 x i32] of integers is a ConstantDataArray, which has no use list.
    let source = "define void @f() {\n  store [2 x i32] [i32 1, i32 2], ptr null\n\
                  store [2 x i32] [i32 1, i32 2], ptr null\n  ret void\n}\n\
                  uselistorder [2 x i32] [i32 1, i32 2], { 1, 0 }\n";
    let module = parse_module(source).expect("parse");
    assert!(module.use_list_orders.is_empty());
}

#[test]
fn a_cast_that_folds_away_makes_no_use() {
    // `bitcast ptr to ptr` folds to the expression it casts: LLParser builds
    // no cast, so the expression has two uses, the two initializers, and
    // the directive gives the order the reader builds (no record).
    let source = "@g = global i32 0\n\
                  @x = global ptr bitcast (ptr getelementptr (i8, ptr @g, i64 1) to ptr)\n\
                  @y = global ptr getelementptr (i8, ptr @g, i64 1)\n\
                  uselistorder ptr getelementptr (i8, ptr @g, i64 1), { 1, 0 }\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert!(
        read.use_list_orders.is_empty(),
        "{:?}",
        read.use_list_orders
    );
}

#[test]
fn use_lists_include_uses_from_constant_expressions() {
    // Records match C++ llvm-as for uses made by expressions and aggregates
    // in global initializers and in function bodies, including a value
    // whose only body use is inside an expression.
    let cases = [
        (
            "@g = global i32 0\n@p = global ptr getelementptr (i8, ptr @g, i64 1)\n\
             define ptr @f() {\n  store i32 1, ptr @g\n\
             ret ptr getelementptr (i8, ptr @g, i64 2)\n}\n\
             uselistorder ptr @g, { 1, 2, 0 }\n",
            vec![1, 2, 0],
        ),
        (
            "@g = global i32 0\n\
             define void @f() {\n  store i32 1, ptr getelementptr (i8, ptr @g, i64 1)\n\
             store i32 2, ptr getelementptr (i8, ptr @g, i64 1)\n  store i32 3, ptr @g\n\
             ret void\n}\nuselistorder ptr @g, { 1, 0 }\n",
            vec![1, 0],
        ),
        (
            "@g = global i32 0\n@p = global ptr @g\n\
             define ptr @f() {\n  ret ptr getelementptr (i8, ptr @g, i64 2)\n}\n\
             uselistorder ptr @g, { 1, 0 }\n",
            vec![1, 0],
        ),
        (
            "@g = global i32 0\n@arr = global [2 x ptr] [ptr @g, ptr @g]\n\
             define void @f() {\n  store [2 x ptr] [ptr @g, ptr @g], ptr null\n\
             store [2 x ptr] [ptr @g, ptr null], ptr null\n  ret void\n}\n\
             uselistorder ptr @g, { 1, 2, 0 }\n",
            vec![1, 2, 0],
        ),
    ];
    for (source, record) in cases {
        let mut module = parse_module(source).expect("parse");
        assert_eq!(
            module.bitcode_use_list_record(&module.use_list_orders[0]),
            Some(record),
            "{source}"
        );
        let bytes = write_bitcode(&mut module).expect("write");
        let read = read_bitcode(&bytes).expect("read");
        assert_eq!(read.use_list_orders.len(), 1, "{source}");
        // The record is read back into the directive that was written.
        assert_eq!(
            read.use_list_orders[0].indices, module.use_list_orders[0].indices,
            "{source}"
        );
    }
}

#[test]
fn basic_type_null_and_zero_size_stay_distinct() {
    let mut module = parse_module(
        r#"
!0 = !DIBasicType()
!1 = !DIBasicType(size: 0)
!named = !{!0, !1}
"#,
    )
    .expect("parse");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    let after = print_module(&read);
    assert_eq!(before, after);
    assert!(
        after.contains("!named = !{!0, !1}"),
        "null and explicit zero size must keep separate identities:\n{after}"
    );
}

#[test]
fn fixed_point_and_subrange_types_survive_bitcode() {
    let source = r#"
!0 = !DIFixedPointType(name: "fp", size: 32, align: 32, encoding: DW_ATE_signed_fixed, kind: Rational, numerator: 1234, denominator: 5678)
!1 = !DISubrangeType(name: "sr", size: 32, align: 32, baseType: !3, lowerBound: i64 -7, upperBound: i64 23)
!2 = !DIGenericSubrange(lowerBound: -20, upperBound: 0, stride: 4)
!3 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!named = !{!0, !1, !2, !3}
"#;
    let mut module = parse_module(source).expect("parse new debug types");
    verify_module(&module).expect("verify new debug types");
    let before = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write new debug types");
    let read = read_bitcode(&bytes).expect("read new debug types");
    verify_module(&read).expect("verify new debug types after bitcode");
    assert_eq!(before, print_module(&read));
}

#[test]
fn dangling_strictfp_call_upgrades_to_nobuiltin() {
    let source = r#"
declare void @callee()

define void @caller() {
  call void @callee() strictfp
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse strictfp call");
    let bytes = write_bitcode(&mut module).expect("write strictfp bitcode");
    let read = read_bitcode(&bytes).expect("read strictfp bitcode");
    let text = print_module(&read);
    assert!(
        text.contains("call void @callee() #0"),
        "dangling strictfp call was not upgraded:\n{text}"
    );
    assert!(
        text.contains("attributes #0 = { nobuiltin }"),
        "nobuiltin attribute group missing:\n{text}"
    );
}

#[test]
fn roundtrips_function_partition_prefalign_and_phi_fastmath() {
    let source = r#"
declare cc124 void @f(i1)

define void @g() partition "part" prefalign(8) {
entry:
  br label %next

next:
  %p = phi fast float [ 1.000000e+00, %entry ], [ 2.000000e+00, %next ]
  br label %next
}
"#;
    let mut module = parse_module(source).expect("parse partition and phi fastmath");
    verify_module(&module).expect("verify partition and phi fastmath");
    let bytes = write_bitcode(&mut module).expect("write partition and phi fastmath");
    let read = read_bitcode(&bytes).expect("read partition and phi fastmath");
    verify_module(&read).expect("verify partition and phi fastmath after bitcode");
    let text = print_module(&read);
    assert!(
        text.contains("declare amdgpu_gfx_whole_wave void @f(i1)"),
        "calling convention 124 did not print by name:\n{text}"
    );
    assert!(
        text.contains("define void @g() partition \"part\" prefalign(8)"),
        "function partition or preferred alignment was lost:\n{text}"
    );
    assert!(
        text.contains("phi fast float"),
        "phi fast-math flags were lost:\n{text}"
    );
}

#[test]
fn named_struct_return_intrinsic_upgrades_to_literal_struct() {
    let source = r#"
%struct.S = type { <8 x i8>, <8 x i8> }

declare %struct.S @llvm.aarch64.neon.ld2.v8i8.p0(ptr)

define %struct.S @f(ptr %A) {
  %v = call %struct.S @llvm.aarch64.neon.ld2.v8i8.p0(ptr %A)
  ret %struct.S %v
}
"#;
    let mut module = parse_module(source).expect("parse named struct return");
    let bytes = write_bitcode(&mut module).expect("write named struct return");
    let read = read_bitcode(&bytes).expect("read named struct return");
    verify_module(&read).expect("verify upgraded named struct return");
    let text = print_module(&read);
    assert!(
        text.contains("call { <8 x i8>, <8 x i8> } @llvm.aarch64.neon.ld2.v8i8.p0(ptr %A)"),
        "call return type was not upgraded:\n{text}"
    );
    assert!(
        text.contains("extractvalue { <8 x i8>, <8 x i8> }"),
        "struct field extraction missing:\n{text}"
    );
    assert!(
        text.contains("insertvalue %struct.S poison"),
        "struct reconstruction missing:\n{text}"
    );
    assert!(
        !text.contains("call %struct.S @llvm."),
        "named struct return survived:\n{text}"
    );
}

/// Parses `source` and makes each constant `sub` an `or`, which bitcode of an
/// older LLVM can have and text cannot.
fn parse_with_removed_exprs(source: &str) -> Module {
    let mut module = parse_module(source).expect(source);
    let ids: Vec<_> = module.constants.iter().map(|(id, _)| id).collect();
    for id in ids {
        if let ConstKind::Expr(ConstExpr::Binary { op, .. }) = &mut module.constants[id].kind {
            *op = BinOp::Or;
        }
    }
    module
}

#[test]
fn expands_a_wide_phi_of_removed_const_exprs_in_linear_time() {
    // One edge block and one instruction per incoming value (`sub x, 0`
    // would fold, so the operands start at 1). Naming each
    // by trying every suffix against every block and local was cubic: 4,000
    // incoming values took 58 s in a release build.
    const N: usize = 3_000;
    let mut source = String::from("@foo = global i32 0\n\ndefine i32 @test(i32 %arg) {\nentry:\n");
    source.push_str("  switch i32 %arg, label %cont [");
    for k in 0..N {
        source.push_str(&format!(" i32 {k}, label %p{k}"));
    }
    source.push_str(" ]\n");
    for k in 0..N {
        source.push_str(&format!("p{k}:\n  br label %cont\n"));
    }
    source.push_str("cont:\n  %res = phi i32 [ 0, %entry ]");
    for k in 0..N {
        source.push_str(&format!(
            ", [ sub (i32 ptrtoint (ptr @foo to i32), i32 {}), %p{k} ]",
            k + 1
        ));
    }
    source.push_str("\n  ret i32 %res\n}\n");
    let mut module = parse_with_removed_exprs(&source);
    let bytes = write_bitcode(&mut module).expect("write wide phi");
    let read = read_bitcode(&bytes).expect("read wide phi");
    verify_module(&read).expect("verify wide phi");
    let text = print_module(&read);
    // Blocks and instructions take their numbers in turn, as in C++.
    for k in 0..N {
        let (block, value) = match k {
            0 => ("phi.constexpr:".to_string(), "%constexpr =".to_string()),
            _ => (
                format!("phi.constexpr{}:", 2 * k - 1),
                format!("%constexpr{} =", 2 * k),
            ),
        };
        let start = text.find(&format!("\n{block}")).expect(&block);
        let next = text[start + 1..].lines().nth(1).expect(&block);
        assert!(next.trim_start().starts_with(&value), "{block} {next}");
    }
}

#[test]
fn expands_unsupported_phi_const_expr_through_edge_block() {
    // `%entry` and `%nonconst` each have two parallel edges to `%cont`.
    // LLVM only collapses duplicate incoming entries for an edge that is
    // redirected through a constexpr block; unsplit predecessors keep both.
    let source = r#"
@foo = global i32 0

define i32 @test(i32 %arg) {
entry:
  switch i32 %arg, label %cont [
    i32 1, label %cont
    i32 2, label %nonconst
  ]

nonconst:
  %cmp = icmp ne i32 %arg, 2
  br i1 %cmp, label %cont, label %cont

cont:
  %res = phi i32 [ sub (i32 ptrtoint (ptr @foo to i32), i32 5), %entry ], [ sub (i32 ptrtoint (ptr @foo to i32), i32 5), %entry ], [ 1, %nonconst ], [ 1, %nonconst ]
  %other = phi i32 [ 7, %entry ], [ 7, %entry ], [ 8, %nonconst ], [ 8, %nonconst ]
  %sum = add i32 %res, %other
  ret i32 %sum
}
"#;
    let mut module = parse_with_removed_exprs(source);
    let bytes = write_bitcode(&mut module).expect("write phi constexpr");
    let read = read_bitcode(&bytes).expect("read phi constexpr");
    verify_module(&read).expect("verify expanded phi constexpr");
    let text = print_module(&read);
    assert!(
        text.contains("phi.constexpr:"),
        "edge block missing:\n{text}"
    );
    assert!(
        text.contains("%constexpr = or i32 ptrtoint (ptr @foo to i32), 5"),
        "constant expression was not expanded:\n{text}"
    );
    assert!(
        text.contains("switch i32 %arg, label %phi.constexpr"),
        "switch successor was not redirected:\n{text}"
    );
    assert!(
        !text.contains("phi i32 [ or ("),
        "constant expression survived in phi:\n{text}"
    );
    assert!(
        text.contains("%other = phi i32 [ 7, %phi.constexpr ], [ 8, %nonconst ], [ 8, %nonconst ]"),
        "untouched phi still names the old predecessor:\n{text}"
    );
}

#[test]
fn a_repeated_phi_predecessor_takes_its_first_value() {
    // `llvm-as -disable-verify` writes each incoming pair as it is, so the
    // two edges from `%entry` can carry different values. As C++, the
    // reader gives every edge the first value, whether or not the module
    // holds a constant expression to expand (the expansion used to be the
    // only place that did it). The second module expands a GEP over a
    // scalable vector in `@h`, as Bitcode/constexpr-scalable-vector-gep.ll:
    // text cannot have one, so the test makes it of another.
    let scalable_gep = "define ptr @h() {\n  ret ptr getelementptr (i16, ptr @g, i64 1)\n}\n";
    for extra in ["", scalable_gep] {
        let source = format!(
            r#"
@g = global i32 0

define i32 @test(i32 %arg) {{
entry:
  switch i32 %arg, label %cont [
    i32 1, label %cont
    i32 2, label %other
  ]

other:
  br label %cont

cont:
  %p = phi i32 [ 10, %entry ], [ 20, %entry ], [ 30, %other ]
  %q = phi i32 [ %arg, %other ], [ 1, %entry ], [ %arg, %entry ]
  %r = add i32 %p, %q
  ret i32 %r
}}
{extra}"#
        );
        let mut module = parse_module(&source).expect("parse conflicting phi");
        let i8 = module.types.int(8);
        let scalable = module.types.vector(i8, 1, true);
        for constant in module.constants.values_mut() {
            if let ConstKind::Expr(ConstExpr::Gep(gep)) = &mut constant.kind {
                gep.source_ty = scalable;
            }
        }
        assert!(verify_module(&module).is_err(), "the source is invalid");
        let bytes = write_bitcode(&mut module).expect("write conflicting phi");
        let read = read_bitcode(&bytes).expect("read conflicting phi");
        verify_module(&read).expect("verify the phi read back");
        let text = print_module(&read);
        assert!(
            text.contains("%p = phi i32 [ 10, %entry ], [ 10, %entry ], [ 30, %other ]"),
            "the second edge kept its own value:\n{text}"
        );
        assert!(
            text.contains("%q = phi i32 [ %arg, %other ], [ 1, %entry ], [ 1, %entry ]"),
            "the second edge kept its own value:\n{text}"
        );
        assert_eq!(
            text.contains("= getelementptr <vscale x 1 x i8>, ptr @g, i64 1"),
            !extra.is_empty(),
            "{text}"
        );
    }
}

#[test]
fn a_repeated_phi_predecessor_does_not_resolve_its_own_value() {
    // From `rn_typed_bitcode.py`: the repeat names value 1003, which no
    // record defines. C++ reads only the first entry's value, so it reads
    // this module; the reader rejected the repeat's value as out of range.
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/typed_pointer_phi_repeat_unresolved.bc");
    let bytes = fs::read(path).expect("fixture");
    let read = read_bitcode(&bytes).expect("read the repeated phi predecessor");
    verify_module(&read).expect("verify the phi read back");
    let text = print_module(&read);
    assert!(
        text.contains("%3 = phi i32 [ 10, %1 ], [ 10, %1 ]"),
        "{text}"
    );
}

#[test]
fn expands_unsupported_phi_const_expr_when_plain_phi_comes_first() {
    let source = r#"
@foo = global i32 0

define i32 @test(i32 %arg) {
entry:
  switch i32 %arg, label %cont [
    i32 1, label %cont
    i32 2, label %nonconst
  ]

nonconst:
  %cmp = icmp ne i32 %arg, 2
  br i1 %cmp, label %cont, label %cont

cont:
  %other = phi i32 [ 7, %entry ], [ 7, %entry ], [ 8, %nonconst ], [ 8, %nonconst ]
  %res = phi i32 [ sub (i32 ptrtoint (ptr @foo to i32), i32 5), %entry ], [ sub (i32 ptrtoint (ptr @foo to i32), i32 5), %entry ], [ 1, %nonconst ], [ 1, %nonconst ]
  %sum = add i32 %res, %other
  ret i32 %sum
}
"#;
    let mut module = parse_with_removed_exprs(source);
    let bytes = write_bitcode(&mut module).expect("write phi constexpr");
    let read = read_bitcode(&bytes).expect("read phi constexpr");
    verify_module(&read).expect("verify expanded phi constexpr");
    let text = print_module(&read);
    assert!(
        text.contains("%other = phi i32 [ 7, %phi.constexpr ], [ 8, %nonconst ], [ 8, %nonconst ]"),
        "plain phi was not deduplicated after its edge split:\n{text}"
    );
    assert!(
        !text.contains("%other = phi i32 [ 7, %phi.constexpr ], [ 7, %phi.constexpr ]"),
        "duplicate edge survived the split:\n{text}"
    );
}

#[test]
fn upgrades_amdgpu_unsafe_fp_atomics_attribute() {
    let source = r#"
define void @f(ptr %p, float %v) "amdgpu-unsafe-fp-atomics"="true" {
  %x = atomicrmw fadd ptr %p, float %v seq_cst, align 4
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse amdgpu attr");
    let bytes = write_bitcode(&mut module).expect("write amdgpu attr");
    let read = read_bitcode(&bytes).expect("read amdgpu attr");
    verify_module(&read).expect("verify amdgpu upgrade");
    let text = print_module(&read);
    assert!(
        text.contains("!amdgpu.no.fine.grained.host.memory !0"),
        "host-memory metadata missing:\n{text}"
    );
    assert!(
        text.contains("!amdgpu.no.remote.memory.access !0"),
        "remote-memory metadata missing:\n{text}"
    );
    assert!(
        text.contains("!amdgpu.ignore.denormal.mode !0"),
        "denormal metadata missing:\n{text}"
    );
    assert!(
        text.contains("!0 = !{}"),
        "empty metadata node missing:\n{text}"
    );
    assert!(
        !text.contains("amdgpu-unsafe-fp-atomics"),
        "legacy attribute survived:\n{text}"
    );
}

#[test]
fn shared_amdgpu_attribute_rewrites_every_function() {
    let source = r#"
define void @f(ptr %p, float %v) "amdgpu-unsafe-fp-atomics"="true" {
  %x = atomicrmw fadd ptr %p, float %v seq_cst, align 4
  ret void
}
define void @g(ptr %p, float %v) "amdgpu-unsafe-fp-atomics"="true" {
  %x = atomicrmw fadd ptr %p, float %v seq_cst, align 4
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse shared amdgpu attr");
    let bytes = write_bitcode(&mut module).expect("write shared amdgpu attr");
    let read = read_bitcode(&bytes).expect("read shared amdgpu attr");
    verify_module(&read).expect("verify shared amdgpu upgrade");
    let text = print_module(&read);
    assert_eq!(
        text.matches("!amdgpu.no.fine.grained.host.memory").count(),
        2,
        "both functions need the metadata:\n{text}"
    );
    assert_eq!(
        text.matches("!amdgpu.ignore.denormal.mode").count(),
        2,
        "both functions need the metadata:\n{text}"
    );
    assert!(!text.contains("amdgpu-unsafe-fp-atomics"), "{text}");
}

#[test]
fn upgrades_denormal_fp_math_attributes() {
    let source = r#"
define void @f() "denormal-fp-math"="preserve-sign" {
  ret void
}

define void @g() "denormal-fp-math"="foo,ieee" {
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse denormal attr");
    let bytes = write_bitcode(&mut module).expect("write denormal attr");
    let read = read_bitcode(&bytes).expect("read denormal attr");
    verify_module(&read).expect("verify denormal upgrade");
    let text = print_module(&read);
    assert!(
        text.contains("denormal_fpenv(preservesign)"),
        "denormal enum attribute missing:\n{text}"
    );
    assert!(
        text.contains("\"denormal-fp-math\"=\"foo,ieee\""),
        "invalid legacy attribute should be retained:\n{text}"
    );
}

#[test]
fn leaves_overloaded_struct_return_intrinsics_unchanged() {
    let source = r#"
%ty = type { i32 }

define %ty @test(%ty %arg) {
  %copy = call %ty @llvm.ssa.copy.s_tys(%ty %arg)
  ret %ty %copy
}

define %ty @test_not_real_intrinsic() {
  %ret = call %ty @llvm.dummy()
  ret %ty %ret
}

declare %ty @llvm.dummy()
declare %ty @llvm.ssa.copy.s_tys(%ty)
"#;
    let mut module = parse_module(source).expect("parse overloaded struct return");
    let bytes = write_bitcode(&mut module).expect("write overloaded struct return");
    let read = read_bitcode(&bytes).expect("read overloaded struct return");
    let text = print_module(&read);
    assert!(
        text.contains("call %ty @llvm.ssa.copy.s_tys(%ty %arg)"),
        "ssa.copy was incorrectly upgraded:\n{text}"
    );
    assert!(
        text.contains("call %ty @llvm.dummy()"),
        "unknown intrinsic was incorrectly upgraded:\n{text}"
    );
    assert!(
        !text.contains("extractvalue { i32 }"),
        "literal struct expansion leaked into overloaded intrinsic:\n{text}"
    );
}

#[test]
fn metadata_attachment_to_first_node_survives_bitcode() {
    let source = r#"
define void @f() {
  %a = alloca i32, !foo !0
  ret void
}

!0 = !{}
"#;
    let mut module = parse_module(source).expect("parse first-node attachment");
    let bytes = write_bitcode(&mut module).expect("write first-node attachment");
    let read = read_bitcode(&bytes).expect("read first-node attachment");
    let text = print_module(&read);
    assert!(
        text.contains(", !foo !0"),
        "attachment to metadata node 0 was dropped:\n{text}"
    );
}

#[test]
fn unknown_legacy_debug_calls_are_preserved() {
    let source = r#"
declare void @llvm.dbg.func.start(metadata)

define void @f() {
  call void @llvm.dbg.func.start(metadata !0)
  ret void
}

!0 = !{}
"#;
    let mut module = parse_module(source).expect("parse legacy debug call");
    let bytes = write_bitcode(&mut module).expect("write legacy debug call");
    let read = read_bitcode(&bytes).expect("read legacy debug call");
    let text = print_module(&read);
    assert!(
        text.contains("call void @llvm.dbg.func.start(metadata !0)"),
        "unknown legacy debug call was removed:\n{text}"
    );
}

#[test]
fn cfi_functions_metadata_gains_external_guid() {
    let source = r#"
!cfi.functions = !{!0}
!0 = !{!"external_addrtaken", i8 0, !1}
!1 = !{i64 0, !"typeid1"}
"#;
    let mut module = parse_module(source).expect("parse old cfi.functions");
    let bytes = write_bitcode(&mut module).expect("write old cfi.functions");
    let read = read_bitcode(&bytes).expect("read old cfi.functions");
    let text = print_module(&read);
    assert!(
        text.contains("i64 -1852568385965977066") && text.contains("external_addrtaken"),
        "cfi.functions GUID upgrade missing:\n{text}"
    );
}

#[test]
fn gep_local_index_keeps_integer_type() {
    let source = r#"
define ptr @f(ptr %p, i64 %i) {
  %g = getelementptr i64, ptr %p, i64 %i
  ret ptr %g
}
"#;
    let module = parse_module(source).expect("parse gep");
    let text = print_module(&module);
    assert!(
        text.contains("getelementptr i64, ptr %p, i64 %i"),
        "local GEP index lost its integer type:\n{text}"
    );
}

#[test]
fn roundtrips_combined_summary_bitcode() {
    let source = r#"
^0 = module: (path: "main.bc", hash: (1, 2, 3, 4, 5))
^1 = gv: (guid: 1, summaries: (function: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 1, dsoLocal: 1, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0), insts: 2)))
^2 = flags: 97
^3 = blockcount: 0
"#;
    let mut module = parse_module(source).expect("parse combined summary");
    let printed = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write combined summary");
    let read = read_bitcode(&bytes).expect("read combined summary");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn roundtrips_per_module_summary_bitcode() {
    let source = r#"
define void @main() {
entry:
  ret void
}
^0 = module: (path: "", hash: (0, 0, 0, 0, 0))
^1 = gv: (name: "main", summaries: (function: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 1, dsoLocal: 1, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0), insts: 1)))
^2 = flags: 8
^3 = blockcount: 0
"#;
    let mut module = parse_module(source).expect("parse per-module summary");
    let printed = print_module(&module);
    let bytes = write_bitcode(&mut module).expect("write per-module summary");
    let read = read_bitcode(&bytes).expect("read per-module summary");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn function_address_space_follows_data_layout_program_space() {
    let source = r#"
target datalayout = "e-p:64:64-P1"
define void @implicit() {
  ret void
}
define void @explicit_zero() addrspace(0) {
  ret void
}
"#;
    let mut module = parse_module(source).expect("program address space");
    let bytes = write_bitcode(&mut module).expect("write program address space");
    let read = read_bitcode(&bytes).expect("read program address space");
    let printed = print_module(&read);
    assert!(
        printed.contains("define void @implicit() addrspace(1)"),
        "{printed}"
    );
    assert!(
        printed.contains("define void @explicit_zero() addrspace(0)"),
        "{printed}"
    );
}

#[test]
fn repeated_metadata_attachments_follow_llvm_semantics() {
    let globals = r#"
@x = global i32 0, !foo !0, !foo !1
define void @f() !bar !0 !bar !1 {
  ret void
}
!0 = !{i32 1}
!1 = !{i32 2}
"#;
    let mut module = parse_module(globals).expect("repeated global attachments");
    let bytes = write_bitcode(&mut module).expect("write repeated global attachments");
    let read = read_bitcode(&bytes).expect("read repeated global attachments");
    let printed = print_module(&read);
    assert!(
        printed.contains("@x = global i32 0, !foo !0, !foo !1"),
        "{printed}"
    );
    assert!(
        printed.contains("define void @f() !bar !0 !bar !1"),
        "{printed}"
    );

    let instruction = r#"
define void @g() {
  ret void, !foo !0, !foo !1
}
!0 = !{i32 1}
!1 = !{i32 2}
"#;
    let mut module = parse_module(instruction).expect("repeated instruction attachments");
    let bytes = write_bitcode(&mut module).expect("write repeated instruction attachments");
    let read = read_bitcode(&bytes).expect("read repeated instruction attachments");
    let printed = print_module(&read);
    assert!(printed.contains("ret void, !foo !0"), "{printed}");
    assert!(printed.contains("!0 = !{i32 2}"), "{printed}");
    assert!(!printed.contains("!foo !1"), "{printed}");
}

#[test]
fn numbered_opaque_struct_roundtrips() {
    let source = "%0 = type opaque\n@g = external global %0\n";
    let mut module = parse_module(source).expect("numbered opaque struct");
    let bytes = write_bitcode(&mut module).expect("write numbered opaque struct");
    let read = read_bitcode(&bytes).expect("read numbered opaque struct");
    let printed = print_module(&read);
    assert!(printed.contains("%0 = type opaque"), "{printed}");
    assert!(printed.contains("@g = external global %0"), "{printed}");
    let mut reparsed = parse_module(&printed).expect("reparse numbered opaque struct");
    let rewritten = write_bitcode(&mut reparsed).expect("rewrite numbered opaque struct");
    let again = read_bitcode(&rewritten).expect("reread numbered opaque struct");
    assert_eq!(printed, print_module(&again));
}

#[test]
fn module_asm_preserves_non_utf8_bytes() {
    let source = "module asm \"\\FF\\FE\"\n";
    let mut module = parse_module(source).expect("non-utf8 module asm");
    let bytes = write_bitcode(&mut module).expect("write module asm");
    let read = read_bitcode(&bytes).expect("read module asm");
    let printed = print_module(&read);
    assert!(printed.contains("\"\\FF\\FE\""), "{printed}");
}

#[test]
fn keeps_empty_struct_used_only_by_alloca() {
    let source = r#"
%S = type {}
define void @f() {
  %p = alloca %S
  ret void
}
"#;
    let mut module = parse_module(source).expect("empty struct alloca");
    let bytes = write_bitcode(&mut module).expect("write empty struct alloca");
    let read = read_bitcode(&bytes).expect("read empty struct alloca");
    let printed = print_module(&read);
    assert!(printed.contains("%S = type {}"), "{printed}");
    assert!(printed.contains("alloca %S"), "{printed}");
}

#[test]
fn modern_tuple_strings_are_not_legacy_type_refs() {
    let source = r#"
%S = type { i32 }
!0 = !DICompositeType(tag: DW_TAG_structure_type, name: "S", identifier: "S")
!1 = !{!"S"}
!named = !{!0, !1}
"#;
    let mut module = parse_module(source).expect("modern tuple string");
    let bytes = write_bitcode(&mut module).expect("write tuple string");
    let read = read_bitcode(&bytes).expect("read tuple string");
    let printed = print_module(&read);
    assert!(printed.contains("!1 = !{!\"S\"}"), "{printed}");
}

#[test]
fn per_module_alias_summaries_follow_their_aliasee() {
    let source = r#"
@g = global i8 0
@a = alias i8, ptr @g
define void @f() {
  ret void
}
^0 = module: (path: "x.o", hash: (0, 0, 0, 0, 0))
^1 = gv: (name: "a", summaries: (alias: (module: ^0, flags: (linkage: private, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0), aliasee: ^3)))
^2 = gv: (name: "f", summaries: (function: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0), insts: 1)))
^3 = gv: (name: "g", summaries: (variable: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0), varFlags: (readonly: 0))))
^4 = flags: 8
^5 = blockcount: 0
"#;
    let mut module = parse_module(source).expect("parse per-module alias summary");
    let bytes = write_bitcode(&mut module).expect("write per-module alias summary");
    let read = read_bitcode(&bytes).expect("read per-module alias summary");
    let printed = print_module(&read);
    assert!(printed.contains("aliasee: ^"), "{printed}");
}

#[test]
fn per_module_ref_kinds_group_by_kind() {
    use llvm_rust_ir::summary::{RefKind, SummaryKind};

    let source = r#"
@a = global i8 0
@b = global i8 0
@c = global i8 0
define void @f() {
  ret void
}
^0 = module: (path: "x.o", hash: (0, 0, 0, 0, 0))
^1 = gv: (name: "f", summaries: (function: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0), insts: 1, refs: (writeonly ^4, readonly ^3, ^2))))
^2 = gv: (name: "a", summaries: (variable: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0), varFlags: (readonly: 0))))
^3 = gv: (name: "b", summaries: (variable: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0), varFlags: (readonly: 0))))
^4 = gv: (name: "c", summaries: (variable: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0), varFlags: (readonly: 0))))
^5 = flags: 8
^6 = blockcount: 0
"#;
    let mut module = parse_module(source).expect("parse per-module refs");
    let expected: Vec<(u64, RefKind)> = module
        .summary
        .as_ref()
        .expect("summary")
        .entries
        .iter()
        .flat_map(|entry| entry.summaries.iter())
        .find_map(|value| match &value.kind {
            SummaryKind::Function { .. } => Some(
                value
                    .refs
                    .iter()
                    .map(|reference| (reference.guid, reference.kind))
                    .collect(),
            ),
            _ => None,
        })
        .expect("function summary refs");
    let bytes = write_bitcode(&mut module).expect("write per-module refs");
    let read = read_bitcode(&bytes).expect("read per-module refs");
    let actual: Vec<(u64, RefKind)> = read
        .summary
        .as_ref()
        .expect("summary")
        .entries
        .iter()
        .flat_map(|entry| entry.summaries.iter())
        .find_map(|value| match &value.kind {
            SummaryKind::Function { .. } => Some(
                value
                    .refs
                    .iter()
                    .map(|reference| (reference.guid, reference.kind))
                    .collect(),
            ),
            _ => None,
        })
        .expect("function summary refs");
    assert_eq!(expected, actual);
}

#[test]
fn ptrauth_constant_roundtrips_bitcode() {
    let source = r#"
@var = global i32 0
@deact = global ptr null
@auth = global ptr ptrauth (ptr @var, i32 0)
@auth4 = global ptr ptrauth (ptr @var, i32 0, i64 0, ptr @deact)
@auth5 = global ptr ptrauth (ptr @var, i32 0, i64 0, ptr null, ptr @deact)
"#;
    let mut module = parse_module(source).expect("parse ptrauth");
    let bytes = write_bitcode(&mut module).expect("write ptrauth");
    let read = read_bitcode(&bytes).expect("read ptrauth");
    let printed = print_module(&read);
    assert!(printed.contains("ptrauth (ptr @var, i32 0"), "{printed}");
    assert!(
        printed.contains("ptrauth (ptr @var, i32 0, i64 0, ptr @deact)"),
        "{printed}"
    );
    assert!(
        printed.contains("ptrauth (ptr @var, i32 0, i64 0, ptr null, ptr @deact)"),
        "{printed}"
    );
}

#[test]
fn flagged_constant_expression_keeps_its_flags() {
    let source = r#"
@g = global i8 add nsw (i8 ptrtoint (ptr @g to i8), i8 1)
"#;
    let mut module = parse_module(source).expect("parse flagged constexpr");
    let bytes = write_bitcode(&mut module).expect("write flagged constexpr");
    let read = read_bitcode(&bytes).expect("read flagged constexpr");
    verify_module(&read).expect("verify flagged constexpr");
    let printed = print_module(&read);
    assert!(
        printed.contains("@g = global i8 add nsw (i8 ptrtoint (ptr @g to i8), i8 1)"),
        "{printed}"
    );
}

#[test]
fn truncated_bitcode_errors_without_panicking() {
    let source = r#"
@a = global i8 0
define i32 @f(ptr %p) {
  %v = atomicrmw add ptr %p, i32 1 monotonic, align 4
  ret i32 %v
}
^0 = module: (path: "x.o", hash: (0, 0, 0, 0, 0))
^1 = gv: (name: "f", summaries: (function: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0), insts: 2)))
^2 = gv: (name: "a", summaries: (variable: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0), varFlags: (readonly: 0))))
^3 = flags: 8
^4 = blockcount: 0
"#;
    let mut module = parse_module(source).expect("parse truncation corpus");
    let bytes = write_bitcode(&mut module).expect("write truncation corpus");
    for length in 0..bytes.len() {
        let result = std::panic::catch_unwind(|| read_bitcode(&bytes[..length]));
        assert!(
            result.is_ok(),
            "panicked on truncated bitcode of {length} bytes"
        );
    }
}

#[test]
fn objc_property_accessors_keep_bitcode_order() {
    let source = r#"
!0 = distinct !{}
!1 = !DIFile(filename: "path/to/file", directory: "/path/to/dir")
!2 = !DICompositeType(tag: DW_TAG_structure_type, name: "Object")
!3 = !DIObjCProperty(name: "foo", file: !1, line: 7, setter: "setFoo", getter: "getFoo", attributes: 7, type: !2)
!named = !{!0, !1, !2, !3}
"#;
    let mut module = parse_module(source).expect("objc property");
    let bytes = write_bitcode(&mut module).expect("write objc property");
    let read = read_bitcode(&bytes).expect("read objc property");
    let printed = print_module(&read);
    assert!(
        printed.contains("setter: \"setFoo\", getter: \"getFoo\""),
        "{printed}"
    );
}

#[test]
fn call_metadata_arguments_stay_numbered_across_bitcode() {
    let source = r#"declare void @g(metadata)
define void @f() {
entry:
  call void @g(metadata !{i32 1, i32 2})
  ret void
}
"#;
    let mut module = parse_module(source).expect("parse call metadata argument");
    let printed = print_module(&module);
    assert!(printed.contains("metadata !0"), "{printed}");
    let bytes = write_bitcode(&mut module).expect("write call metadata argument");
    let read = read_bitcode(&bytes).expect("read call metadata argument");
    assert_eq!(printed, print_module(&read));
}

#[test]
fn debug_global_definition_type_survives_bitcode() {
    let typed = r#"@g = global i32 0, !dbg !0
!llvm.module.flags = !{!1}
!0 = !DIGlobalVariableExpression(var: !2, expr: !DIExpression())
!2 = !DIGlobalVariable(name: "g", scope: null, type: !3, isDefinition: true)
!3 = !DIBasicType(name: "i32", size: 32, encoding: DW_ATE_signed)
!1 = !{i32 2, !"Debug Info Version", i32 3}
"#;
    let mut module = parse_module(typed).expect("parse typed global");
    let bytes = write_bitcode(&mut module).expect("write typed global");
    let read = read_bitcode(&bytes).expect("read typed global");
    let printed = print_module(&read);
    assert!(printed.contains("!dbg !"), "{printed}");
    assert!(printed.contains("type: !"), "{printed}");

    let typeless = r#"@g = global i32 0, !dbg !0
!llvm.module.flags = !{!1}
!0 = !DIGlobalVariableExpression(var: !2, expr: !DIExpression())
!2 = !DIGlobalVariable(name: "g", scope: null, isDefinition: true)
!1 = !{i32 2, !"Debug Info Version", i32 3}
"#;
    let mut module = parse_module(typeless).expect("parse typeless global");
    let bytes = write_bitcode(&mut module).expect("write typeless global");
    let read = read_bitcode(&bytes).expect("read typeless global");
    assert!(!print_module(&read).contains("!dbg"));

    let no_version = r#"@g = global i32 0, !dbg !0
!0 = !DIGlobalVariableExpression(var: !2, expr: !DIExpression())
!2 = !DIGlobalVariable(name: "g", scope: null, type: !3, isDefinition: true)
!3 = !DIBasicType(name: "i32", size: 32, encoding: DW_ATE_signed)
"#;
    let mut module = parse_module(no_version).expect("parse unversioned global");
    let bytes = write_bitcode(&mut module).expect("write unversioned global");
    let read = read_bitcode(&bytes).expect("read unversioned global");
    assert!(!print_module(&read).contains("!dbg"));
}

#[test]
fn indirect_function_drops_debug_attachment() {
    let source = r#"define ptr @resolver() {
entry:
  ret ptr @f
}
@f = ifunc i32 (), ptr @resolver, !dbg !0
!llvm.module.flags = !{!1}
!0 = !DIGlobalVariableExpression(var: !2, expr: !DIExpression())
!2 = !DIGlobalVariable(name: "g", scope: null, type: !3, isDefinition: true)
!3 = !DIBasicType(name: "i32", size: 32, encoding: DW_ATE_signed)
!1 = !{i32 2, !"Debug Info Version", i32 3}
"#;
    let mut module = parse_module(source).expect("parse ifunc debug attachment");
    let bytes = write_bitcode(&mut module).expect("write ifunc debug attachment");
    let read = read_bitcode(&bytes).expect("read ifunc debug attachment");
    assert!(!print_module(&read).contains("!dbg"));
}

#[test]
fn call_attribute_groups_follow_emitted_function_order() {
    let source = r#"declare void @llvm.dbg.value(metadata, metadata, metadata) #0
declare void @g() #1
define void @f() {
entry:
  call void @g() #1
  ret void
}
attributes #0 = { nounwind }
attributes #1 = { noreturn }
"#;
    let mut module = parse_module(source).expect("parse attribute group order");
    let bytes = write_bitcode(&mut module).expect("write attribute group order");
    let read = read_bitcode(&bytes).expect("read attribute group order");
    let printed = print_module(&read);
    assert!(printed.contains("call void @g() #0"), "{printed}");
    assert!(
        printed.contains("attributes #0 = { noreturn }"),
        "{printed}"
    );
    assert!(!printed.contains("nounwind"), "{printed}");
}

#[test]
fn debug_cleanup_keeps_interposable_calls_line_only_globals_and_alias_scopes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
    for (name, needles) in [
        (
            "debug_linkonce_call.ll",
            vec![
                "define void @caller() !dbg",
                "define linkonce void @callee() !dbg",
            ],
        ),
        (
            "debug_global_line_no_file.ll",
            vec!["@g = global i32 0, !dbg", "line: 1"],
        ),
        (
            "alias_scope_call.ll",
            // The generic nodes become tuples when the domain is upgraded.
            vec![
                "metadata !0",
                "!{!\"scope\", !2}",
                "!{!\"domain\", i1 false}",
            ],
        ),
    ] {
        let source = fs::read_to_string(root.join(name)).expect("read fixture");
        let mut module = parse_module(&source).expect("parse fixture");
        let bytes = write_bitcode(&mut module).expect("write fixture");
        let read = read_bitcode(&bytes).expect("read fixture");
        let printed = print_module(&read);
        for needle in needles {
            assert!(
                printed.contains(needle),
                "{name}: missing {needle}\n{printed}"
            );
        }
    }
}

/// The bitcode reader upgrades alias-scope domains as C++ does for every
/// `!alias.scope` and `!noalias` attachment and scope declaration
/// (`MetadataLoader::upgradeAliasScopeList`).
#[test]
fn reads_cpp_alias_scope_domains_without_a_disjoint_flag() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/alias_scope_domains.bc");
    let bytes = fs::read(path).expect("read LLVM 18 alias scope fixture");
    let mut module = read_bitcode(&bytes).expect("read LLVM 18 alias scope fixture");
    verify_module(&module).expect("verify upgraded alias scopes");
    let printed = print_module(&module);
    for expected in [
        r#", i1 false, !"self-referential domain"}"#,
        r#" = !{!"named domain", i1 false}"#,
    ] {
        assert!(
            printed.lines().any(|line| line.ends_with(expected)),
            "{expected}\n{printed}"
        );
    }
    assert!(!printed.contains(r#"!{!"named domain"}"#), "{printed}");
    let written = write_bitcode(&mut module).expect("write upgraded alias scopes");
    let reread = read_bitcode(&written).expect("read upgraded alias scopes");
    assert_eq!(print_module(&reread), printed);
}

/// The upgraded domain `!{!"domain", i1 false}` is the one already in the
/// named metadata, as `MDNode::get` makes it in C++: the reader's own entry
/// for `i1 false` compares equal to the one the upgrade adds.
#[test]
fn upgraded_domain_reuses_an_equal_current_domain() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/alias_scope_domain_reuse.bc");
    let bytes = fs::read(path).expect("read LLVM 18 domain reuse fixture");
    let module = read_bitcode(&bytes).expect("read LLVM 18 domain reuse fixture");
    verify_module(&module).expect("verify upgraded domain");
    let printed = print_module(&module);
    assert_eq!(
        printed.matches(r#"!{!"domain", i1 false}"#).count(),
        1,
        "{printed}"
    );
    assert!(printed.contains("!named = !{!0}"), "{printed}");
    assert!(printed.contains(r#"!3 = !{!"scope", !0}"#), "{printed}");
}

/// A node that is both a scope in a list and, elsewhere, an old domain: C++
/// reads the list again for each instruction, so the list is unchanged until
/// the domain is upgraded and then names the upgrade. Rust remembers an
/// unchanged list only until one of its scopes is upgraded.
#[test]
fn unchanged_scope_list_sees_a_later_upgrade_of_its_scope() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/alias_scope_two_roles.bc");
    let bytes = fs::read(path).expect("read LLVM 18 two-role fixture");
    let module = read_bitcode(&bytes).expect("read LLVM 18 two-role fixture");
    let printed = print_module(&module);
    for expected in [
        "%a = load i8, ptr %p, align 1, !alias.scope !1\n",
        "%b = load i8, ptr %p, align 1, !alias.scope !4\n",
        "%c = load i8, ptr %p, align 1, !alias.scope !7\n",
        "!1 = !{!2}\n",
        "!6 = distinct !{!6, i1 false, !3}\n",
        "!7 = !{!6}\n",
    ] {
        assert!(printed.contains(expected), "{expected}{printed}");
    }
}

#[test]
fn reads_cpp_noipa_call_without_debug_location() {
    // `noipa` does not prevent inlining, so the call to a callee with a
    // subprogram needs a location: C++'s llvm-dis warns "ignoring invalid
    // debug info" and strips the module's debug info.
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/debug_noipa_call.bc");
    let bytes = fs::read(path).expect("read C++ noipa debug fixture");
    let module = read_bitcode(&bytes).expect("read C++ noipa debug fixture");
    verify_module(&module).expect("verify C++ noipa debug fixture");
    let printed = print_module(&module);
    assert!(
        !printed.contains("!DICompileUnit")
            && !printed.contains("!DISubprogram")
            && printed.contains("noipa"),
        "{printed}"
    );
}

#[test]
fn reads_cpp_entry_value_with_poison_location() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/debug_entry_value.bc");
    let bytes = fs::read(path).expect("read C++ entry-value debug fixture");
    let module = read_bitcode(&bytes).expect("read C++ entry-value debug fixture");
    verify_module(&module).expect("verify C++ entry-value debug fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("#dbg_value(i32 poison")
            && printed.contains("DW_OP_LLVM_entry_value")
            && printed.contains("!DICompileUnit"),
        "{printed}"
    );
}

#[test]
fn reads_cpp_semantic_interposition_call() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/debug_semantic_interposition.bc");
    let bytes = fs::read(path).expect("read C++ semantic-interposition fixture");
    let module = read_bitcode(&bytes).expect("read C++ semantic-interposition fixture");
    verify_module(&module).expect("verify C++ semantic-interposition fixture");
    let printed = print_module(&module);
    assert!(
        printed.contains("!\"SemanticInterposition\"")
            && printed.contains("!DICompileUnit")
            && printed.contains("!DISubprogram(name: \"callee\""),
        "{printed}"
    );
}

#[test]
fn constant_gep_source_type_is_in_type_table() {
    let source = r#"
@base = global i16 0
@p = global ptr getelementptr ({ i8, i8 }, ptr @base, i64 0, i32 1)
"#;
    let mut module = parse_module(source).expect("parse constant GEP");
    let bytes = write_bitcode(&mut module).expect("write constant GEP");
    let read = read_bitcode(&bytes).expect("read constant GEP");
    verify_module(&read).expect("verify constant GEP");
    let printed = print_module(&read);
    assert!(
        printed.contains("getelementptr ({ i8, i8 }, ptr @base, i64 0, i32 1)"),
        "{printed}"
    );
}

fn read_error(bytes: &[u8]) -> String {
    match read_bitcode(bytes) {
        Ok(module) => panic!("read:\n{}", print_module(&module)),
        Err(error) => error.to_string(),
    }
}

#[test]
fn the_stream_size_and_wrapper_are_checked_as_in_init_stream() {
    let mut module = parse_module("define void @f() {\n  ret void\n}\n").expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    let mut odd = bytes.clone();
    odd.push(0);
    assert!(read_error(&odd).contains("Invalid bitcode signature"));

    // Wrapper: magic, version, offset, size, CPU type, then the stream.
    let wrap = |offset: u32, size: u32| {
        let mut wrapped = vec![0xde, 0xc0, 0x17, 0x0b];
        for field in [0, offset, size, 0] {
            wrapped.extend(u32::to_le_bytes(field));
        }
        wrapped.extend(&bytes);
        wrapped
    };
    let size = u32::try_from(bytes.len()).expect("small module");
    read_bitcode(&wrap(20, size)).expect("a wrapped module reads");
    for (offset, size) in [(20, size + 4), (u32::MAX, 4)] {
        let error = read_error(&wrap(offset, size));
        assert!(error.contains("Invalid bitcode wrapper header"), "{error}");
    }
}

#[test]
fn a_function_that_declares_more_blocks_than_records_is_rejected() {
    // divergence D-0003: C++ prints an empty block, which llvm-as rejects, and
    // runs out of memory on a count near 2^32.
    let mut module =
        parse_module("define void @f() {\nentry:\n  ret void\n}\n").expect("parse blocks");
    let name = module.intern("f");
    let function = module.function_named(name).expect("function");
    module.functions[function].add_block(None);
    let bytes = write_bitcode(&mut module).expect("write an empty block");
    let error = read_error(&bytes);
    assert!(error.contains("Invalid declareblocks record"), "{error}");
}

#[test]
fn fuzz_regressions_are_rejected_with_their_diagnostics() {
    // Inputs from `cargo xtask fuzz disassemble`, named after the code that
    // panicked on them. A file can now be rejected before it reaches that
    // code; the message is what the reader reports today. divergence D-0003
    // covers the block count near 2^32.
    // vbr-chunk-width-zero.bc: C++ skips the malformed block and reads an
    // empty module; Rust parses it and rejects it (backlog).
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/regressions/disassemble");
    let expected = [
        // A section or GC index past its table: C++ gives the same message.
        ("alloca-alignment-overflow.bc", "Invalid ID"),
        (
            "declareblocks-count-near-2-pow-32.bc",
            "Invalid declareblocks record",
        ),
        // END_BLOCK after the module, with more than eight bytes left: C++
        // gives the same message.
        ("end-block-after-the-module.bc", "Malformed block"),
        // divergence D-0006: a type that refers to itself, or two that refer
        // to each other, behind a reference to a node no record defines.
        // Printing them recursed without end.
        (
            "metadata-self-referencing-type-behind-a-forward-ref.bc",
            "Invalid metadata: unresolved forward references at the end of the block",
        ),
        (
            "metadata-type-cycle-behind-a-forward-ref.bc",
            "Invalid metadata: unresolved forward references at the end of the block",
        ),
        // An old store of a forward value with no pointee type: C++ gives
        // the same message.
        ("never-resolved-value.bc", "Invalid store record"),
        // A section or GC index past its table, as above.
        ("old-store-forward-value-without-pointee.bc", "Invalid ID"),
        // divergence D-0006: C++ fails an assertion in lazy loading.
        (
            "phi-relative-id-overflow.bc",
            "Invalid metadata: unresolved forward references at the end of the block",
        ),
        ("short-alloca-record.bc", "Invalid alloca record"),
        ("short-binop-record.bc", "Invalid record"),
        ("short-br-record.bc", "Abbrev record with no operands"),
        ("short-call-record.bc", "Invalid record"),
        ("short-cast-record.bc", "Invalid record"),
        (
            "short-constant-record.bc",
            "Constant GEP record must have at least two elements",
        ),
        (
            "size-not-a-multiple-of-four.bc",
            "Invalid bitcode signature",
        ),
        // getBitcodeFileContents skips the module by its declared length
        // before it reads an abbreviation.
        (
            "vbr-chunk-width-too-wide.bc",
            "can't skip to bit 2464 from 96",
        ),
        ("vbr-chunk-width-zero.bc", "invalid abbreviation encoding"),
        ("vbr-shift-overflow.bc", "can't skip to bit 9440 from 96"),
        (
            "wrapper-size-past-the-end.bc",
            "Invalid bitcode wrapper header",
        ),
    ];
    let mut files: Vec<String> = fs::read_dir(&root)
        .expect("regressions")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.ends_with(".bc"))
        .collect();
    files.sort();
    let listed: Vec<&str> = expected.iter().map(|(name, _)| *name).collect();
    assert_eq!(files, listed, "every regression has an expected message");
    for (name, message) in expected {
        let bytes = fs::read(root.join(name)).expect("read regression");
        let error = read_error(&bytes);
        assert!(error.contains(message), "{name}: {error}");
    }
}

#[test]
fn function_attribute_sets_differing_only_in_order_share_one_group() {
    // C++ keeps attribute sets sorted and unique: `#0 #1` and `#1 #0` are
    // one set. Writing each order as its own group copied a long string
    // attribute once per function (4,000 functions of a 256 KiB group gave
    // 1.5 GB of bitcode, C++ 580 KB).
    let long = "x".repeat(4096);
    let mut source = format!("attributes #0 = {{ \"long\"=\"{long}\" }}\n");
    source.push_str("attributes #1 = { nounwind }\nattributes #2 = { \"a\" }\n");
    for (index, refs) in ["#0 #1 #2", "#2 #1 #0", "#1 #0 #2", "#0 #2 #1"]
        .iter()
        .enumerate()
    {
        source.push_str(&format!(
            "define void @f{index}() {refs} {{\n  ret void\n}}\n"
        ));
    }
    let mut module = parse_module(&source).expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    assert!(
        bytes.len() < 2 * long.len(),
        "the long attribute is written more than once: {} bytes",
        bytes.len()
    );
    let read = read_bitcode(&bytes).expect("read");
    let printed = print_module(&read);
    assert_eq!(printed.matches("\"long\"=").count(), 1, "{printed}");
    // The reader shares one list among the functions that use it.
    let lists: Vec<_> = read
        .functions
        .iter()
        .map(|(_, f)| f.attrs.clone())
        .collect();
    assert!(
        lists
            .windows(2)
            .all(|pair| std::sync::Arc::ptr_eq(&pair[0], &pair[1])),
        "each function has its own copy"
    );
}

#[test]
fn typed_pointer_records_take_the_element_type_of_their_own_pointer() {
    // Old records that take a value's type from a pointer (a load without a
    // type, the value of an atomic store) use that pointer's own type slot.
    // Here the pointer is a loaded `i32*` and the lowest pointer slot of the
    // type table an unrelated `i64*`: taking the element type from the
    // opaque pointer type read `i64`. In the `vector_gep` fixtures the
    // pointer is a lane of a GEP whose struct index is a vector (zero, equal
    // elements, an integer splat): every lane selects one field. The
    // `elementtype` of an indirect inline asm operand comes from the type of
    // its own call (`void (i32*, i8*)` or `void (i8*, i32*)`), not from the
    // lowest slot of their shared opaque type, and goes to the argument of
    // its constraint (in `=r,*m`, the first). The fixtures come from
    // `utils/rust-native/rn_typed_bitcode.py`; the `.ll` files are the C++
    // oracle's.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let body = |text: &str| {
        text.lines()
            .skip_while(|line| !line.starts_with("define"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    for name in [
        "typed_pointer_store",
        "typed_pointer_load",
        "typed_pointer_vector_gep_zero",
        "typed_pointer_vector_gep_data",
        "typed_pointer_vector_gep_splat",
        "typed_pointer_inline_asm_elementtype",
    ] {
        let bytes = fs::read(fixtures.join(format!("{name}.bc"))).expect("fixture");
        let expected = fs::read_to_string(fixtures.join(format!("{name}.ll"))).expect("C++ output");
        let read = read_bitcode(&bytes).expect("read");
        verify_module(&read).expect("verify");
        assert_eq!(body(&print_module(&read)), body(&expected), "{name}");
    }
}

#[test]
fn compile_units_that_share_lists_read_as_in_cxx() {
    // `upgradeCUSubprograms` gives the subprogram the last unit (it got the
    // first), and `upgradeCULocals` gives each unit a new list of imports and
    // the subprogram the import once per unit (the shared list was changed in
    // place). From `rn_typed_bitcode.py`; the `.ll` file is the C++ oracle's.
    compare_with_cxx_output("typed_pointer_shared_unit_lists");
}

#[test]
fn a_named_struct_is_found_before_its_record() {
    // `%a = type { void (%a*)* }`: only a struct right after the pointer to
    // it was found ("unsupported forward type index"). From
    // `rn_typed_bitcode.py`; the `.ll` file is the C++ oracle's.
    compare_with_cxx_output("typed_pointer_forward_struct_in_signature");
}

#[test]
fn removed_constant_expressions_are_expanded_in_order() {
    // The new blocks and instructions of a function take their numbers from one
    // counter, in the order of the instructions, the phis among them. From
    // `rn_typed_bitcode.py`; the `.ll` file is the C++ oracle's.
    compare_with_cxx_output("typed_pointer_removed_constexprs_in_order");
}

#[test]
fn constants_that_llvm_cannot_create_read_as_in_cxx() {
    // An operation that is no constant expression any more becomes
    // instructions in a function, with the vectors, arrays and structs that
    // hold it, and poison in metadata. A constant that holds itself and a
    // vector with too few elements are no errors while nothing uses them.
    // From `rn_typed_bitcode.py`; the `.ll` file is the C++ oracle's.
    compare_with_cxx_output("typed_pointer_old_constants");
}

#[test]
fn users_of_constants_that_llvm_cannot_create_read_as_in_cxx() {
    // The new instructions are in the order in which C++ reads the operands,
    // for `store` the pointer first. The edge to a phi is one of indirectbr,
    // catchret and cleanupret, too. A debug record has the last instruction
    // that was there when it was read, which can be a new one. From
    // `rn_typed_bitcode.py`; the `.ll` files are the C++ oracle's.
    for name in ["users", "edges", "names", "debug_value"] {
        compare_with_cxx_output(&format!("typed_pointer_old_constant_{name}"));
    }
}

#[test]
fn a_user_that_is_no_place_for_instructions_is_an_error() {
    for (name, expected) in [
        ("switch_case", "Invalid switch record"),
        ("landingpad", "Invalid landingpad record"),
        ("cleanuppad", "Invalid catchpad/cleanuppad record"),
        ("catchpad", "Invalid catchpad/cleanuppad record"),
    ] {
        let error = fixture_error(&format!("typed_pointer_unusable_constant_{name}"));
        assert_eq!(error, expected, "{name}");
    }
}

#[test]
fn a_used_constant_without_a_value_is_an_error() {
    // C++ runs out of memory or comes to llvm_unreachable: divergence D-0055.
    assert_eq!(
        fixture_error("typed_pointer_old_constant_cycle"),
        "cyclic constant reference"
    );
    let in_wrapper = "a constant expression has an operand that is an instruction now";
    for (wrapper, expected) in [
        ("no_cfi", in_wrapper),
        ("dso_local_equivalent", in_wrapper),
        ("ptrauth", in_wrapper),
        ("wrong_array", "Incorrect element in an aggregate constant"),
    ] {
        let error = fixture_error(&format!("typed_pointer_old_constant_in_{wrapper}"));
        assert_eq!(error, expected, "{wrapper}");
    }
}

#[test]
fn the_value_of_a_debug_record_is_computed_after_the_phis() {
    // C++ puts it before them, and its verifier aborts: divergence D-0057.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bytes = fs::read(fixtures.join("typed_pointer_old_constant_debug_value_and_phi.bc"));
    let read = read_bitcode(&bytes.expect("fixture")).expect("read");
    verify_module(&read).expect("the phi is the first instruction");
    let text = print_module(&read);
    let block = "  %2 = phi i32 [ 1, %0 ]\n  %constexpr = mul i32 1, 2\n  ret void\n";
    assert!(text.contains(block), "{text}");
}

#[test]
fn old_inline_assembly_reads_as_in_cxx() {
    // The three records without a function type. From `rn_typed_bitcode.py`;
    // the `.ll` file is the C++ oracle's.
    compare_with_cxx_output("typed_pointer_old_inline_asm");
}

#[test]
fn every_phi_has_one_entry_for_a_new_block_on_a_repeated_edge() {
    // C++ leaves two in a phi without such a constant: divergence D-0056.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bytes = fs::read(fixtures.join("typed_pointer_old_constant_repeated_edge.bc"));
    let read = read_bitcode(&bytes.expect("fixture")).expect("read");
    verify_module(&read).expect("one entry for each predecessor");
    let text = print_module(&read);
    for phi in [
        "phi i32 [ 1, %phi.constexpr ]\n",
        "phi i32 [ %constexpr, %phi.constexpr ]\n",
    ] {
        assert!(text.contains(phi), "{text}");
    }
}

/// The message for the fixture `name`.bc.
fn fixture_error(name: &str) -> String {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bytes = fs::read(fixtures.join(format!("{name}.bc"))).expect("fixture");
    read_bitcode(&bytes).expect_err(name).message.to_string()
}

#[test]
fn an_initializer_cannot_use_a_constant_that_llvm_cannot_create() {
    for (name, expected) in [
        (
            "old_constant_in_initializer",
            "Value referenced by initializer is an unsupported constant expression of type mul",
        ),
        (
            "short_vector_in_initializer",
            "Invalid number of elements in vector initializer",
        ),
    ] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/fixtures/typed_pointer_{name}.bc"));
        let bytes = fs::read(path).expect("fixture");
        let error = read_bitcode(&bytes).expect_err(name);
        assert_eq!(error.message, expected);
    }
}

/// Reads the fixture `name`.bc and expects the text of `name`.ll.
fn compare_with_cxx_output(name: &str) {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bytes = fs::read(fixtures.join(format!("{name}.bc"))).expect("fixture");
    let expected = fs::read_to_string(fixtures.join(format!("{name}.ll"))).expect("C++ output");
    let printed = print_module(&read_bitcode(&bytes).expect("read"));
    // Without the module's name, which the tools give it.
    let body = |text: &str| {
        text.lines()
            .filter(|line| !line.starts_with("; ModuleID") && !line.starts_with("source_filename"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(body(&printed).trim(), body(&expected).trim(), "{name}");
}

#[test]
fn an_old_global_variable_gets_one_expression() {
    // Version 0 `DIGlobalVariable`s of `@g` and of a constant, the first
    // twice in the list of the compile unit. C++ gives each variable one
    // `DIGlobalVariableExpression` (`GlobalVariableExpression` in
    // `MetadataLoader`), which the attachment and the list share; each place
    // had an expression of its own. From `rn_typed_bitcode.py
    // old_global_variables`; the `.ll` file is the C++ oracle's.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let print = |name: &str| {
        let bytes = fs::read(fixtures.join(name)).expect("fixture");
        print_module(&read_bitcode(&bytes).expect("read"))
    };
    let body = |text: &str| {
        text.lines()
            .skip_while(|line| !line.starts_with('@'))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let expected = fs::read_to_string(fixtures.join("typed_pointer_old_global_variables.ll"))
        .expect("C++ output");
    let printed = print("typed_pointer_old_global_variables.bc");
    assert_eq!(body(&printed), body(&expected));
    // divergence D-0025: a null element makes the debug info invalid, so the
    // reader drops it.
    let printed = print("typed_pointer_old_global_variables_null.bc");
    assert!(printed.contains("@g = global i32 7, !guid !0"), "{printed}");
    assert!(!printed.contains("!llvm.dbg.cu"), "{printed}");
}

#[test]
fn a_shared_zero_aggregate_is_checked_once() {
    // 64 nested `[2 x ...]` levels of zero, each level one constant that the
    // next uses twice: checking every path for zero took 2^64 steps, where
    // C++ reads each level as a `ConstantAggregateZero`. From
    // `rn_typed_bitcode.py zero_dag`; the `.ll` file is the C++ oracle's.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bytes = fs::read(fixtures.join("typed_pointer_zero_dag.bc")).expect("fixture");
    let expected =
        fs::read_to_string(fixtures.join("typed_pointer_zero_dag.ll")).expect("C++ output");
    let global = |text: &str| {
        text.lines()
            .find(|line| line.starts_with('@'))
            .map(str::to_owned)
    };
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(global(&print_module(&read)), global(&expected));
}

#[test]
fn a_later_group_replaces_an_earlier_value_of_the_same_kind() {
    // In LLParser's group merge a later group replaces an earlier value of
    // the same kind: `@f` asks for `preservesign` and `@g` for `ieee`. With
    // both values kept, `#0 #1` and `#1 #0` looked like one set and `@g`
    // took `@f`'s group, so it decoded as `preservesign`.
    let source = "define void @f() #0 #1 {\n  ret void\n}\n\
                  define void @g() #1 #0 {\n  ret void\n}\n\
                  attributes #0 = { denormal_fpenv(ieee) }\n\
                  attributes #1 = { denormal_fpenv(preservesign) }\n";
    let mut module = parse_module(source).expect("parse");
    let read = read_bitcode(&write_bitcode(&mut module).expect("write")).expect("read");
    let printed = print_module(&read);
    let group_of = |name: &str| {
        let line = printed
            .lines()
            .find(|line| line.starts_with(&format!("define void @{name}() #")))
            .unwrap_or_else(|| panic!("no @{name}: {printed}"));
        let group = line
            .rsplit('#')
            .next()
            .and_then(|rest| rest.split_whitespace().next())
            .expect("group number");
        let prefix = format!("attributes #{group} = ");
        printed
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap_or_else(|| panic!("no group #{group}: {printed}"))
            .to_string()
    };
    assert_eq!(group_of("f"), "{ denormal_fpenv(preservesign) }");
    assert_eq!(group_of("g"), "{ denormal_fpenv(ieee) }");
}

/// Parses `source`, writes and reads it as bitcode, and prints the result
/// from the first function on: the part both printers share.
fn bitcode_body(source: &str) -> String {
    let mut module = parse_module(source).expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    let printed = print_module(&read_bitcode(&bytes).expect("read"));
    let start = printed.find("define ").expect("a definition");
    printed[start..].to_owned()
}

#[test]
fn a_self_referencing_type_passed_to_an_intrinsic_prints_by_number() {
    // The reader lists only generic nodes as definitions. A debug node that
    // only an intrinsic operand used had no number, so it printed inline,
    // and a type that is its own vtable holder printed inline without end:
    // a stack overflow. The expected text is the C++ oracle's.
    let source = r#"
define void @f() {
  call void @llvm.foo(metadata !0)
  ret void
}

declare void @llvm.foo(metadata)

!0 = distinct !DICompositeType(tag: DW_TAG_structure_type, name: "t", vtableHolder: !0)
"#;
    let expected = r#"define void @f() {
  call void @llvm.foo(metadata !0)
  ret void
}

; Unknown intrinsic
declare void @llvm.foo(metadata)

!0 = distinct !DICompositeType(tag: DW_TAG_structure_type, name: "t", vtableHolder: !0)
"#;
    assert_eq!(bitcode_body(source), expected);
}

#[test]
fn a_debug_node_that_no_walk_reaches_still_prints_by_number() {
    // C++ gives a node its visitor never reached an ID after the visited
    // ones and prints it as `!N` like any other. Bundle operands are not
    // roots, so this type had no number, printed inline, and recursed
    // through its own vtable holder. The expected text is the C++ oracle's.
    let source = r#"
define void @f() {
  call void @g() [ "foo"(metadata !0) ]
  ret void
}

declare void @g()

!0 = distinct !DICompositeType(tag: DW_TAG_structure_type, name: "t", vtableHolder: !0)
"#;
    let expected = r#"define void @f() {
  call void @g() [ "foo"(metadata !0) ]
  ret void
}

declare void @g()

!0 = distinct !DICompositeType(tag: DW_TAG_structure_type, name: "t", vtableHolder: !0)
"#;
    assert_eq!(bitcode_body(source), expected);
}

#[test]
fn metadata_forward_references_are_resolved_where_cpp_checks_them() {
    // From `rn_typed_bitcode.py`. C++ checks for unresolved forward
    // references when a function body starts and ends and when a function's
    // metadata block starts; the reader dropped a function's metadata IDs
    // without looking. The messages are C++'s.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for (name, message) in [
        // A call passes metadata !5, which nothing defines.
        (
            "typed_pointer_metadata_fwd_ref_call.bc",
            "Invalid function metadata: outgoing forward refs",
        ),
        // The same call, then a metadata block in the function.
        (
            "typed_pointer_metadata_fwd_ref_call_then_block.bc",
            "Invalid metadata: fwd refs into function blocks",
        ),
        // divergence D-0006: C++ resolves what a metadata block left by
        // lazy loading, which fails an assertion (or crashes without
        // assertions) when the block has no index for it.
        (
            "typed_pointer_metadata_fwd_ref_block.bc",
            "Invalid metadata: unresolved forward references at the end of the block",
        ),
    ] {
        let bytes = fs::read(fixtures.join(name)).expect("fixture");
        let error = read_error(&bytes);
        assert!(error.contains(message), "{name}: {error}");
    }
}

#[test]
fn garbage_after_the_last_block_is_read_as_getbitcodefilecontents_does() {
    // C++ stops looking for blocks when eight bytes or fewer are left (some
    // archivers pad the file) and rejects anything else that is not a
    // block, such as an END_BLOCK outside any block. The reader accepted
    // any amount of padding.
    let mut module = parse_module("define void @f() {\n  ret void\n}\n").expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    for (padding, error) in [(4, None), (8, None), (12, Some("Malformed block"))] {
        let mut padded = bytes.clone();
        padded.resize(bytes.len() + padding, 0);
        match error {
            None => {
                read_bitcode(&padded).expect("padding");
            }
            Some(message) => assert!(read_error(&padded).contains(message), "{padding}"),
        }
    }
}

/// The one inline asm constant of `module`.
fn only_inline_asm(module: &llvm_rust_ir::Module) -> llvm_rust_ir::ConstId {
    let asm: Vec<_> = module
        .constants
        .iter()
        .filter(|(_, constant)| matches!(constant.kind, ConstKind::InlineAsm(_)))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(asm.len(), 1);
    asm[0]
}

#[test]
fn bitcode_inline_asm_whose_constraints_do_not_fit_its_type_is_rejected() {
    // divergence D-0008: with assertions, C++ checks every inline asm it
    // creates (InlineAsm::verify) and stops; without them it prints
    // `call void asm "", "r,r"(i32 0)`, which its parser rejects.
    let mut module =
        parse_module("define void @f() {\n  call void asm \"\", \"r\"(i32 0)\n  ret void\n}\n")
            .expect("parse");
    let asm = only_inline_asm(&module);
    if let ConstKind::InlineAsm(data) = &mut module.constants[asm].kind {
        data.constraints = b"r,r".to_vec();
    }
    let bytes = write_bitcode(&mut module).expect("write");
    let error = read_bitcode(&bytes).expect_err("constraints that do not fit");
    assert_eq!(
        error.to_string(),
        "bitcode error: number of input constraints does not match number of parameters"
    );
}

#[test]
fn a_call_from_bitcode_with_fewer_arguments_than_its_inline_asm_takes_verifies() {
    // divergence D-0008: bitcode gives the call and its inline asm separate
    // function types, so `r,r` can get one argument. The C++ verifier then
    // asks for the attributes of argument 1 and fails the assertion in
    // paramHasAttr; without assertions it accepts the call. Rust checks the
    // arguments that exist.
    let mut module = parse_module(
        "define void @f() {\n  call void asm \"\", \"r,r\"(i32 0, i32 1)\n  ret void\n}\n",
    )
    .expect("parse");
    let (void, i32) = (module.types.void(), module.types.int(32));
    let one_param = module.types.function(void, vec![i32], false);
    for inst in module
        .functions
        .values_mut()
        .flat_map(|function| function.insts.values_mut())
    {
        if let InstKind::Call { data, .. } = &mut inst.kind {
            data.args.truncate(1);
            data.arg_attrs.truncate(1);
            data.fn_ty = one_param;
        }
    }
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert!(print_module(&read).contains("call void asm \"\", \"r,r\"(i32 0)"));
    verify_module(&read).expect("verifies");
}

#[test]
fn an_indirect_inline_asm_operand_without_elementtype_is_rejected() {
    // propagateAttributeTypes adds the `elementtype` of an indirect operand
    // from its typed pointer; bitcode with opaque pointers has none, and
    // C++ stops with this message. Rust left the operand without one.
    let mut module = parse_module(
        "define void @f(ptr %p) {\n  call void asm \"\", \"=*m\"(ptr elementtype(i32) %p)\n  ret void\n}\n",
    )
    .expect("parse");
    for inst in module
        .functions
        .values_mut()
        .flat_map(|function| function.insts.values_mut())
    {
        if let InstKind::Call { data, .. } = &mut inst.kind {
            data.arg_attrs[0] = std::sync::Arc::new(Vec::new());
        }
    }
    let bytes = write_bitcode(&mut module).expect("write");
    let error = read_bitcode(&bytes).expect_err("no element type");
    assert_eq!(
        error.to_string(),
        "bitcode error: Missing element type for inline asm upgrade"
    );
}

/// Bitcode of `source` whose callbrs share the first one's inline asm, as
/// C++, which keeps one constant for equal inline asm, writes them.
fn old_callbr_bitcode(source: &str) -> Vec<u8> {
    let mut module = parse_module(source).expect("parse");
    let mut first = None;
    for inst in module
        .functions
        .values_mut()
        .flat_map(|function| function.insts.values_mut())
    {
        if let InstKind::CallBr { data, .. } = &mut inst.kind {
            data.callee = *first.get_or_insert(data.callee);
        }
    }
    write_bitcode(&mut module).expect("write")
}

/// The text from `define` on, without the blank lines between blocks.
fn definitions(module: &llvm_rust_ir::Module) -> String {
    let printed = print_module(module);
    let start = printed.find("define ").expect("a definition");
    printed[start..]
        .lines()
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn callbr_blockaddress_arguments_become_label_constraints() {
    // Before label constraints, a callbr passed its indirect destinations
    // as trailing blockaddress arguments, and parseFunctionBody turns them
    // into labels: `!` goes on the constraints of those arguments. Rust put
    // it on the last constraints, often clobbers, and changed the shared
    // inline asm in place, so the second callbr kept its blockaddress and
    // neither call got a new function type. The text is the C++ oracle's.
    let cases = [
        (
            "define void @f(i32 %x) {\n  callbr void asm \"\", \"r,X,~{memory}\"(i32 %x, ptr blockaddress(@f, %b))\n          to label %a [label %b]\na:\n  ret void\nb:\n  ret void\n}\n",
            "define void @f(i32 %x) {\n  callbr void asm \"\", \"r,!X,~{memory}\"(i32 %x)\n          to label %a [label %b]\na:                                                ; preds = %0\n  ret void\nb:                                                ; preds = %0\n  ret void\n}",
        ),
        (
            "define void @f(i32 %x) {\n  callbr void asm \"\", \"r,X\"(i32 %x, ptr blockaddress(@f, %b))\n          to label %a [label %b]\na:\n  callbr void asm \"\", \"r,X\"(i32 %x, ptr blockaddress(@f, %b))\n          to label %c [label %b]\nb:\n  ret void\nc:\n  ret void\n}\n",
            "define void @f(i32 %x) {\n  callbr void asm \"\", \"r,!X\"(i32 %x)\n          to label %a [label %b]\na:                                                ; preds = %0\n  callbr void asm \"\", \"r,!X\"(i32 %x)\n          to label %c [label %b]\nb:                                                ; preds = %a, %0\n  ret void\nc:                                                ; preds = %a\n  ret void\n}",
        ),
        (
            "define void @f(i32 %x) {\n  callbr void asm \"\", \"r,X,X,~{memory}\"(i32 %x, ptr blockaddress(@f, %b), ptr blockaddress(@f, %c))\n          to label %a [label %b, label %c]\na:\n  ret void\nb:\n  ret void\nc:\n  ret void\n}\n",
            "define void @f(i32 %x) {\n  callbr void asm \"\", \"r,!X,!X,~{memory}\"(i32 %x)\n          to label %a [label %b, label %c]\na:                                                ; preds = %0\n  ret void\nb:                                                ; preds = %0\n  ret void\nc:                                                ; preds = %0\n  ret void\n}",
        ),
    ];
    for (source, expected) in cases {
        let read = read_bitcode(&old_callbr_bitcode(source)).expect("read");
        verify_module(&read).expect("verify");
        assert_eq!(definitions(&read), expected);
        // The upgraded calls write and read back unchanged.
        let mut again = read;
        let reread = read_bitcode(&write_bitcode(&mut again).expect("write")).expect("reread");
        assert_eq!(definitions(&reread), expected);
    }
}

#[test]
fn callbr_blockaddress_arguments_that_are_not_the_destinations_are_rejected() {
    let body = |call: &str| {
        format!(
            "define void @f(i32 %x, ptr %p) {{\n  {call}\n          to label %a [label %b]\na:\n  ret void\nb:\n  ret void\n}}\n"
        )
    };
    let cases = [
        // A blockaddress of another block, and an argument that is none.
        (
            "callbr void asm \"\", \"r,X\"(i32 %x, ptr blockaddress(@f, %a))",
            "callbr argument does not match indirect dest",
        ),
        (
            "callbr void asm \"\", \"r,X\"(i32 %x, ptr %p)",
            "callbr argument does not match indirect dest",
        ),
        // divergence D-0009: with fewer arguments than destinations, C++
        // erases from before the first argument (an assertion, or a crash
        // without assertions). When the new labels come before an output,
        // InlineAsm::verify fails in assertion builds, and the release build
        // prints `"!=*m,=r"`, which its parser rejects.
        (
            "callbr void asm \"\", \"\"()",
            "callbr argument does not match indirect dest",
        ),
        (
            "%r = callbr i32 asm \"\", \"=*m,=r\"(ptr blockaddress(@f, %b))",
            "output constraint occurs after input, clobber or label constraint",
        ),
    ];
    for (call, message) in cases {
        let error = read_bitcode(&old_callbr_bitcode(&body(call))).expect_err(call);
        assert_eq!(
            error.to_string(),
            format!("bitcode error: {message}"),
            "{call}"
        );
    }
}

#[test]
fn a_debug_record_follows_its_location_when_an_equal_one_is_merged() {
    // The record names !8 before it is defined. !8 is equal to !7, once its
    // atom group of 2^60 reads as 0 or because the fields match, so LLVM
    // gives both IDs one node. The parser redirected !8 to !7 for the
    // attachments but left the record on !8's slot, an empty tuple, and
    // llvm-as rejected the module ("expected DILocation").
    for atom_group in [", atomGroup: 1152921504606846976", ""] {
        let source = format!(
            "define void @f(i32 %x) !dbg !4 {{\n\
             entry:\n    #dbg_value(i32 %x, !6, !DIExpression(), !8)\n  ret void, !dbg !7\n}}\n\n\
             !llvm.dbg.cu = !{{!0}}\n!llvm.module.flags = !{{!2}}\n\n\
             !0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, emissionKind: FullDebug)\n\
             !1 = !DIFile(filename: \"a.c\", directory: \"/\")\n\
             !2 = !{{i32 2, !\"Debug Info Version\", i32 3}}\n\
             !4 = distinct !DISubprogram(name: \"f\", scope: !1, file: !1, line: 1, type: !5, unit: !0)\n\
             !5 = !DISubroutineType(types: !{{null}})\n\
             !6 = !DILocalVariable(name: \"x\", scope: !4, file: !1, line: 1, type: !9)\n\
             !9 = !DIBasicType(name: \"int\", size: 32, encoding: DW_ATE_signed)\n\
             !7 = !DILocation(line: 2, column: 3, scope: !4)\n\
             !8 = !DILocation(line: 2, column: 3, scope: !4{atom_group})\n"
        );
        let mut module = parse_module(&source).expect("parse");
        verify_module(&module).expect("verify the parsed module");
        let printed = print_module(&module);
        let location = printed
            .lines()
            .find_map(|line| line.strip_prefix("  ret void, !dbg "))
            .unwrap_or_else(|| panic!("no ret location:\n{printed}"));
        assert!(
            printed.contains(&format!("!DIExpression(), {location})")),
            "{atom_group}: the record and the ret name different locations:\n{printed}"
        );
        assert_eq!(printed.matches("!DILocation(").count(), 1, "{printed}");
        let bytes = write_bitcode(&mut module).expect("write");
        let read = read_bitcode(&bytes).expect("read");
        verify_module(&read).expect("verify the module read back");
        assert_eq!(print_module(&read), printed);
    }
}

#[test]
fn location_atom_groups_past_60_bits_read_as_zero() {
    // DILocation::getImpl sets an atom group of 2^60 or more to 0. The text
    // parser accepts any u64, and another producer can write one to bitcode,
    // both in METADATA_LOCATION (!1) and in a function's DEBUG_LOC (!dbg).
    let source = "define void @f() !dbg !4 {\n  ret void, !dbg !7\n}\n\n\
        !llvm.dbg.cu = !{!0}\n!llvm.module.flags = !{!2}\n!llvm.extra = !{!8}\n\n\
        !0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, emissionKind: FullDebug)\n\
        !1 = !DIFile(filename: \"a.c\", directory: \"/\")\n\
        !2 = !{i32 2, !\"Debug Info Version\", i32 3}\n\
        !4 = distinct !DISubprogram(name: \"f\", scope: !1, file: !1, line: 1, type: !5, unit: !0, keyInstructions: true)\n\
        !5 = !DISubroutineType(types: !6)\n!6 = !{null}\n\
        !7 = !DILocation(line: 2, column: 3, scope: !4, atomGroup: 1152921504606846976, atomRank: 1)\n\
        !8 = !DILocation(line: 3, column: 4, scope: !4, atomGroup: 1152921504606846975, atomRank: 7)\n";
    let mut module = parse_module(source).expect("parse");
    let printed = print_module(&module);
    assert!(
        printed.contains("!DILocation(line: 2, column: 3, scope: !4, atomRank: 1)"),
        "{printed}"
    );
    assert!(
        printed.contains("atomGroup: 1152921504606846975, atomRank: 7)"),
        "{printed}"
    );
    let locations: Vec<_> = module
        .metadata
        .iter()
        .filter(|(_, metadata)| matches!(metadata, Metadata::Location { .. }))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(locations.len(), 2);
    for id in locations {
        if let Metadata::Location { location, .. } = module.metadata.get_mut(id) {
            location.atom_group = u64::MAX;
        }
    }
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(
        print_module(&read),
        printed.replace("atomGroup: 1152921504606846975, ", "")
    );
}

#[test]
fn type_attribute_naming_a_function_type_with_a_struct_result() {
    // `%S ()` starts like the struct name `%S`; the writer must resolve the
    // whole function type (CodeGen/*/statepoint-call-lowering.ll).
    let source = "%S = type { i64 }\n\
        declare %S @f()\n\
        declare void @g(ptr)\n\
        define void @h() {\n  call void @g(ptr elementtype(%S ()) @f)\n  ret void\n}\n";
    let mut module = parse_module(source).expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    let printed = print_module(&read_bitcode(&bytes).expect("read"));
    assert!(
        printed.contains("call void @g(ptr elementtype(%S ()) @f)"),
        "{printed}"
    );
}

#[test]
fn merged_bit_count_declarations_retarget_their_use_list_orders() {
    // `.p0` is remangled onto the existing llvm.ctlz.i32 and merged into it.
    // The directive moves to the surviving function, but moving the uses
    // walks the victim's list in reverse, so the two calls swap back to the
    // order the reader builds, and C++ writes no record.
    let source = "declare i32 @llvm.ctlz.i32.p0(i32, i1)\ndeclare i32 @llvm.ctlz.i32(i32, i1)\n\
                  define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i32.p0(i32 %x, i1 true)\n  \
                  %s = call i32 @llvm.ctlz.i32.p0(i32 %r, i1 false)\n  ret i32 %s\n}\n\
                  uselistorder ptr @llvm.ctlz.i32.p0, { 1, 0 }\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    assert_eq!(module.use_list_orders[0].indices, vec![1, 0]);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert!(
        read.use_list_orders.is_empty(),
        "{:?}",
        read.use_list_orders
    );

    // A survivor that gains no use keeps its own order.
    let source = "declare i32 @llvm.ctlz.i32.p0(i32, i1)\ndeclare i32 @llvm.ctlz.i32(i32, i1)\n\
                  define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  \
                  %s = call i32 @llvm.ctlz.i32(i32 %r, i1 false)\n  ret i32 %s\n}\n\
                  uselistorder ptr @llvm.ctlz.i32, { 1, 0 }\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1]);
    write_bitcode(&mut module).expect("write");
}

#[test]
fn interleaved_calls_keep_the_victims_relative_order() {
    // The canonical calls are `b` and `d`; the `.p0` calls are `a` and `c`.
    // The victim's two calls move to the front of the survivor's list without
    // disturbing their relative order, so the result is `a c b d`.
    let source = "declare i32 @llvm.ctlz.i32.p0(i32, i1)\ndeclare i32 @llvm.ctlz.i32(i32, i1)\n\
                  define i32 @f(i32 %x) {\n  %a = call i32 @llvm.ctlz.i32.p0(i32 %x, i1 true)\n  \
                  %b = call i32 @llvm.ctlz.i32(i32 %a, i1 false)\n  \
                  %c = call i32 @llvm.ctlz.i32.p0(i32 %b, i1 false)\n  \
                  %d = call i32 @llvm.ctlz.i32(i32 %c, i1 false)\n  ret i32 %d\n  \
                  uselistorder ptr @llvm.ctlz.i32, { 1, 0 }\n}\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    assert_eq!(module.use_list_orders[0].indices, vec![0, 2, 1, 3]);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![0, 2, 1, 3]);
}

#[test]
fn a_use_list_record_follows_its_last_user() {
    // The directive is written in `@first`, but `@later` adds another use.
    // LLVM applies the record only after the last body, so the reader attaches
    // it to `@later`.
    let source = "declare void @g()\n\
                  define void @first() {\n  call void @g()\n  call void @g()\n  ret void\n  \
                  uselistorder ptr @g, { 1, 0 }\n}\n\
                  define void @later() {\n  call void @g()\n  ret void\n}\n";
    let mut module = parse_module(source).expect("parse");
    let first_name = module.intern("first");
    let later_name = module.intern("later");
    let first = module.function_named(first_name);
    let later = module.function_named(later_name).expect("later");
    assert_eq!(module.use_list_orders[0].function, first);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].function, Some(later));
}

#[test]
fn a_gep_index_use_list_survives_bitcode() {
    let source = r#"define ptr @f(ptr %p, i32 %n) {
  %a = getelementptr i32, ptr %p, i32 %n
  %b = getelementptr i32, ptr %p, i32 %n
  ret ptr %a
  uselistorder i32 %n, { 1, 0 }
}
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![1, 0])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![0, 1]);
}

#[test]
fn a_late_initializer_keeps_its_text_creation_order() {
    let source = r#"@g = global i32 0
define i32 @f() {
  %v = load i32, ptr @g
  ret i32 %v
}
@a = global ptr @g
uselistorder ptr @g, { 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![0, 1])
    );
    // The reader serializes globals before functions, so its creation order
    // differs from the text; here it already gives the wanted order, so C++
    // writes no record.
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert!(
        read.use_list_orders.is_empty(),
        "{:?}",
        read.use_list_orders
    );
}

#[test]
fn typed_pointer_intrinsics_remangle_return_pointees() {
    // llvm/test/Bitcode/upgrade-elementtype.ll.bc: the `.p0i32` in
    // `llvm.preserve.struct.access.index.p0i32.p0s_struct.s` is the return
    // type's pointee, which no parameter explains; C++ remangles it from the
    // module's old pointer types to `.p0.p0`. The `.ll` is the C++ oracle's.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bytes = fs::read(fixtures.join("typed_pointer_return_remangle.bc")).expect("fixture");
    let expected =
        fs::read_to_string(fixtures.join("typed_pointer_return_remangle.ll")).expect("C++ output");
    let read = read_bitcode(&bytes).expect("read");
    let printed = print_module(&read);
    let body = |text: &str| {
        text.lines()
            .skip_while(|line| !line.starts_with("define"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(body(&printed), body(&expected));
}

#[test]
fn loop_metadata_without_debug_locations_is_kept_whole() {
    // A module without "Debug Info Version" has its loop metadata stripped
    // of debug locations on read. stripDebugLocFromLoopID returns a loop ID
    // that reaches no DILocation unchanged, so the access group `!0` (an
    // empty node, with no hint of its own) stays in both lists
    // (Transforms/Inline/parallel-loop-md.ll).
    for loop_id in ["!1 = distinct !{!1, !2}", "!1 = distinct !{!0, !2}"] {
        let source = format!(
            "define void @f(ptr %p) {{\nentry:\n  br label %l\nl:\n  \
             %v = load i32, ptr %p, !llvm.access.group !0\n  br label %l, !llvm.loop !1\n}}\n\
             !0 = distinct !{{}}\n{loop_id}\n!2 = !{{!\"llvm.loop.parallel_accesses\", !0}}\n"
        );
        let mut module = parse_module(&source).expect("parse");
        let bytes = write_bitcode(&mut module).expect("write");
        let printed = print_module(&read_bitcode(&bytes).expect("read"));
        assert!(printed.contains(loop_id), "{printed}");
        assert!(
            printed.contains("!2 = !{!\"llvm.loop.parallel_accesses\", !0}"),
            "{printed}"
        );
    }
}

#[test]
fn shared_function_prefixes_keep_forward_reader_order() {
    let source = r#"@g = global i32 0
define void @f() prefix ptr @g {
  ret void
}
define void @h() prefix ptr @g {
  ret void
}
uselistorder ptr @g, { 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![0, 1])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    // C++ writes no record for a list the reader already builds.
    assert!(
        read.use_list_orders.is_empty(),
        "{:?}",
        read.use_list_orders
    );
}

#[test]
fn a_prefix_and_a_body_use_keep_their_reader_order() {
    let source = r#"@g = global i32 0
define i32 @f() prefix ptr @g {
  %v = load i32, ptr @g
  ret i32 %v
}
define void @h() prefix ptr @g {
  ret void
}
uselistorder ptr @g, { 2, 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1, 2]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![1, 0, 2])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![0, 1, 2]);
}

#[test]
fn a_prefix_a_body_use_and_a_late_initializer_keep_their_reader_order() {
    let source = r#"@g = global i32 0
@a = global ptr @g
define i32 @f() prefix ptr @g {
  %v = load i32, ptr @g
  ret i32 %v
}
define void @h() prefix ptr @g {
  ret void
}
uselistorder ptr @g, { 3, 2, 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1, 2, 3]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![2, 1, 3, 0])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![0, 1, 2, 3]);
}

#[test]
fn mixed_function_header_operands_keep_the_parser_creation_order() {
    let source = r#"@g = global i32 0
define void @f() prefix ptr @g prologue ptr @g personality ptr @g {
  ret void
}
define void @h() prefix ptr @g prologue ptr @g personality ptr @g {
  ret void
}
uselistorder ptr @g, { 5, 4, 3, 2, 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![2, 1, 0, 5, 4, 3])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![0, 1, 2, 3, 4, 5]);
}

#[test]
fn aggregate_initializer_function_uses_keep_forward_global_order() {
    let source = r#"declare void @f()
@a = global { ptr } { ptr @f }
@b = global { ptr, i32 } { ptr @f, i32 7 }
uselistorder ptr @f, { 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![0, 1])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    // C++ writes no record for a list the reader already builds.
    assert!(
        read.use_list_orders.is_empty(),
        "{:?}",
        read.use_list_orders
    );
}

#[test]
fn aggregate_initializer_fields_materialize_in_reverse_operand_order() {
    let source = r#"declare void @f()
@a = global { ptr, ptr, i32 } { ptr @f, ptr @f, i32 1 }
@b = global { ptr, ptr, i32 } { ptr @f, ptr @f, i32 2 }
uselistorder ptr @f, { 3, 2, 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1, 2, 3]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![1, 0, 3, 2])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![0, 1, 2, 3]);
}

#[test]
fn shared_nested_aggregate_creates_inner_uses_first() {
    // LLVM constructs the inner struct before the outer one, so its @f use
    // is created first even though the outer direct field is written first.
    // Reusing the shared inner struct from @b must not create another use.
    let source = r#"declare void @f()
@a = global { ptr, { ptr } } { ptr @f, { ptr } { ptr @f } }
@b = global { { ptr } } { { ptr } { ptr @f } }
uselistorder ptr @f, { 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![1, 0])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![0, 1]);
}

#[test]
fn alias_initializer_uses_precede_variable_initializers() {
    // The reader resolves variables before aliases, then prepends the alias
    // use, so the alias is first in the final list while @g is first in text.
    let source = r#"define void @f() {
  ret void
}
@g = global ptr @f
@a = alias i8, ptr getelementptr (i8, ptr @f, i64 1)
uselistorder ptr @f, { 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![1, 0])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![0, 1]);
}

#[test]
fn declaration_header_operands_keep_their_module_level_order() {
    let source = r#"@g = global i32 0
declare void @f() prefix ptr @g prologue ptr @g personality ptr @g
declare void @h() prefix ptr @g prologue ptr @g personality ptr @g
uselistorder ptr @g, { 5, 4, 3, 2, 1, 0 }
"#;
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders[0].indices, vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![2, 1, 0, 5, 4, 3])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![0, 1, 2, 3, 4, 5]);
}

#[test]
fn two_victim_merges_prepend_in_reverse_merge_order() {
    // LLVM upgrades `.p0` then `.p1`, and each merge prepends its calls. The
    // final order is therefore `d, c, a, b`, not `c, d, a, b`.
    let source = "declare i32 @llvm.ctlz.i32.p0(i32, i1)\n\
                  declare i32 @llvm.ctlz.i32(i32, i1)\n\
                  declare i32 @llvm.ctlz.i32.p1(i32, i1)\n\
                  define i32 @f(i32 %x) {\n  %a = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  \
                  %b = call i32 @llvm.ctlz.i32(i32 %a, i1 false)\n  \
                  %c = call i32 @llvm.ctlz.i32.p0(i32 %b, i1 false)\n  \
                  %d = call i32 @llvm.ctlz.i32.p1(i32 %c, i1 false)\n  ret i32 %d\n}\n\
                  uselistorder ptr @llvm.ctlz.i32, { 1, 0 }\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    assert_eq!(module.use_list_orders[0].indices, vec![2, 3, 1, 0]);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![2, 3, 1, 0]);
}

#[test]
fn a_forward_call_does_not_scramble_merged_use_ranks() {
    // `@later` is allocated before `@first` by the call in `@root`, but its
    // definition comes after it. Ranks follow definition order, so the
    // directive moves `@first`'s call ahead of `@later`'s.
    let source = "declare i32 @llvm.ctlz.i32(i32, i1)\n\
                  declare i32 @llvm.ctlz.i32.p0(i32, i1)\n\
                  define i32 @root(i32 %x) {\n  %r = call i32 @later(i32 %x)\n  ret i32 %r\n}\n\
                  define i32 @first(i32 %x) {\n  \
                  %a = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  ret i32 %a\n}\n\
                  define i32 @later(i32 %x) {\n  \
                  %b = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  \
                  %c = call i32 @llvm.ctlz.i32.p0(i32 %b, i1 false)\n  ret i32 %c\n}\n\
                  uselistorder ptr @llvm.ctlz.i32, { 1, 0 }\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    assert_eq!(module.use_list_orders[0].indices, vec![1, 2, 0]);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![1, 2, 0]);
}

#[test]
fn noncommuting_directives_compose_in_order() {
    // Two directives on the same global: the second applies to the order the
    // first produced. Each index is the new position of the use currently at
    // that position, so the stored ranks map through the second permutation.
    let source = "@g = external global i32\n@a = global ptr @g\n@b = global ptr @g\n\
                  @c = global ptr @g\nuselistorder ptr @g, { 1, 0, 2 }\n\
                  uselistorder ptr @g, { 0, 2, 1 }\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    assert_eq!(module.use_list_orders[0].indices, vec![1, 0, 2]);
    assert_eq!(
        module.bitcode_use_list_record(&module.use_list_orders[0]),
        Some(vec![1, 0, 2])
    );
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![1, 0, 2]);
}

#[test]
fn a_victim_directive_does_not_survive_the_merge() {
    // Both declarations have a directive. LLVM applies only the survivor's
    // order after replaceAllUsesWith moves the victim's uses in reverse.
    let source = "declare i32 @llvm.ctlz.i32.p0(i32, i1)\ndeclare i32 @llvm.ctlz.i32(i32, i1)\n\
                  define i32 @f(i32 %x) {\n  %a = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  \
                  %b = call i32 @llvm.ctlz.i32(i32 %a, i1 false)\n  \
                  %c = call i32 @llvm.ctlz.i32.p0(i32 %b, i1 false)\n  \
                  %d = call i32 @llvm.ctlz.i32.p0(i32 %c, i1 false)\n  ret i32 %d\n}\n\
                  uselistorder ptr @llvm.ctlz.i32, { 1, 0 }\n\
                  uselistorder ptr @llvm.ctlz.i32.p0, { 1, 0 }\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    assert_eq!(module.use_list_orders[0].indices, vec![2, 3, 1, 0]);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![2, 3, 1, 0]);
}

#[test]
fn a_merge_without_a_directive_records_no_use_order() {
    let source = "declare i32 @llvm.ctlz.i32.p0(i32, i1)\ndeclare i32 @llvm.ctlz.i32(i32, i1)\n\
                  define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  \
                  %s = call i32 @llvm.ctlz.i32.p0(i32 %r, i1 false)\n  ret i32 %s\n}\n";
    let mut module = parse_module(source).expect("parse");
    assert!(module.use_list_orders.is_empty());
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert!(read.use_list_orders.is_empty());
}

#[test]
fn a_merged_declaration_appends_its_calls_to_the_survivors_order() {
    // The canonical function already has two calls. The `.p0` call migrates
    // to the front of the survivor's use list, so the final permutation moves
    // it before the two canonical calls.
    let source = "declare i32 @llvm.ctlz.i32.p0(i32, i1)\ndeclare i32 @llvm.ctlz.i32(i32, i1)\n\
                  define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  \
                  %s = call i32 @llvm.ctlz.i32(i32 %r, i1 false)\n  \
                  %t = call i32 @llvm.ctlz.i32.p0(i32 %s, i1 false)\n  ret i32 %t\n}\n\
                  uselistorder ptr @llvm.ctlz.i32, { 1, 0 }\n";
    let mut module = parse_module(source).expect("parse");
    assert_eq!(module.use_list_orders.len(), 1);
    assert_eq!(module.use_list_orders[0].indices, vec![1, 2, 0]);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.use_list_orders[0].indices, vec![1, 2, 0]);
}

#[test]
fn deep_constant_graph_decodes_without_recursion() {
    let source = r#"@deep = global <vscale x 2 x i32> zeroinitializer
define void @f(i32 %x) {
entry:
  %a = add i32 %x, %x
  ret void
  uselistorder i32 %x, { 1, 0 }
}
"#;
    let mut module = parse_module(source).expect("parse");
    let symbol = module.intern("deep");
    let id = module.global_named(symbol).expect("deep");
    let i32_ty = module.types.int(32);
    let ty = module.types.vector(i32_ty, 2, true);
    let mut value = module.const_zero(ty);
    let mask = module.const_zero(ty);
    for _ in 0..50000 {
        value = module.add_constant(Constant::new(
            ty,
            ConstKind::Expr(ConstExpr::ShuffleVector {
                lhs: Operand::constant(ty, value),
                rhs: Operand::constant(ty, value),
                mask: Operand::constant(ty, mask),
            }),
        ));
    }
    module.globals[id].ty = ty;
    module.globals[id].init = Some(value);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    assert_eq!(read.globals[id].init, Some(value));
}

#[test]
fn deep_aggregate_type_graph_round_trips_without_recursion() {
    let source = r#"@deep = global i32 0
define void @f(i32 %x) {
entry:
  %a = add i32 %x, %x
  ret void
  uselistorder i32 %x, { 1, 0 }
}
"#;
    let mut module = parse_module(source).expect("parse");
    let symbol = module.intern("deep");
    let id = module.global_named(symbol).expect("deep");
    let mut ty = module.types.int(32);
    let mut value = module.const_int(ty, 0);
    for _ in 0..20000 {
        ty = module.types.array(ty, 1);
        value = module.const_aggregate(ty, vec![value]);
    }
    module.globals[id].ty = ty;
    module.globals[id].init = Some(value);
    let bytes = write_bitcode(&mut module).expect("write");
    let read = read_bitcode(&bytes).expect("read");
    let text = print_module(&read);
    assert!(text.contains("zeroinitializer"));
    assert_eq!(read.globals[id].init, Some(value));
}

#[test]
fn deep_removed_constant_graph_is_an_error_without_recursion() {
    let source = r#"@deep = global double 0.0
define void @f(i32 %x) {
entry:
  %a = add i32 %x, %x
  ret void
  uselistorder i32 %x, { 1, 0 }
}
"#;
    let mut module = parse_module(source).expect("parse");
    let symbol = module.intern("deep");
    let id = module.global_named(symbol).expect("deep");
    let ty = module.types.float(llvm_rust_ir::FloatKind::Double);
    let mut value = module.const_float(llvm_rust_ir::FloatKind::Double, 0.0);
    for _ in 0..50000 {
        value = module.add_constant(Constant::new(
            ty,
            ConstKind::Expr(ConstExpr::Unary {
                op: 0,
                value: Operand::constant(ty, value),
            }),
        ));
    }
    module.globals[id].ty = ty;
    module.globals[id].init = Some(value);
    let bytes = write_bitcode(&mut module).expect("write");
    // As in C++: an initializer cannot hold an operation LLVM has removed.
    let error = read_bitcode(&bytes).expect_err("a removed operation");
    assert_eq!(
        error.message,
        "Value referenced by initializer is an unsupported constant expression of type fneg"
    );
}

#[test]
fn group_type_attribute_round_trips_without_a_retained_spelling() {
    let source = r#"
%a = type { i8, i8 }
declare void @take(ptr %p) #0
attributes #0 = { preallocated(%a) }
"#;
    // `preallocated` is the type attribute that applies to functions, so
    // LLParser takes it in a group (`byval` does not apply to functions).
    let mut module = parse_module(source).expect("parse group type attribute");
    let bytes = write_bitcode(&mut module).expect("write group type attribute");
    let read = read_bitcode(&bytes).expect("read group type attribute");
    let printed = print_module(&read);
    assert!(printed.contains("preallocated(%a)"), "{printed}");
}

#[test]
fn legacy_arc_global_initializer_survives_reader_upgrade() {
    let source = r#"
declare void @arc_legacy(ptr)
@keep = global ptr @arc_legacy
define void @f(ptr %p) {
  call void @arc_legacy(ptr %p)
  ret void
}
"#;
    let mut module = parse_module(source).expect("the legacy module parses");
    let legacy_name = module.intern("clang.arc.use");
    let legacy = module
        .functions
        .iter()
        .find(|(_, function)| module.name(function.name) == "arc_legacy")
        .map(|(id, _)| id)
        .expect("the legacy declaration is present");
    module.rename_function(legacy, legacy_name);

    let bytes = write_bitcode(&mut module).expect("the legacy module encodes");
    let read = read_bitcode(&bytes).expect("the legacy module decodes");
    verify_module(&read).expect("the upgraded module verifies");
    let printed = print_module(&read);
    assert!(
        printed.contains("declare void @clang.arc.use(ptr)"),
        "{printed}"
    );
    assert!(
        printed.contains("@keep = global ptr @clang.arc.use"),
        "{printed}"
    );
    assert!(
        printed.contains("call void (...) @llvm.objc.clang.arc.use(ptr %p)"),
        "{printed}"
    );
}

fn read_write_read(bytes: &[u8], what: &str) -> (String, String) {
    let mut first = read_bitcode(bytes).unwrap_or_else(|error| panic!("read {what}: {error}"));
    let first_text = print_module(&first);
    let again =
        write_bitcode(&mut first).unwrap_or_else(|error| panic!("write {what} again: {error}"));
    let second = read_bitcode(&again).unwrap_or_else(|error| panic!("read {what} again: {error}"));
    (first_text, print_module(&second))
}

#[test]
fn writes_a_floating_point_splat_that_a_bitcast_folded_to() {
    // The reader folds an all-ones bitcast to a vector of floats into a
    // splat of the element (as LLVM's FoldBitCast does); writing the module
    // again must encode it, as a CST_FLOAT record of the vector type.
    let source = "@g = global <2 x float> bitcast (i64 -1 to <2 x float>)\n\
                  @h = global <2 x double> bitcast (i128 -1 to <2 x double>)\n";
    let mut module = parse_module(source).expect("parse float splats");
    let bytes = write_bitcode(&mut module).expect("write float splats");
    let (first, second) = read_write_read(&bytes, "float splats");
    assert!(
        first.contains("@g = global <2 x float> splat (float -nan(0x3FFFFF))"),
        "{first}"
    );
    assert!(
        first.contains("@h = global <2 x double> splat (double"),
        "{first}"
    );
    assert_eq!(first, second);
}

#[test]
fn implicit_section_name_becomes_the_section_in_version_1_modules() {
    // rn_typed_bitcode.py implicit_section: three version 1 declarations
    // share a function attribute list with "implicit-section-name"="sec".
    // C++ `UpgradeFunctionAttributes` moves it to the section whatever the
    // module version; the version 1 reader kept it as an attribute. The
    // `.ll` is the C++ oracle's.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bytes = fs::read(fixtures.join("typed_pointer_implicit_section.bc")).expect("fixture");
    let expected =
        fs::read_to_string(fixtures.join("typed_pointer_implicit_section.ll")).expect("C++ output");
    let read = read_bitcode(&bytes).expect("read");
    let printed = print_module(&read);
    let body = |text: &str| {
        text.lines()
            .skip_while(|line| !line.starts_with("declare"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(body(&printed), body(&expected));
    // The three functions share the stripped list.
    let lists: Vec<_> = read
        .functions
        .iter()
        .map(|(_, function)| &function.attrs)
        .collect();
    assert_eq!(lists.len(), 3);
    assert!(
        lists
            .iter()
            .all(|list| std::sync::Arc::ptr_eq(list, lists[0]))
    );
}

#[test]
fn x86_intrcc_upgrade_makes_only_the_first_parameter_byval() {
    // rn_typed_bitcode.py x86_intrcc_two_pointers: declare x86_intrcc
    // void @f(i32*, i32*). C++ adds byval(i32) to parameter 0 only; the
    // `.ll` is the C++ oracle's.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bytes =
        fs::read(fixtures.join("typed_pointer_x86_intrcc_two_pointers.bc")).expect("fixture");
    let expected = fs::read_to_string(fixtures.join("typed_pointer_x86_intrcc_two_pointers.ll"))
        .expect("C++ output");
    let printed = print_module(&read_bitcode(&bytes).expect("read"));
    let body = |text: &str| {
        text.lines()
            .filter(|line| line.starts_with("declare"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(body(&printed), body(&expected));
}

#[test]
fn x86_intrcc_upgrade_rejects_a_first_parameter_without_element_type() {
    // rn_typed_bitcode.py x86_intrcc_int_arg: declare x86_intrcc
    // void @f(i32). C++: "Missing param element type for x86_intrcc
    // upgrade".
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bytes = fs::read(fixtures.join("typed_pointer_x86_intrcc_int_arg.bc")).expect("fixture");
    let error = read_bitcode(&bytes).expect_err("C++ rejects it");
    assert!(
        error
            .to_string()
            .contains("Missing param element type for x86_intrcc upgrade"),
        "{error}"
    );
}

#[test]
fn a_function_body_without_any_function_block_is_rejected() {
    // llvm/test/Bitcode/Inputs/invalid-no-function-block.bc: a defined
    // function and no FUNCTION_BLOCK. C++ fails in
    // rememberAndSkipFunctionBodies when llvm-dis materializes it
    // (llvm/test/Bitcode/invalid.test, NO-FUNCTION-BLOCK).
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/no_function_block.bc");
    let bytes = fs::read(path).expect("read no-function-block fixture");
    let error = read_error(&bytes);
    assert!(
        error.contains("Trying to materialize functions before seeing function blocks"),
        "{error}"
    );
}

/// The reader parses the data layout after its upgrade, like C++'s
/// ResolveDataLayout, and fails with DataLayout::parse's message.
#[test]
fn reader_rejects_an_invalid_data_layout() {
    let mut module = parse_module("@g = global i32 0\n").expect("parse module");
    module.set_data_layout(Some("e-garbage".to_string()));
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    let error = read_bitcode(&bytes).expect_err("an invalid layout");
    assert!(
        error.to_string().contains("unknown specifier 'g'"),
        "{error}"
    );
    module.set_data_layout(Some("e-m:e-i64:64".to_string()));
    let bytes = write_bitcode(&mut module).expect("write bitcode");
    read_bitcode(&bytes).expect("a valid layout");
}

/// The layout is parsed before the first function body is read. A module with
/// `e-i32:0` and a load of i32 without an alignment once reached the
/// alignment of i32 first, and panicked.
#[test]
fn reader_checks_the_data_layout_before_function_bodies() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/data_layout_zero_alignment.bc");
    let bytes = fs::read(path).expect("read the fixture");
    let error = read_bitcode(&bytes).expect_err("an ABI alignment of zero");
    assert!(
        error.to_string().contains("ABI alignment must be non-zero"),
        "{error}"
    );
}

/// `UpgradeFunctionAttributes` and the reader's walk over the calls drop
/// what a type does not allow, and nothing else; the writer drops nothing.
/// The expected text is `llvm-as -disable-verify | llvm-dis`'s.
#[test]
fn the_reader_drops_attributes_a_type_does_not_allow() {
    let source = "\
declare noalias signext align 8 i32 @f(i32 noalias align 8 swiftself, float range(i32 0, 5) inreg, <2 x ptr> align 8 nonnull)
declare noundef inreg noext \"s\" void @g(ptr captures(ret: address), ptr nofpclass(nan) zeroext nest)
define void @h(ptr %p) {
  call noundef inreg \"s\" void @g(ptr captures(ret: address) %p, ptr nest signext %p)
  %r = call noalias i32 @f(i32 nonnull 1, float inreg range(i32 0, 5) 0.0, <2 x ptr> align 8 zeroinitializer)
  ret void
}
";
    let mut module = parse_module(source).expect("parse");
    let bytes = write_bitcode(&mut module).expect("write");
    let printed = print_module(&read_bitcode(&bytes).expect("read"));
    for expected in [
        "declare signext i32 @f(i32 swiftself, float inreg, <2 x ptr> align 8)",
        "declare inreg noext \"s\" void @g(ptr, ptr nest)",
        "call inreg \"s\" void @g(ptr %p, ptr nest %p)",
        "call i32 @f(i32 1, float inreg 0.0",
    ] {
        assert!(printed.contains(expected), "{expected}\n{printed}");
    }
}

#[test]
fn a_string_attribute_with_a_nul_is_not_written() {
    // C++ writes a record that its own reader rejects ("Invalid attribute
    // group entry"): divergence D-0030.
    for attribute in [r#""a\00b""#, r#""a\00b"="c""#, r#""a"="b\00c""#] {
        let source = format!("define void @f() {attribute} {{\n  ret void\n}}\n");
        let mut module = parse_module(&source).expect("parses");
        verify_module(&module).expect("verifies");
        assert!(print_module(&module).contains(attribute));
        let error = write_bitcode(&mut module).expect_err("has no bitcode form");
        assert_eq!(
            error.message,
            format!("a string attribute with a NUL character has no bitcode form: {attribute}")
        );
    }
}
