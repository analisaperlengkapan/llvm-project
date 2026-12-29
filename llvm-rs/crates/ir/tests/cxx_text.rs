//! What text the parser takes, and what it says about other text, as C++
//! llvm-as does.

use llvm_rust_ir::{parse_module, parse_module_bytes, print_module, verify_module};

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

/// `LLParser::parseMDNode` takes a node or its number, and
/// `LLParser::parseMetadata` no `null`.
#[test]
fn nodes_are_not_strings_or_values() {
    check_errors(&[
        ("! \"a\"\n", "expected integer", "\"a\""),
        ("!0 = !   \"a\"\n", "expected '{' here", "\"a\""),
        ("!0 = distinct !   \"a\"\n", "expected '{' here", "\"a\""),
        ("!x = !{!   \"a\"}\n", "expected integer", "\"a\"}"),
        (
            "@g = global i32 0, !foo !  \"a\"\n",
            "expected integer",
            "\"a\"",
        ),
        (
            "@g = global i32 0, !foo !\"a\"\n",
            "expected integer",
            "\"a\"",
        ),
        (
            "@g = global i32 0, !foo \"a\"\n",
            "expected '!' here",
            "\"a\"",
        ),
        (
            "@g = global i32 0, !foo null\n",
            "expected '!' here",
            "null",
        ),
        ("@g = global i32 0, !foo {}\n", "expected '!' here", "{}"),
        (
            "@g = global i32 0, !foo !DIArgList()\n",
            "expected metadata type",
            "!DIArgList()",
        ),
        (
            "declare !foo i32 1 void @f()\n",
            "expected '!' here",
            "i32 1 void @f(",
        ),
        (
            "define void @f() !dbg ! \"a\" {\n  ret void\n}\n",
            "expected integer",
            "\"a\" {",
        ),
        (
            "define void @f() {\n  ret void, !dbg ! \"a\"\n}\n",
            "expected integer",
            "\"a\"",
        ),
        ("!0 = !{! \"a\":}\n", "expected integer", "\"a\":}"),
        ("!0 = !{!\"a\":}\n", "expected integer", "\"a\":}"),
        (
            "!7 = !DISubrange(count: !\"a\":)\n",
            "expected integer",
            "\"a\":)",
        ),
        ("!0 = !{!1,}\n!1 = !{}\n", "expected metadata operand", "}"),
        (
            "!0 = !{!1, !4294967296}\n",
            "expected 32-bit integer (too large)",
            "4294967296}",
        ),
        (
            "!4294967296 = !{}\n",
            "expected 32-bit integer (too large)",
            "4294967296 = !",
        ),
        (
            "define void @f(i32 %y) {\n  #dbg_value(i32 %y, ! \"a\", !0, !0)\n  ret void\n}\n!0 = !{}\n",
            "expected integer",
            "\"a\", !0, !0)",
        ),
        (
            "define void @f(i32 %y) {\n  #dbg_value(i32 %y, !0, !\"a\", !0)\n  ret void\n}\n!0 = !{}\n",
            "expected integer",
            "\"a\", !0)",
        ),
        (
            "define void @f(i32 %y) {\n  #dbg_value(i32 %y, !0, null, !0)\n  ret void\n}\n!0 = !{}\n",
            "expected '!' here",
            "null, !0)",
        ),
        (
            "define void @f(i32 %y) {\n  #dbg_value(null, !0, !0, !0)\n  ret void\n}\n!0 = !{}\n",
            "expected metadata operand",
            "null, !0, !0, ",
        ),
        (
            "define void @f(i32 %y) {\n  #dbg_value(i32 %y, !0, !0, 1)\n  ret void\n}\n!0 = !{}\n",
            "expected '!' here",
            "1)",
        ),
        (
            "define void @f(i32 %y) {\n  #dbg_value(i32 %y, !0, !0, !0\n  ret void\n}\n!0 = !{}\n",
            "Expected ')' here",
            "ret void",
        ),
        (
            "define void @f(i32 %y) {\n  #dbg_value !0\n  ret void\n}\n!0 = !{}\n",
            "Expected '(' here",
            "!0",
        ),
        (
            "define void @f(i32 %y) {\n  #dbg_label(!0, !\"a\")\n  ret void\n}\n!0 = !{}\n",
            "expected integer",
            "\"a\")",
        ),
        (
            "define void @f(i32 %y) {\n  #dbg_assign(i32 %y, !0, !0, !0, null, !0, !0)\n  ret void\n}\n!0 = !{}\n",
            "expected metadata operand",
            "null, !0, !0)",
        ),
        (
            "declare void @llvm.x(metadata)\ndefine void @f(i32 %y) {\n  call void @llvm.x(metadata null)\n  ret void\n}\n!0 = !{}\n",
            "expected metadata operand",
            "null)",
        ),
        (
            "declare void @x()\ndefine void @f(i32 %y) {\n  call void @x() [ \"x\"(metadata null) ]\n  ret void\n}\n!0 = !{}\n",
            "expected metadata operand",
            "null) ]",
        ),
    ]);
}

