//! What text the parser takes, and what it says about other text, as C++
//! llvm-as does.

use llvm_rust_ir::{parse_module, parse_module_bytes, print_module};

/// Checks the message for each source, and the text that it points at.
fn check_errors(cases: &[(&str, &str, &str)]) {
    for &(source, message, at) in cases {
        let error = parse_module(source).expect_err(source);
        assert_eq!(error.message, message, "{source}");
        let start = error.span.expect("a position").start as usize;
        let found = &source[start..];
        assert!(
            found.starts_with(at) && found.is_empty() == at.is_empty(),
            "{source}: {found}"
        );
    }
}

/// `LLLexer::SkipCComment` takes the byte after a `*` with it.
#[test]
fn an_even_number_of_stars_does_not_end_a_comment() {
    let print = |source| print_module(&parse_module(source).expect(source));
    let kept = print("/* a **/\n@a = global i32 0\n/* */\n@b = global i32 0\n");
    assert!(!kept.contains("@a") && kept.contains("@b"), "{kept}");
    for source in [
        "/**/ @a = global i32 0\n",
        "/* ***/ @a = global i32 0\n",
        "/*** /* **/ */ @a = global i32 0\n",
        "/* *\0*/ @a = global i32 0\n",
    ] {
        assert!(print(source).contains("@a = global i32 0"), "{source}");
    }
    for source in ["/***/ @a = global i32 0\n", "/*", "/* *", "/* **", "/* **/"] {
        check_errors(&[(source, "unterminated comment", "/*")]);
    }
}

/// An error of the lexer, and what the parser says about text that no token
/// starts with, are at that text. They used to be at the end of the source.
#[test]
fn errors_of_the_lexer_are_at_their_token() {
    check_errors(&[
        ("@a = global ptr @ ~\n", "expected value token", "@ ~"),
        ("%t = type { % }\n", "expected type", "% }"),
        ("$ = comdat any\n", "expected top-level entity", "$ "),
        ("$1 = comdat any\n", "expected top-level entity", "$1"),
        ("@a = global i32 0 ?\n", "expected top-level entity", "?"),
        ("@a = global i32 0 /\n", "expected top-level entity", "/"),
        ("@a = `\n", "expected 'global' or 'constant'", "`"),
        ("@a = global i32 #\n", "expected value token", "#"),
        ("@a = global i32 0, align `\n", "expected integer", "`"),
        ("!0 = !{!\"a\", &}\n", "expected metadata operand", "&"),
        (
            "define void @f() {\n  ret void\n`\n}\n",
            "expected instruction opcode",
            "`",
        ),
        (
            "define void @f() {\n  %x = add i32 1, ~\n  ret void\n}\n",
            "expected value token",
            "~",
        ),
        // The parser is at the next token when it finds these.
        ("!0 = !{}\n!0 = !{}\n?", "Metadata id is already used", "?"),
        // Those of the lexer itself come first.
        (
            "define void @f() {\n  call void @\"a\\00b\"()\n  ret void\n}\n",
            "NUL character is not allowed in names",
            "@\"a",
        ),
        (
            "@a = global ptr @\"b\n",
            "end of file in global variable name",
            "@\"b",
        ),
        (
            "$\"a = comdat any\n",
            "end of file in COMDAT variable name",
            "$\"a",
        ),
        ("!0 = !{!\"a}\n", "end of file in string constant", "\"a"),
        (
            "attributes #0 = { \"a\"=\"b }\n",
            "end of file in string constant",
            "\"b",
        ),
        ("@a = global i32 0 /* b\n", "unterminated comment", "/* b"),
        // But not when the parser fails before it gets there.
        ("@a = global foo @\"b\n", "expected type", "foo"),
    ]);
}

