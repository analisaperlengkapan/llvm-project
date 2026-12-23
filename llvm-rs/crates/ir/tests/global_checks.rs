//! `Verifier::visitGlobalVariable` on the variables LLVM gives a meaning and
//! on types that no variable may have, with what C++ llvm-as prints.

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
    output
}

#[test]
fn global_variable_messages_match_cxx() {
    for (source, expected) in REJECTED {
        assert_eq!(verify(source), *expected, "{source}");
    }
}

#[test]
fn valid_global_variables_verify() {
    for source in ACCEPTED {
        assert_eq!(verify(source), "", "{source}");
    }
}

#[test]
fn a_variable_has_to_fit_its_address_space() {
    let source =
        "target datalayout = \"p1:32:32:32:16\"\n@a = external addrspace(1) global [65536 x i8]\n";
    assert_eq!(
        verify(source),
        "Global variable is too large to fit into the address space\nptr addrspace(1) @a\n"
    );
}

#[rustfmt::skip]
const REJECTED: &[(&str, &str)] = &[
    (
        "@llvm.global_ctors = appending global [1 x { i32, ptr, i8 }] [{ i32, ptr, i8 } { i32 1, ptr null, i8 0 }]\n",
        "wrong type for intrinsic global variable\nptr @llvm.global_ctors\n",
    ),
    (
        "@llvm.global_dtors = appending global [1 x { i32, ptr }] [{ i32, ptr } { i32 1, ptr null }]\n",
        "the third field of the element type is mandatory, specify ptr null to migrate from the obsoleted 2-field form\n",
    ),
    (
        "target datalayout = \"P1\"\n@llvm.global_ctors = appending global [1 x { i32, ptr, ptr }] [{ i32, ptr, ptr } { i32 1, ptr null, ptr null }]\n",
        "wrong type for intrinsic global variable\nptr @llvm.global_ctors\n",
    ),
    (
        "@llvm.global_ctors = appending global [1 x { i64, ptr, ptr }] zeroinitializer\n",
        "wrong type for intrinsic global variable\nptr @llvm.global_ctors\n",
    ),
    (
        "@llvm.global_ctors = appending global [1 x ptr] zeroinitializer\n",
        "wrong type for intrinsic global variable\nptr @llvm.global_ctors\n",
    ),
    (
        "@llvm.global_ctors = global [1 x { i32, ptr, ptr }] zeroinitializer\n",
        "invalid linkage for intrinsic global variable\nptr @llvm.global_ctors\n",
    ),
    (
        "@llvm.used = global [1 x ptr] [ptr @a]\n@a = global i8 0\n",
        "invalid linkage for intrinsic global variable\nptr @llvm.used\n",
    ),
    (
        "@llvm.global_ctors = appending global [1 x { i32, ptr, ptr }] zeroinitializer\n@a = global ptr @llvm.global_ctors\n",
        "invalid uses of intrinsic global variable\nptr @llvm.global_ctors\n",
    ),
    (
        "@llvm.used = appending global [1 x ptr] [ptr @a]\n@a = global i8 0\ndefine ptr @f() {\n  ret ptr @llvm.used\n}\n",
        "invalid uses of intrinsic global variable\nptr @llvm.used\n",
    ),
    (
        "@llvm.compiler.used = appending global [1 x i32] [i32 1]\n",
        "wrong type for intrinsic global variable\nptr @llvm.compiler.used\n",
    ),
    (
        "@llvm.used = appending global [1 x ptr] zeroinitializer\n",
        "wrong initializer for intrinsic global variable\n[1 x ptr] zeroinitializer\n",
    ),
    (
        "@llvm.used = appending global [2 x ptr] [ptr @a, ptr null]\n@a = global i8 0\n",
        "invalid llvm.used member\nptr null\n",
    ),
    (
        "@llvm.used = appending global [1 x ptr] [ptr getelementptr (i8, ptr @a, i64 1)]\n@a = global i8 0\n",
        "invalid llvm.used member\nptr getelementptr (i8, ptr @a, i64 1)\n",
    ),
    (
        "@llvm.compiler.used = appending global [1 x ptr] [ptr @0]\n@0 = global i8 0\n",
        "members of llvm.compiler.used must be named\nptr @0\n",
    ),
    (
        "@llvm.used = appending global [1 x ptr] [ptr @0]\ndeclare void @0()\n",
        "members of llvm.used must be named\nptr @0\n",
    ),
    (
        "@a = external global <vscale x 4 x i32>\n",
        "Globals cannot contain scalable types\nptr @a\n",
    ),
    (
        "@a = external global [2 x { <vscale x 2 x i64> }]\n",
        "Globals cannot contain scalable types\nptr @a\n",
    ),
    (
        "@a = external global target(\"aarch64.svcount\")\n",
        "Globals cannot contain scalable types\nptr @a\n",
    ),
];

#[rustfmt::skip]
const ACCEPTED: &[&str] = &[
    "@llvm.used = appending global [3 x ptr] [ptr @a, ptr @f, ptr addrspacecast (ptr addrspace(1) @b to ptr)]\n@a = alias i8, ptr @c\n@c = global i8 0\n@b = addrspace(1) global i8 0\ndeclare void @f()\n",
    "@llvm.used = external global [1 x ptr]\n",
    "target datalayout = \"p1:32:32\"\n@a = external addrspace(1) global [4294967295 x i8]\n",
    "target datalayout = \"p1:32:32:32:16\"\n@a = external addrspace(1) global [65535 x i8]\n",
    "@llvm.global_ctors = appending global [0 x { i32, ptr, ptr }] zeroinitializer\n",
];