/// The label of a field is one token with its `:`, so an error in it comes
/// before that of the token after it.
#[test]
fn labels_of_fields_come_before_their_values() {
    check_errors(&[
        (
            "!0 = !DILocation(line: 1, foo: +x)\n",
            "invalid field 'foo'",
            "foo: +x)",
        ),
        (
            "!0 = !DILocation(line: 1, line: +x)\n",
            "field 'line' cannot be specified more than once",
            "line: +x)",
        ),
        (
            "!0 = !DILocation(line: 1, scope: +x)\n",
            "bad payload format for nan literal",
            "+x)",
        ),
    ]);
}

/// `isValidElementType` of arrays, vectors, structs and pointers.
#[test]
fn types_in_types() {
    check_errors(&[
        (
            "@g = external global [2 x void]\n",
            "void type only allowed for function results",
            "void]",
        ),
        (
            "@g = external global [2 x label]\n",
            "invalid array element type",
            "label]",
        ),
        (
            "@g = external global [2 x token\n",
            "expected end of sequential type",
            "",
        ),
        (
            "@g = external global [2 x void ()]\n",
            "invalid array element type",
            "void ()]",
        ),
        (
            "@g = external global <2 x void\n",
            "void type only allowed for function results",
            "void",
        ),
        (
            "@g = external global <2 x { i32 }>\n",
            "invalid vector element type",
            "{ i32 }>",
        ),
        (
            "@g = external global <0 x metadata>\n",
            "zero element vector is illegal",
            "0 x metadata>",
        ),
        (
            "@g = external global <2 x [2 x i32]>\n",
            "invalid vector element type",
            "[2 x i32]>",
        ),
        (
            "%t = type opaque\n@g = external global <2 x %t>\n",
            "invalid vector element type",
            "%t>",
        ),
        (
            "@g = external global <2 x target(\"spirv.Image\")>\n",
            "invalid vector element type",
            "target(\"spirv.",
        ),
        (
            "@g = external global { i32, void }\n",
            "void type only allowed for function results",
            "void }",
        ),
        (
            "@g = external global { metadata }\n",
            "invalid element type for struct",
            "metadata }",
        ),
        (
            "@g = external global <{ i32, token, x }>\n",
            "invalid element type for struct",
            "token, x }>",
        ),
        (
            "@g = external global <{ i32 } ptr\n",
            "expected '>' at end of packed struct",
            "ptr",
        ),
        ("@g = external global opaque\n", "expected type", "opaque"),
        (
            "@g = external global { opaque }\n",
            "expected type",
            "opaque }",
        ),
        (
            "declare void @f(void*)\n",
            "pointers to void are invalid - use i8* instead",
            "*)",
        ),
        (
            "declare void @f(void addrspace(1)*)\n",
            "pointers to void are invalid; use i8* instead",
            "addrspace(1)*)",
        ),
        (
            "declare void @f(label*)\n",
            "basic block pointers are invalid",
            "*)",
        ),
        (
            "declare void @f(metadata*)\n",
            "pointer to this type is invalid",
            "*)",
        ),
        (
            "declare void @f(token addrspace(1)*)\n",
            "pointer to this type is invalid",
            "addrspace(1)*)",
        ),
        (
            "declare void @f(i32 addrspace(1))\n",
            "expected '*' in address space",
            ")",
        ),
    ]);
}