/// `LLLexer::LexUIntID`: a name that starts with a digit is a number, and
/// ends with it. One that has more than 32 bits loses the upper ones, which
/// is an error only when something else is wrong.
#[test]
fn numbers_that_name_things() {
    check_errors(&[
        ("%1a = type i32\n", "expected '=' after name", "a ="),
        (
            "@a\\b = global i32 0\n",
            "expected '=' in global variable",
            "\\b",
        ),
        (
            "@a = global ptr @99999999999\n",
            "invalid value number (too large)",
            "@99999999999",
        ),
        (
            "@a = global ptr @99999999999999999999\n",
            "constant bigger than 64 bits detected",
            "@99999999999999999999",
        ),
        (
            "@a = global i99999999 0\n",
            "bitwidth for integer or byte type out of range",
            "i99999999",
        ),
    ]);
    let source = "@4294967296 = global i32 0\n@4294967297 = global i32 1\n";
    let printed = print_module(&parse_module(source).expect(source));
    assert!(
        printed.contains("@0 = global i32 0\n@1 = global i32 1\n"),
        "{printed}"
    );
}

/// The colon of a label is right after its name.
#[test]
fn a_label_has_its_colon_right_after_it() {
    for name in ["a", "\"a\"", "0", "$a", "-1"] {
        parse_module(&format!("define void @f() {{\n{name}:\n  ret void\n}}\n")).expect(name);
        let source = format!("define void @f() {{\n{name} :\n  ret void\n}}\n");
        check_errors(&[(&source, "expected instruction opcode", name)]);
    }
}

/// A word that is no label ends where `LLLexer::LexIdentifier` ends it, and a
/// number where its digits do.
#[test]
fn words_and_numbers_need_no_space_between_them() {
    let print = |source: &str| print_module(&parse_module(source).expect(source));
    for (source, expected) in [
        ("@a = global i32-1\n", "global i32 -1\n"),
        (
            "@a = global [2x i8]zeroinitializer\n",
            "global [2 x i8] zeroinitializer\n",
        ),
        (
            "@a = global <2x i32> <i32-1, i32u0x2>\n",
            "global <2 x i32> <i32 -1, i32 2>\n",
        ),
        (
            "%t = type [2x{ i32 }]\n@a = global %t undef\n",
            "global [2 x { i32 }] undef",
        ),
        ("declare cc10 void @f()\n", "declare ghccc void @f()\n"),
        ("declare ccu0x10 void @f()\n", "declare swiftcc void @f()\n"),
    ] {
        assert!(
            print(source).contains(expected),
            "{source}: {}",
            print(source)
        );
    }
    check_errors(&[
        ("@a = global i32x 0\n", "expected value token", "x 0"),
        ("@a = global i32.5 0\n", "expected value token", ".5"),
        ("@a = global i32 1x\n", "expected top-level entity", "x"),
        (
            "@a = global [2xi32] undef\n",
            "expected 'x' after element count",
            "xi32",
        ),
        (
            "@a = global [-2 x i32] undef\n",
            "expected number in address space",
            "-2",
        ),
        (
            "@a = global i0 0\n",
            "bitwidth for integer or byte type out of range",
            "i0",
        ),
        ("declare ccx void @f()\n", "expected integer", "x void"),
        ("!0x = !{}\n", "expected integer", "0x"),
    ]);
    // A label takes all that is before its colon, but not a number.
    for label in [
        "i32-1", "1a", "0x1", "1.0", "-01", "u0x1", "...", "-", ".L", "1$",
    ] {
        let source =
            format!("define void @f() {{\n  br label %\"{label}\"\n{label}:\n  ret void\n}}\n");
        let module = parse_module(&source).expect(label);
        llvm_rust_ir::verify_module(&module).expect(label);
    }
    let numbered = "define void @f() {\n  br label %1\n001:\n  ret void\n}\n";
    llvm_rust_ir::verify_module(&parse_module(numbered).expect(numbered)).expect(numbered);
}

