//! Fuzz harnesses (rule R7): the llvm-as and llvm-dis code paths on arbitrary
//! input. A panic, a stack overflow, a hang or a broken round trip is a bug.
//!
//! The cargo-fuzz targets in `llvm-rs/fuzz/` call these functions, and
//! `tests/fuzz_regressions.rs` replays every file in
//! `llvm-rs/fuzz/regressions/<target>/` through them with the stable
//! toolchain. A crash, once fixed, stays fixed.

use std::collections::HashSet;

use llvm_rust_bitcode::{NUL_IN_ATTRIBUTE, read_bitcode, write_bitcode};
use llvm_rust_ir::{Module, parse_module, print_module, verify_module};

/// The fuzz targets, by name, for `cargo xtask fuzz` and the regression test.
pub const TARGETS: &[(&str, fn(&[u8]))] = &[
    ("assemble", assemble),
    ("disassemble", disassemble),
    ("roundtrip", roundtrip),
];

/// `llvm-as`: parse textual IR and verify it; print a module that verifies.
pub fn assemble(data: &[u8]) {
    let Some(module) = parse(data) else {
        return;
    };
    if verify_module(&module).is_ok() {
        let _ = print_module(&module);
    }
}

/// `llvm-dis`: read bitcode, verify it, and print whatever the reader
/// accepted, as llvm-dis does.
pub fn disassemble(data: &[u8]) {
    let Ok(module) = read_bitcode(data) else {
        return;
    };
    let _ = verify_module(&module);
    let _ = print_module(&module);
}

/// Round trips of a module that verifies:
/// - text: printing, parsing and printing again gives the same text;
/// - bitcode: after one write/read cycle (which may upgrade, for example the
///   data layout), another cycle changes nothing, and the result verifies.
///
/// A difference is a printer, parser, writer or reader bug. What the two
/// formats themselves lose is not: see [`comparable_text`] and
/// [`prints_two_nodes_alike`].
pub fn roundtrip(data: &[u8]) {
    let Some(mut module) = parse(data) else {
        return;
    };
    if verify_module(&module).is_err() {
        return;
    }
    let mut text = print_module(&module);
    let mut again = print_again(&text);
    if prints_two_nodes_alike(&mut module, &text) {
        // They are one node now, so the next text is the first to compare.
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
        bytes => bytes,
    };
    let mut first = read_back(bytes, "the parsed module");
    if let Err(errors) = verify_module(&first) {
        panic!("the module read back from bitcode does not verify: {errors:?}\n{text}");
    }
    let first_text = print_module(&first);
    let second = read_back(write_bitcode(&mut first), "the module read back once");
    let second_text = print_module(&second);
    assert!(
        second_text == first_text,
        "a second bitcode cycle changes the module\n--- first ---\n{first_text}\n--- second ---\n{second_text}"
    );
}

/// Parses `data` as textual IR; `None` if it is not UTF-8 (llvm-as-rust
/// rejects such input before parsing) or does not parse.
fn parse(data: &[u8]) -> Option<Module> {
    let text = core::str::from_utf8(data).ok()?;
    parse_module(text).ok()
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

/// Whether `text`, which is that of `module`, has two metadata nodes that
/// differ in nothing the text shows, in C++ LLVM either: `!DIBasicType()` and
/// `!DIBasicType(size: 0)`. Two equal nodes that are not uniqued are a bug,
/// not this.
fn prints_two_nodes_alike(module: &mut Module, text: &str) -> bool {
    let mut seen = HashSet::new();
    let repeats = text
        .lines()
        .filter_map(|line| line.strip_prefix('!')?.split_once(" = "))
        .filter(|(name, _)| name.bytes().all(|byte| byte.is_ascii_digit()))
        .map(|(_, node)| node)
        .filter(|node| !node.starts_with("distinct "))
        .any(|node| !seen.insert(node));
    repeats && {
        module.uniquify_metadata();
        print_module(module) == text
    }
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
    fn equal_nodes_that_are_not_uniqued_are_no_loss_of_the_text() {
        let alike = "!n = !{!0, !1}\n!0 = !DIBasicType(size: 0)\n!1 = !DIBasicType()\n";
        let mut module = parse(alike.as_bytes()).expect("parses");
        let text = print_module(&module);
        assert!(prints_two_nodes_alike(&mut module, &text));
        // Two names of one node, and two nodes that are distinct.
        let named = "!n = !{!0}\n!m = !{!0}\n!0 = distinct !{}\n!1 = distinct !{}\n";
        let mut module = parse(named.as_bytes()).expect("parses");
        let text = print_module(&module);
        assert!(!prints_two_nodes_alike(&mut module, &text));
        // A parser that forgets to unique its nodes.
        let twice = "!n = !{!0, !1}\n!0 = !{i32 1}\n!1 = !{i32 1}\n";
        let mut module = parse(twice.as_bytes()).expect("parses");
        let text = twice.replace("\n!0", "\n\n!0");
        assert!(!prints_two_nodes_alike(&mut module, &text));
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