/// `FunctionType::isValidReturnType`.
#[test]
fn types_that_no_function_returns() {
    check_errors(&[
        (
            "declare metadata @f()\n",
            "invalid function return type",
            "metadata @f()",
        ),
        ("declare label\n", "invalid function return type", "label"),
        (
            "define void () @f() {\n",
            "invalid function return type",
            "void () @f() {",
        ),
        (
            "declare private metadata @f()\n",
            "invalid linkage for function declaration",
            "private metada",
        ),
        ("declare void\n", "expected function name", ""),
        ("declare void f()\n", "expected function name", "f()"),
        (
            "@g = external global metadata ()\n",
            "invalid function return type",
            "()",
        ),
        (
            "@g = external global label (i32)\n",
            "invalid function return type",
            "(i32)",
        ),
        (
            "@g = external global void () ()\n",
            "invalid function return type",
            "()",
        ),
        (
            "define void @f(ptr %p) {\n  call metadata %p()\n  ret void\na:\n  ret void\n}\n",
            "Invalid result type for LLVM function",
            "metadata %p()",
        ),
        (
            "define void @f(ptr %p) {\n  call label %p(i32 1)\n  ret void\na:\n  ret void\n}\n",
            "Invalid result type for LLVM function",
            "label %p(i32 1",
        ),
        (
            "define void @f(ptr %p) {\n  call label %p(i32 1\n  ret void\na:\n  ret void\n}\n",
            "expected ',' in argument list",
            "ret void",
        ),
        (
            "define void @f(ptr %p) {\n  call metadata asm \"\", \"\"()\n  ret void\na:\n  ret void\n}\n",
            "Invalid result type for LLVM function",
            "metadata asm \"",
        ),
        (
            "define void @f(ptr %p) {\n  call metadata () %p()\n  ret void\na:\n  ret void\n}\n",
            "invalid function return type",
            "() %p()",
        ),
        (
            "define void @f(ptr %p) {\n  invoke metadata %p() to label %a unwind label %a\n  ret void\na:\n  ret void\n}\n",
            "Invalid result type for LLVM function",
            "metadata %p() ",
        ),
        (
            "define void @f(ptr %p) {\n  invoke metadata %p() to label %a unwind x\n  ret void\na:\n  ret void\n}\n",
            "expected type",
            "x",
        ),
    ]);
}

/// `LLParser::parseStructDefinition`.
#[test]
fn definitions_of_types() {
    check_errors(&[
        (
            "%x = type i32\n%x = type i32\n",
            "redefinition of type",
            "%x = type i32",
        ),
        (
            "%x = type { i32 }\n%x = type opaque\n",
            "redefinition of type",
            "%x = type opaq",
        ),
        (
            "%x = type opaque\n%x = type { i32 }\n",
            "redefinition of type",
            "%x = type { i3",
        ),
        (
            "%0 = type i32\n%0 = type { i32 }\n",
            "redefinition of type",
            "%0 = type { i3",
        ),
        (
            "%x = type { %y }\n%y = type i32\n",
            "forward references to non-struct type",
            "%y = type i32",
        ),
        (
            "%x = type [2 x %x]\n",
            "non-struct types may not be recursive",
            "%x = type [2 x",
        ),
        (
            "%x = type void\n",
            "void type only allowed for function results",
            "void",
        ),
        ("%x = type { i32 }*\n", "expected top-level entity", "*"),
        (
            "%x = type <{ i32 }> ()\n",
            "expected top-level entity",
            "()",
        ),
        ("%x = type <2 x i32>*\n", "expected top-level entity", "*"),
        (
            "%x = type { i32 } { i32 }\n",
            "expected top-level entity",
            "{ i32 }",
        ),
        ("%x = type\n", "expected type", ""),
    ]);
}

