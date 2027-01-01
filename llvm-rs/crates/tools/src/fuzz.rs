//! Fuzz harnesses (rule R7): the llvm-as and llvm-dis code paths on arbitrary
//! input. A panic, a stack overflow, a hang or a broken round trip is a bug.
//!
//! The cargo-fuzz targets in `llvm-rs/fuzz/` call these functions, and
//! `tests/fuzz_regressions.rs` replays every file in
//! `llvm-rs/fuzz/regressions/<target>/` through them with the stable
//! toolchain. A crash, once fixed, stays fixed.

use std::collections::HashSet;

use llvm_rust_bitcode::{
    ANONYMOUS_FUNCTION, NO_VALUE_INFO, NUL_IN_ATTRIBUTE, read_bitcode, write_bitcode,
};
use llvm_rust_ir::{
    Module, parse_module, parse_module_bytes, parse_module_without_debug_info_upgrade,
    print_module, print_module_within, verify_module,
};
use llvm_rust_support::{Error, ErrorKind};

use crate::parallel::parse_in_parts;

/// The fuzz targets, by name, for `cargo xtask fuzz` and the regression test.
pub const TARGETS: &[(&str, fn(&[u8]))] = &[
    ("assemble", assemble),
    ("disassemble", disassemble),
    ("roundtrip", roundtrip),
];

/// `llvm-as`: parse textual IR and verify it; print a module that verifies.
/// A metadata block that is parsed apart from the rest, as in a large module,
/// must not change the result.
pub fn assemble(data: &[u8]) {
    let module = parse(data);
    if let Ok(source) = core::str::from_utf8(data)
        && let Some(mut in_parts) = parse_in_parts(source)
    {
        let mut module = parse_module_without_debug_info_upgrade(source)
            .expect("only the parts of the module parse");
        assert!(
            has_same_entries(&in_parts, &module),
            "parsing the module in parts gives entries other ids"
        );
        assert_eq!(
            print_module_within(&in_parts, data.len()).ok(),
            print_module_within(&module, data.len()).ok(),
            "parsing the module in parts changes it"
        );
        assert!(
            write_bitcode(&mut in_parts).ok() == write_bitcode(&mut module).ok(),
            "parsing the module in parts changes its bitcode"
        );
    }
    let Some(module) = module else {
        return;
    };
    if verify_module(&module).is_ok() {
        let _ = print_module_within(&module, data.len());
    }
}

/// Whether the metadata, types and constants of two modules are the same, each
/// with the same id. Text and bitcode show other ids for few modules only,
/// such as those where uniquing finds equal cycles.
pub(crate) fn has_same_entries(a: &Module, b: &Module) -> bool {
    a.metadata == b.metadata
        && a.metadata_nodes == b.metadata_nodes
        && a.types.iter().eq(b.types.iter())
        && a.constants.iter().eq(b.constants.iter())
}

/// `llvm-dis`: read bitcode, verify it, and print whatever the reader
/// accepted, as llvm-dis does.
pub fn disassemble(data: &[u8]) {
    let Ok(module) = read_bitcode(data) else {
        return;
    };
    let _ = verify_module(&module);
    let _ = print_module_within(&module, data.len());
}

/// Round trips of a module that verifies:
/// - text: printing, parsing and printing again gives the same text;
/// - bitcode: after one write/read cycle (which may upgrade, for example the
///   data layout), another cycle changes nothing, and the result verifies.
///
/// A difference is a printer, parser, writer or reader bug. What the two
/// formats themselves lose is not: see [`comparable_text`],
/// [`prints_two_types_alike`] and [`declares_an_old_name`].
pub fn roundtrip(data: &[u8]) {
    let Some(mut module) = parse(data) else {
        return;
    };
    if verify_module(&module).is_err() {
        return;
    }
    // Divergence D-0053: such a text is left out.
    let Ok(mut text) = print_module_within(&module, data.len()) else {
        return;
    };
    let mut again = print_again(&text);
    if declares_an_old_name(&text) {
        text = again;
        again = print_again(&text);
    }
    if prints_two_types_alike(&text) {
        // They are one node now, which changes the numbers of the others: the
        // next text is the first to compare in full.
        assert!(
            without_nodes(&comparable_text(&again)) == without_nodes(&comparable_text(&text)),
            "printing the parsed output changes more than its nodes\n--- first ---\n{text}\n--- second ---\n{again}"
        );
        text = again;
        again = print_again(&text);
    }
    assert!(
        comparable_text(&again) == comparable_text(&text),
        "printing the parsed output changes it\n--- first ---\n{text}\n--- second ---\n{again}"
    );

    let bytes = match write_bitcode(&mut module) {
        // Divergence D-0030: bitcode ends such a string at its NUL.
        Err(error) if error.message.contains(NUL_IN_ATTRIBUTE) => return,
        // C++ llvm-as ends the same way.
        Err(error) if lacks_a_summary(&error) => return,
        bytes => bytes,
    };
    let mut first = read_back(bytes, "the parsed module");
    if let Err(errors) = verify_module(&first) {
        panic!("the module read back from bitcode does not verify: {errors:?}\n{text}");
    }
    let first_text = print_module(&first);
    // llvm-as writes a module summary only when its index has an entry or a
    // flag (`WriteOutputFile`); a summary that keeps only module hashes or
    // block counts is dropped by C++ as well, so the next cycle differs.
    if summary_is_left_out(&first) {
        return;
    }
    let bytes = match write_bitcode(&mut first) {
        // Reading bitcode gives every function an entry, with a summary or
        // not: an index without entries is written once, in C++ too.
        Err(error) if lacks_a_summary(&error) => return,
        bytes => bytes,
    };
    let second = read_back(bytes, "the module read back once");
    let second_text = print_module(&second);
    assert!(
        second_text == first_text,
        "a second bitcode cycle changes the module\n--- first ---\n{first_text}\n--- second ---\n{second_text}"
    );
}