/// `u0x10` and `s0x10` are integers wherever one is read.
#[test]
fn hexadecimal_integers() {
    let print = |source: &str| print_module(&parse_module(source).expect(source));
    for (source, expected) in [
        ("@a = global i32 u0x10\n", "i32 16\n"),
        // The highest bit that is set is the sign.
        ("@a = global i32 s0x10\n", "i32 -16\n"),
        ("@a = global i32 s0x7\n", "i32 -1\n"),
        ("@a = global i8 u0x1F0\n", "i8 -16\n"),
        ("@a = global i64 s0x80000000\n", "i64 -2147483648\n"),
        ("@a = global i32 s0x0\n", "i32 0\n"),
        ("@a = global b8 u0x10\n", "b8 16\n"),
        // The low bits of a number that no type here holds.
        (
            "@a = global i32 u0x100000000000000000000000000000000005\n",
            "i32 5\n",
        ),
        (
            "@a = global i8 s0x100000000000000000000000000000000005\n",
            "i8 5\n",
        ),
        (
            "@a = global i8 -340282366920938463463374607431768211457\n",
            "i8 -1\n",
        ),
        ("@a = global [u0x2 x i32] undef\n", "[2 x i32]"),
        ("@a = global i32 0, align u0x10\n", "align 16\n"),
        ("@a = addrspace(u0x1) global i32 0\n", "addrspace(1)"),
        ("declare void @f(i4 range(i4 u0x0, 5))\n", "range(i4 0, 5)"),
        ("declare void @f(i4 range(i4 -00, 5))\n", "range(i4 0, 5)"),
        ("!n = !{! u0x0}\n!0 = !{i32 u0x5}\n", "!0 = !{i32 5}\n"),
        (
            "!0 = !DIEnumerator(name: \"a\", value: s0x10)\n!n = !{!0}\n",
            "value: -16)",
        ),
        (
            "!0 = !DIEnumerator(name: \"a\", value: u0x100000000000000000000000000000000)\n!n = !{!0}\n",
            "value: 340282366920938463463374607431768211456)",
        ),
        (
            "!0 = !DIEnumerator(name: \"a\", value: s0x100000000000000000000000000000000)\n!n = !{!0}\n",
            "value: -340282366920938463463374607431768211456)",
        ),
    ] {
        assert!(
            print(source).contains(expected),
            "{source}: {}",
            print(source)
        );
    }
    check_errors(&[
        ("@a = global i32 u0x\n", "expected value token", "u0x"),
        ("@a = global i32 u0x1g\n", "expected value token", "u0x1g"),
        ("@a = global i32 U0x1\n", "expected value token", "U0x1"),
        (
            "@a = global double u0x10\n",
            "integer/byte constant must have integer/byte type",
            "u0x10",
        ),
        (
            "@a = global [s0x2 x i32] undef\n",
            "expected number in address space",
            "s0x2",
        ),
        (
            "@a = global i32 0, align s0x8\n",
            "expected integer",
            "s0x8",
        ),
        // A zero has all the bits of its digits.
        (
            "declare void @f(i4 range(i4 u0x00, 5))\n",
            "integer is too large for the bit width of specified type",
            "u0x00",
        ),
        (
            "@a = global i32 true\n",
            "constant expression type mismatch: got type 'i1' but expected 'i32'",
            "true",
        ),
    ]);
}