/// The types that `getTypeString` spells: a named struct has its body.
#[test]
fn types_in_messages() {
    check_errors(&[
        (
            "%t = type <{ i32, {} }>\ndefine void @f(%t %p) {\n  call void %p()\n  ret void\n}\n",
            "'%p' defined with type '%t = type <{ i32, {} }>' but expected 'ptr'",
            "%p()",
        ),
        (
            "%t = type { %u, ptr }\n%u = type {}\ndefine void @f(%t %p) {\n  %x = add i32 %p, 1\n  ret void\n}\n",
            "'%p' defined with type '%t = type { %u, ptr }' but expected 'i32'",
            "%p, 1",
        ),
        (
            "%t = type { i8 }\ndefine void @f(ptr %p) {\n  %x = bitcast ptr %p to %t\n  ret void\n}\n",
            "invalid cast opcode for cast from 'ptr' to '%t = type { i8 }'",
            "ptr %p to %t",
        ),
        (
            "%t = type { i8 }\ndefine void @f(i32 %p) {\n  %x = insertvalue { %t } undef, i32 %p, 0\n  ret void\n}\n",
            "insertvalue operand and field disagree in type: 'i32' instead of '%t = type { i8 }'",
            "i32 %p, 0",
        ),
        (
            "define void @f(i32) {\n  call void %0()\n  ret void\n}\n",
            "'%0' defined with type 'i32' but expected 'ptr'",
            "%0()",
        ),
        (
            "define void @f(ptr %\"a b\") {\n  call addrspace(2) void %\"a b\"(i32 1)\n  ret void\n}\n",
            "'%a b' defined with type 'ptr' but expected 'ptr addrspace(2)'",
            "%\"a b\"(i32 1)",
        ),
        (
            "define void @f() {\n  br label %b\na:\n  %x = add i32 %p, 1\n  ret void\nb:\n  %p = add i64 1, 1\n  br label %a\n}\n",
            "instruction forward referenced with type 'i32'",
            "%p = add i64 1",
        ),
    ]);
}

/// `LLParser::parseTypeAndBasicBlock` and `parseBr`.
#[test]
fn branches_go_to_blocks() {
    for (instruction, message, at) in [
        (
            "br void",
            "void type only allowed for function results",
            "void",
        ),
        (
            "br i32 %y",
            "branch condition must have 'i1' type",
            "i32 %y",
        ),
        ("br i1 1", "expected ',' after branch condition", ""),
        (
            "br i1 1, label %a",
            "expected ',' after true destination",
            "",
        ),
        (
            "br label 0",
            "integer/byte constant must have integer/byte type",
            "0",
        ),
        (
            "br i1 1, i32 %y, label %a",
            "expected a basic block",
            "i32 %y",
        ),
        (
            "switch i32 %y, label %a [ i32 1, i32 2 ]",
            "expected a basic block",
            "i32 2",
        ),
        ("switch i32 %y, label %a [ i32 1, x ]", "expected type", "x"),
        (
            "indirectbr ptr null, [ label %a, void ]",
            "void type only allowed for function results",
            "void",
        ),
        (
            "invoke void @g() to label %a unwind i32 1",
            "expected a basic block",
            "i32 1",
        ),
    ] {
        let source = format!("declare void @g()\ndefine void @f(i32 %y) {{\n  {instruction}\n}}\n");
        check_errors(&[(&source, message, if at.is_empty() { "}" } else { at })]);
    }
}

/// Text that makes C++ fail an assertion.
#[test]
fn text_that_crashes_cxx() {
    check_errors(&[
        // divergence D-0038: C++ fails an assertion.
        (
            "@g = global double 0x1.8p\n",
            "invalid floating-point literal",
            "0x1.8p",
        ),
        (
            "@g = global float -nan(0x)\n",
            "invalid floating-point literal",
            "-nan(0x)",
        ),
        // divergence D-0039: C++ fails an assertion.
        (
            "!0 = !{!DIArgList()}\n",
            "DIArgList is only valid in function-local metadata",
            "()}",
        ),
        // divergence D-0040: C++ fails an assertion.
        (
            "@g = global i32 c \"ab\"\n",
            "constant expression type mismatch: got type '[2 x i8]' but expected 'i32'",
            "c \"ab\"",
        ),
        // divergence D-0041: C++ fails an assertion.
        (
            "define void @f() {\n  #dbg_label(!{}, !0)\n  ret void\n}\n!0 = !{}\n",
            "invalid debug location",
            "dbg_label",
        ),
        // divergence D-0044: C++ fails an assertion.
        (
            "declare void @g(metadata)\ndefine void @f() {\na:\n  call void @g(metadata !DIArgList(label %a))\n  ret void\n}\n",
            "a label cannot be metadata",
            "label %a",
        ),
        (
            "declare void @g(metadata)\ndefine void @f() {\na:\n  call void @g(metadata label %a)\n  ret void\n}\n",
            "a label cannot be metadata",
            "label %a",
        ),
        (
            "define void @f() {\na:\n  #dbg_value(label %a, !0, !DIExpression(), !0)\n  ret void\n}\n!0 = !{}\n",
            "a label cannot be metadata",
            "label %a",
        ),
        // divergence D-0047: C++ writes the number of another value.
        (
            "define void @f(i32 %x) {\na:\n  %y = freeze label %a\n  ret void\n}\n",
            "basic block used as a value",
            "%a\n  ret",
        ),
        (
            "define void @f(i1 %c) {\na:\n  %y = select i1 %c, label %a, label %a\n  ret void\n}\n",
            "basic block used as a value",
            "%a, label",
        ),
        (
            "define void @f() {\na:\n  br label %b\nb:\n  %y = phi label [ %a, %a ]\n  ret void\n}\n",
            "basic block used as a value",
            "%a, %a",
        ),
        (
            "define void @f() personality ptr null {\na:\n  resume label %a\n}\n",
            "basic block used as a value",
            "%a\n}",
        ),
        // C++ fails an assertion.
        (
            "define void @f() personality ptr null {\na:\n  br label %b\nb:\n  %y = cleanuppad within none [label %b]\n  ret void\n}\n",
            "basic block used as a value",
            "%b]",
        ),
        // C++ llvm-dis rejects the bitcode.
        (
            "define void @f() {\na:\n  br label %b\nb:\n  %y = va_arg label %b, i32\n  ret void\n}\n",
            "basic block used as a value",
            "%b, i32",
        ),
        // C++ rejects the module, as its entry block has a use.
        (
            "define void @f() {\n  %y = freeze label %0\n  ret void\n}\n",
            "basic block used as a value",
            "%0\n",
        ),
    ]);
}