/// Parses `data` as textual IR; `None` if it does not parse.
fn parse(data: &[u8]) -> Option<Module> {
    parse_module_bytes(data, false).ok()
}

/// Whether `llvm-as` would leave the summary out: an index is written only
/// when it has an entry or a flag, and flag 4 is reserved.
fn summary_is_left_out(module: &Module) -> bool {
    module
        .summary
        .as_ref()
        .is_some_and(|summary| summary.entries.is_empty() && summary.flags & !4 == 0)
}

/// Whether writing bitcode stopped at a function that the module's summary
/// does not cover, or at one without a name.
fn lacks_a_summary(error: &Error) -> bool {
    error.kind == ErrorKind::FatalUsage
        && (error.message.ends_with(NO_VALUE_INFO) || error.message == ANONYMOUS_FUNCTION)
}

fn print_again(text: &str) -> String {
    let module = parse_module(text)
        .unwrap_or_else(|error| panic!("the printed module does not parse: {error}\n{text}"));
    print_module(&module)
}

/// `text` without the two things that textual IR does not keep, in C++ LLVM
/// either:
/// - a `; preds = ` comment lists the predecessors in the order of the uses
///   of the block, which only `uselistorder` lines keep. The names are sorted
///   here; the differential check compares their order with C++;
/// - an x87 pseudo-infinity prints as `snan(0x0)`, which reads back as the
///   signalling NaN with the smallest payload that is not 0.
fn comparable_text(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        match predecessors(line) {
            Some((label, names)) => {
                let mut names: Vec<&str> = names.split(", ").collect();
                names.sort_unstable();
                result.push_str(label);
                result.push_str(&names.join(", "));
                result.push('\n');
            }
            None => result.push_str(line),
        }
    }
    result.replace("snan(0x0)", "snan(0x2000000000000000)")
}

/// Splits the first line of a block before the names of its predecessors.
fn predecessors(line: &str) -> Option<(&str, &str)> {
    // `"` inside a quoted name is written `\22`.
    let label = match line.strip_prefix('"') {
        Some(quoted) => quoted.find('"')? + 2,
        None => line.find(':')?,
    };
    let comment = line[label..].strip_prefix(':')?.trim_start_matches(' ');
    let names = comment.strip_prefix("; preds = ")?;
    let (head, _) = line.split_at(line.len() - names.len());
    Some((head, names.trim_end_matches('\n')))
}

/// Whether `text`, a printed module, declares a function with a name that the
/// parser upgrades. The parser upgrades a name first and derives it from the
/// types then, in C++ LLVM too, so a wrong name of `bfdot` can become an old
/// one, which the next parser upgrades. No other old name is derived from
/// types that an intrinsic has today.
fn declares_an_old_name(text: &str) -> bool {
    text.lines()
        .filter(|line| line.starts_with("declare "))
        .filter_map(|line| line.split_once(" @llvm.")?.1.split_once('('))
        .filter_map(|(name, _)| {
            let name = name
                .strip_prefix("arm.")
                .or(name.strip_prefix("aarch64."))?;
            name.strip_prefix("neon.bfdot.")
        })
        .any(|types| matches!(types, "v2f32.v8i8" | "v4f32.v16i8"))
}

/// Whether `text` has two debug-info types that differ in nothing it shows, in
/// C++ LLVM either: `!DIBasicType()` and `!DIBasicType(size: 0)`, or one with
/// such a base type and one with the other. Other nodes that look alike and
/// are not one are a bug.
fn prints_two_types_alike(text: &str) -> bool {
    let mut seen = HashSet::new();
    nodes(text)
        .filter(|node| {
            let kind = node
                .strip_prefix("!DI")
                .and_then(|node| node.split_once('('));
            kind.is_some_and(|(kind, _)| kind.ends_with("Type"))
        })
        .any(|node| !seen.insert(node))
}

/// The numbered metadata nodes of a module, without their numbers.
fn nodes(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter_map(node)
}

fn node(line: &str) -> Option<&str> {
    let (number, node) = line.strip_prefix('!')?.split_once(" = ")?;
    let is_number = number.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then_some(node)
}