/// The literals that `LLParser::parseValID` takes for a floating-point type.
#[test]
fn floating_point_literals() {
    let bits = |ty: &str, text: &str| {
        let source = format!("@a = global {ty} {text}\n");
        let printed = print_module(&parse_module(&source).expect(&source));
        printed[printed.find("@a").expect("a global")..].to_string()
    };
    for (ty, one, other) in [
        // The first four digits are the high bits, even of a short number.
        ("x86_fp80", "0xK1", "f0x00010000000000000000"),
        ("x86_fp80", "0xK3FFF8", "f0x3FFF0000000000000008"),
        // The first sixteen are the low ones, if there are so many.
        ("fp128", "0xL1", "f0x00000000000000010000000000000000"),
        ("fp128", "0xM00000000000000003FFF000000000000", "1.0"),
        ("ppc_fp128", "0xL3FF00000000000000000000000000000", "1.0"),
        ("half", "0xR3C00", "1.0"),
        ("float", "0x3FF0000000000000", "1.0"),
        ("float", "0x7FF4000000000000", "f0x7FA00000"),
        ("double", "+0x1.8p1", "3.0"),
    ] {
        assert_eq!(bits(ty, one), bits(ty, other), "{ty} {one}");
    }
    let lossy = "floating point constant invalid for type";
    let width = "float hex literal has incorrect number of bits";
    check_errors(&[
        ("@a = global float 0x3FF0000000000001\n", lossy, "0x3FF"),
        ("@a = global half 0x7FF0000000000001\n", lossy, "0x7FF"),
        ("@a = global i32 0x1\n", lossy, "0x1"),
        (
            "@a = global fp128 0x3FF0000000000000\n",
            "floating point constant does not have type 'fp128'",
            "0x3FF",
        ),
        ("@a = global double 0xH3C00\n", width, "0xH"),
        ("@a = global half f0x3C\n", width, "f0x3C"),
        (
            "@a = global i32 1.0\n",
            "floating-point constant invalid for type",
            "1.0",
        ),
        (
            "@a = global float 1.0e39\n",
            "floating-point constant overflowed type",
            "1.0e39",
        ),
        (
            "@a = global half 1.0e-400\n",
            "floating-point constant underflowed type",
            "1.0e-400",
        ),
        (
            "@a = global half 0xH13C00\n",
            "hexadecimal constant too large for half (16-bit)",
            "0xH13C00",
        ),
        ("@a = global double inf\n", "expected value token", "inf"),
        (
            "@a = global double -foo\n",
            "bad payload format for nan literal",
            "-foo",
        ),
        (
            "@a = global double +nan(0x1\n",
            "unclosed nan literal",
            "+nan",
        ),
        ("@a = global double +1\n", "expected value token", "+1"),
        // The `e` of an exponent without digits is another word.
        (
            "@a = global double 1.5e\n",
            "expected top-level entity",
            "e",
        ),
        // Too large for 64 bits, which is reported instead of another error.
        (
            "@a = global double 0x10000000000000001 ?\n",
            "constant bigger than 64 bits detected",
            "0x1",
        ),
    ]);
}

/// The `!` of a metadata string and the `c` of an array are tokens of their
/// own.
#[test]
fn a_string_may_stand_apart_from_its_prefix() {
    let print = |source: &str| print_module(&parse_module(source).expect(source));
    for space in [" ", "\n", " ; x\n\t", "/* \" */"] {
        let array = format!("@a = global [2 x i8] c{space}\"ab\"\n");
        assert!(print(&array).contains("c\"ab\""), "{array}");
        let node = format!("!0 = !{{!{space}\"a\", ! {{}}}}\n!n = !{{!0}}\n");
        assert!(print(&node).contains("!{!\"a\", !1}"), "{node}");
    }
    check_errors(&[
        (
            "@a = global [2 x i8] c \"ab\n",
            "end of file in string constant",
            "\"ab",
        ),
        ("!0 = !{! \"a\n", "end of file in string constant", "\"a"),
        (
            "@a = global [2 x i8] c /* ab\n",
            "unterminated comment",
            "/* ab",
        ),
        (
            "@a = c \"ab\"\n",
            "expected 'global' or 'constant'",
            "c \"ab\"",
        ),
        ("@a = global [2 x i8] c 1\n", "expected string", "1"),
    ]);
}