/// C++ keeps a number of any width here, and this one has 129 bits.
#[test]
fn a_factor_of_more_than_128_bits_is_an_error() {
    let source = "!n = !{!0}\n!0 = !DIFixedPointType(kind: Rational, numerator: -170141183460469231731687303715884105729, denominator: 3)\n";
    let error = parse_module(source).expect_err(source);
    assert_eq!(error.message, "debug metadata value is too large");
}

/// divergence D-0048: C++ visits a constant again for each of its uses.
#[test]
fn aliases_and_constants_that_others_share() {
    let source = |target: &str, top: &str| {
        let mut source = format!("{target}\n");
        for level in 1..=60 {
            let below = level - 1;
            source.push_str(&format!(
                "@a{level} = alias i8, getelementptr (i8, ptr @a{below}, i64 ptrtoint (ptr @a{below} to i64))\n"
            ));
        }
        source.push_str(top);
        source
    };
    let errors = |source: &str| -> Vec<String> {
        let module = parse_module(source).expect(source);
        let errors = verify_module(&module).err().unwrap_or_default();
        errors.into_iter().map(|error| error.message).collect()
    };
    assert_eq!(errors(&source("@a0 = global i8 0", "")), [""; 0]);

    // The aliases near the target have all their errors, and each one after
    // that has one.
    let undefined = errors(&source("@a0 = external global i8", ""));
    assert!(
        (60..1 << 21).contains(&undefined.len()),
        "{}",
        undefined.len()
    );
    assert!(
        undefined
            .iter()
            .all(|error| error == "Alias must point to a definition")
    );

    // Two aliases of one alias: C++ takes this for a cycle, and so does Rust
    // while it has steps left.
    let twice = "@b = alias i8, ptr @a0\n@c = alias i8, ptr @b\n@d = alias i8, ptr @b\n\
                 @e = alias i8, getelementptr (i8, ptr @c, i64 ptrtoint (ptr @d to i64))\n";
    assert_eq!(
        errors(&format!("@a0 = global i8 0\n{twice}")),
        ["Aliases cannot form a cycle"]
    );
    // Each level meets the one below it twice, and all the errors there.
    let mut levels = String::from("@a0 = global i8 0\n");
    for level in 1..=1500 {
        let below = level - 1;
        levels.push_str(&format!(
            "@b{level} = alias i8, ptr @a{below}\n@c{level} = alias i8, ptr @a{below}\n\
             @a{level} = alias i8, getelementptr (i8, ptr @b{level}, i64 ptrtoint (ptr @c{level} to i64))\n"
        ));
    }
    let found = errors(&levels);
    assert!(
        found
            .iter()
            .all(|error| error == "Aliases cannot form a cycle")
    );
    assert!((4400..1 << 20).contains(&found.len()), "{}", found.len());
    assert_eq!(errors(&(levels + twice)).len(), found.len());

    // A long chain does not cost the aliases after it their errors, not even if
    // it starts at an alias that has two others below it.
    let mut chain = String::from(
        "@a0 = global i8 0\n@l = alias i8, ptr @a0\n@r = alias i8, ptr @a0\n\
         @k0 = alias i8, getelementptr (i8, ptr @l, i64 ptrtoint (ptr @r to i64))\n",
    );
    for level in 1..=2000 {
        let below = level - 1;
        chain.push_str(&format!(
            "@k{level} = alias i8, getelementptr (i8, ptr @k{below}, i64 1)\n"
        ));
    }
    assert_eq!(errors(&(chain + twice)), ["Aliases cannot form a cycle"]);
}