/// `text` without the numbered metadata nodes and the numbers of the uses.
fn without_nodes(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for line in text.lines().filter(|line| node(line).is_none()) {
        let mut parts = line.split('!');
        result.push_str(parts.next().unwrap_or_default());
        for part in parts {
            result.push('!');
            result.push_str(part.trim_start_matches(|digit: char| digit.is_ascii_digit()));
        }
        result.push('\n');
    }
    result
}

fn read_back(bytes: llvm_rust_support::Result<Vec<u8>>, what: &str) -> Module {
    let bytes = bytes.unwrap_or_else(|error| panic!("writing {what} to bitcode fails: {error}"));
    read_bitcode(&bytes)
        .unwrap_or_else(|error| panic!("reading back {what} from bitcode fails: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_compared_without_what_textual_ir_loses() {
        let first = "b:   ; preds = %c, %a, %\"x ; preds = y\"\n  @a = x86_fp80 +snan(0x0)\n";
        let second = "b:   ; preds = %a, %\"x ; preds = y\", %c\n  @a = x86_fp80 +snan(0x0)\n";
        assert_eq!(comparable_text(first), comparable_text(second));
        let first = "\"b ; preds = %y, %x\":   ; preds = %c, %a\n";
        let second = "\"b ; preds = %x, %y\":   ; preds = %c, %a\n";
        assert_ne!(comparable_text(first), comparable_text(second));
        let first = "b:   ; preds = %c, %a\n  ret void\n";
        let second = "b:   ; preds = %a, %c\n  ret void\n";
        assert_eq!(comparable_text(first), comparable_text(second));
        for other in [
            "b:   ; preds = %a, %d\n  ret void\n",
            "b:   ; preds = %a\n  ret void\n",
            "b:   ; preds = %a, %c\n  ret void",
            "c:   ; preds = %a, %c\n  ret void\n",
        ] {
            assert_ne!(comparable_text(first), comparable_text(other), "{other}");
        }
    }

    #[test]
    fn a_name_can_become_an_old_one() {
        let source =
            "declare <2 x float> @llvm.arm.neon.bfdot.x(<2 x float>, <8 x i8>, <8 x i8>)\n";
        let text = print_module(&parse(source.as_bytes()).expect("parses"));
        assert!(text.contains("@llvm.arm.neon.bfdot.v2f32.v8i8("), "{text}");
        assert!(declares_an_old_name(&text));
        // The next parser upgrades it, and that is the end of it.
        let again = print_again(&text);
        assert!(again.contains("@llvm.arm.neon.bfdot.v2f32.v4bf16("));
        assert!(!declares_an_old_name(&again));
        roundtrip(source.as_bytes());
        assert!(!declares_an_old_name(
            "declare void @f()\ndeclare void @llvm.arm.neon.bfmmla(<4 x float>)\n"
        ));
    }

    #[test]
    fn only_types_can_look_alike() {
        let alike = "!n = !{!0, !1}\n!0 = !DIBasicType(size: 0)\n!1 = !DIBasicType()\n";
        let module = parse(alike.as_bytes()).expect("parses");
        assert!(prints_two_types_alike(&print_module(&module)));
        roundtrip(alike.as_bytes());
        for text in [
            // Two names of one node, and two nodes that are distinct.
            "!n = !{!0}\n!m = !{!0}\n!0 = distinct !{}\n!1 = distinct !{}\n",
            // A parser that forgets to unique its nodes.
            "!n = !{!0, !1}\n!0 = !{i32 1}\n!1 = !{i32 1}\n",
            "!0 = distinct !DICompositeType(size: 1)\n!1 = distinct !DICompositeType(size: 1)\n",
        ] {
            assert!(!prints_two_types_alike(text), "{text}");
        }
    }

    #[test]
    fn a_change_outside_the_nodes_is_seen() {
        let first = "define void @f() !dbg !7 {\n!n = !{!0, !1}\n!0 = !{}\n!1 = !{}\n";
        let second = "define void @f() !dbg !6 {\n!n = !{!0, !0}\n!0 = !{}\n";
        assert_eq!(without_nodes(first), without_nodes(second));
        let other = "define void @g() !dbg !7 {\n!n = !{!0, !1}\n!0 = !{}\n";
        assert_ne!(without_nodes(first), without_nodes(other));
        let other = "define void @f() {\n!n = !{!0, !1}\n!0 = !{}\n";
        assert_ne!(without_nodes(first), without_nodes(other));
    }

    #[test]
    fn harnesses_accept_valid_and_invalid_input() {
        let valid = b"define i32 @f(i32 %x) {\n  %y = add i32 %x, 1\n  ret i32 %y\n}\n";
        for (_, harness) in TARGETS {
            harness(valid);
            harness(b"");
            harness(b"\xff\xfe not utf-8");
            harness(b"define void @f( {");
        }
        let mut module = parse(valid).expect("valid IR parses");
        disassemble(&write_bitcode(&mut module).expect("write"));
    }
}
