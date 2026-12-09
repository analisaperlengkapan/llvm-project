//! Fuzz harnesses (rule R7): the llvm-as and llvm-dis code paths on arbitrary
//! input. A panic, a stack overflow, a hang or a broken round trip is a bug.
//!
//! The cargo-fuzz targets in `llvm-rs/fuzz/` call these functions, and
//! `tests/fuzz_regressions.rs` replays every file in
//! `llvm-rs/fuzz/regressions/<target>/` through them with the stable
//! toolchain. A crash, once fixed, stays fixed.

use llvm_rust_bitcode::{read_bitcode, write_bitcode};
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
/// A difference is a printer, parser, writer or reader bug.
pub fn roundtrip(data: &[u8]) {
    let Some(mut module) = parse(data) else {
        return;
    };
    if verify_module(&module).is_err() {
        return;
    }
    let text = print_module(&module);
    let reparsed = parse_module(&text)
        .unwrap_or_else(|error| panic!("the printed module does not parse: {error}\n{text}"));
    let again = print_module(&reparsed);
    assert!(
        again == text,
        "printing the parsed output changes it\n--- first ---\n{text}\n--- second ---\n{again}"
    );

    let mut first = bitcode_cycle(&mut module, "the parsed module");
    if let Err(errors) = verify_module(&first) {
        panic!("the module read back from bitcode does not verify: {errors:?}\n{text}");
    }
    let first_text = print_module(&first);
    let second = bitcode_cycle(&mut first, "the module read back once");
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

/// Writes `module` to bitcode and reads it back; both must succeed for a
/// module that verifies.
fn bitcode_cycle(module: &mut Module, what: &str) -> Module {
    let bytes = write_bitcode(module)
        .unwrap_or_else(|error| panic!("writing {what} to bitcode fails: {error}"));
    read_bitcode(&bytes)
        .unwrap_or_else(|error| panic!("reading back {what} from bitcode fails: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