/// divergence D-0052: C++ reads the numbers of these arguments from behind the
/// end of an array.
#[test]
fn arguments_with_an_empty_name_have_numbers() {
    let source = "define i32 @f(i32 %\"\", i32 %\"\") {\n  %a = add i32 %0, %1\n  ret i32 %a\n}\n";
    let module = parse_module(source).expect(source);
    verify_module(&module).expect(source);
    let text = print_module(&module);
    assert!(text.contains("define i32 @f(i32 %0, i32 %1)"), "{text}");
}

/// divergence D-0051: C++ overflows the stack.
#[test]
fn an_alias_of_itself_with_an_offset() {
    let sources = [
        ("@a = alias i8, getelementptr (i8, ptr @a, i64 1)\n", 1),
        (
            "@a = alias i8, getelementptr (i8, ptr @b, i64 1)\n\
             @b = alias i8, getelementptr (i8, ptr @a, i64 1)\n",
            2,
        ),
    ];
    for (source, count) in sources {
        let module = parse_module(source).expect(source);
        let errors = verify_module(&module).expect_err(source);
        assert_eq!(errors.len(), count, "{errors:?}");
        for error in errors {
            assert_eq!(error.message, "Aliases cannot form a cycle");
        }
    }
}

/// divergence D-0042: the text of a type is up to 64 KiB of a message.
#[test]
fn long_types_in_messages() {
    let mut source = String::from("%t0 = type i32\n");
    for index in 0..60 {
        let next = index + 1;
        source.push_str(&format!(
            "%t{next} = type target(\"t\", %t{index}, %t{index})\n"
        ));
    }
    source.push_str(
        "define void @f() {\n  %p = freeze %t60 undef\n  call void %p()\n  ret void\n}\n",
    );
    let error = parse_module(&source).expect_err("no pointer");
    assert!(
        error.message.len() < (1 << 16) + 200,
        "{}",
        error.message.len()
    );
    assert!(
        error
            .message
            .starts_with("'%p' defined with type 'target(\"t\", ")
    );
    assert!(error.message.ends_with("' but expected 'ptr'"));
}

/// divergence D-0046: C++ llvm-dis writes this, and C++ llvm-as rejects it.
#[test]
fn the_address_of_a_numbered_block_of_a_function_above() {
    let source = "define void @f() {\n  br label %1\n\n1:                                                ; preds = %0\n  ret void\n}\n\ndefine ptr @g() {\n  ret ptr blockaddress(@f, %1)\n}\n";
    let printed = print_module(&parse_module(source).expect(source));
    assert!(printed.ends_with(source), "{printed}");
}

/// `writeDIFixedPointType` leaves out a factor of zero, and reads the numbers
/// as the encoding says.
#[test]
fn fixed_point_types() {
    let node = |rest: &str| {
        format!(
            "!0 = !DIFixedPointType(name: \"a\", size: 8, encoding: DW_ATE_signed_fixed, {rest})\n"
        )
    };
    for (written, printed) in [
        ("kind: Binary, factor: 0", "kind: Binary"),
        ("kind: Decimal", "kind: Decimal"),
        ("kind: Decimal, factor: -3", "kind: Decimal, factor: -3"),
        (
            "kind: Rational",
            "kind: Rational, numerator: 0, denominator: 0",
        ),
        // A number has as few bits as it needs without a sign, and then the
        // type gives it one.
        (
            "kind: Rational, numerator: 1, denominator: 5",
            "kind: Rational, numerator: -1, denominator: -3",
        ),
        (
            "kind: Rational, numerator: -5, denominator: -9223372036854775809",
            "kind: Rational, numerator: -5, denominator: -9223372036854775809",
        ),
    ] {
        let source = format!("!n = !{{!0}}\n{}", node(written));
        let module = parse_module(&source).expect(written);
        assert!(print_module(&module).ends_with(&node(printed)), "{written}");
    }
}