/// C++ makes a node when it has its operands: one that is written in another
/// is older than that, and a later node with its operands is the same node,
/// even if that one then turns out to refer to itself.
#[test]
fn nodes_in_nodes_are_older_than_a_cycle() {
    let source = include_str!("../../../tests/corpus/cyclic_inline_nodes.ll");
    let printed = print_module(&parse_module(source).expect("cycles"));
    assert_eq!(
        printed.trim(),
        "\
!n = !{!0, !2, !1, !3, !4, !4, !6}

!0 = !{!1, !1}
!1 = distinct !{!1}
!2 = !{}
!3 = distinct !{!3, !2}
!4 = !{!5, !6}
!5 = !{!6, !4}
!6 = distinct !{!6}"
    );
}

/// The bytes in a comment or a string need not be UTF-8.
#[test]
fn a_source_need_not_be_utf8() {
    let source = b"; \xff\xc3\n@a /* \xe9 */ = global [3 x i8] c\"\xff\xc3\xa9\"\n\
        @b = global i32 0 \"x\"=\"\xfe\"\n\
        !0 = !{!\"\xff\"}\n!1 = !{!\"\xfe\"}\n!2 = !{!\"\xff\"}\n!3 = !{!\"\\FE\"}\n\
        !n = !{!0, !1, !2, !3}\n";
    for keep_debug_info in [false, true] {
        let module = parse_module_bytes(source, keep_debug_info).expect("a module");
        assert_eq!(
            print_module(&module),
            "\
@a = global [3 x i8] c\"\\FF\\C3\\A9\"
@b = global i32 0 #0

attributes #0 = { \"x\"=\"\\FE\" }

!n = !{!0, !1, !0, !1}

!0 = !{!\"\\FF\"}
!1 = !{!\"\\FE\"}
"
        );
    }
    // Elsewhere such a byte starts no token. The position counts bytes.
    for (source, message, at) in [
        (
            &b"; \xff\n@a = \xff global i32 0\n"[..],
            "expected 'global' or 'constant'",
            9,
        ),
        (b"@a = global i32 0 \xe9\n", "expected top-level entity", 18),
        (
            b"@a = global i32 0 ; \xff\n@a = global i32 0\n",
            "redefinition of global '@a'",
            22,
        ),
    ] {
        let error = parse_module_bytes(source, false).expect_err(message);
        assert_eq!(error.message, message);
        assert_eq!(error.span.expect("a position").start, at, "{message}");
    }
}

/// `LLParser::parseMemoryAttr`.
#[test]
fn the_memory_attribute_is_read_token_by_token() {
    const KIND_OR_LOCATION: &str = "expected memory location (argmem, inaccessiblemem, errnomem) \
                                    or access kind (none, read, write, readwrite)";
    const KIND: &str = "expected access kind (none, read, write, readwrite)";
    for (args, message, at) in [
        ("(? argmem: read)", KIND_OR_LOCATION, "?"),
        ("(foo: read)", KIND_OR_LOCATION, "foo"),
        ("(read,)", KIND_OR_LOCATION, ")"),
        ("()", KIND_OR_LOCATION, ")"),
        ("(argmem: ?)", KIND, "?"),
        ("(argmem:)", KIND, ")"),
        ("(argmem read)", "expected ':' after location", "read"),
        ("(read write)", "unterminated memory attribute", "write"),
        ("(read ?)", "unterminated memory attribute", "?"),
        (
            "(argmem: read, none)",
            "default access kind must be specified first",
            ")",
        ),
        (
            "(target_mem1: read, target_mem: write)",
            "target memory default access kind must be specified first",
            ")",
        ),
        (" read", "expected '('", "read"),
    ] {
        check_errors(&[(&format!("declare void @f() memory{args}\n"), message, at)]);
    }
    for source in [
        "declare void @f() memory(read, target_mem: none, target_mem0:write)\n",
        "declare void @f() memory(none, read, argmem :readwrite)\n",
    ] {
        parse_module(source).expect(source);
    }
}
