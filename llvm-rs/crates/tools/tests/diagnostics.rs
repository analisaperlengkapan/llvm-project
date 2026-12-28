//! What llvm-as reports for input it rejects: the text and the place, as C++
//! llvm-as prints them.

use std::io::Write;
use std::process::{Command, Stdio};

/// What is wrong, the module, and what C++ llvm-as prints (oracle at upstream
/// b2a02fa0943d).
const REJECTED: &[(&str, &str, &str)] = &[
    (
        "a call of a function that nothing declares",
        "define void @f() {\n  call void @g()\n  ret void\n}\n",
        "llvm-as: <stdin>:2:13: error: use of undefined value '@g'\n  call void @g()\n            ^\n",
    ),
    (
        "a call of a number that nothing defines",
        "define void @f() {\n  call void @0()\n  ret void\n}\n",
        "llvm-as: <stdin>:2:13: error: use of undefined value '@0'\n  call void @0()\n            ^\n",
    ),
    (
        "a value that nothing defines",
        "define ptr @f() {\n  ret ptr @3\n}\n",
        "llvm-as: <stdin>:2:11: error: use of undefined value '@3'\n  ret ptr @3\n          ^\n",
    ),
    (
        "the smallest name comes first",
        "@a = global [2 x ptr] [ptr @zz, ptr @aa]\ndefine void @f() {\n  call void @bb()\n  store ptr @3, ptr @2\n  ret void\n}\n",
        "llvm-as: <stdin>:1:37: error: use of undefined value '@aa'\n@a = global [2 x ptr] [ptr @zz, ptr @aa]\n                                    ^\n",
    ),
    (
        "then the smallest number",
        "define void @f() {\n  store ptr @10, ptr @9\n  ret void\n}\n",
        "llvm-as: <stdin>:2:22: error: use of undefined value '@9'\n  store ptr @10, ptr @9\n                     ^\n",
    ),
    (
        "an undefined personality",
        "define void @f() personality ptr @g { ret void }\n",
        "llvm-as: <stdin>:1:34: error: use of undefined value '@g'\ndefine void @f() personality ptr @g { ret void }\n                                 ^\n",
    ),
    (
        "an undefined ifunc resolver",
        "@t = ifunc void (), ptr @i\n",
        "llvm-as: <stdin>:1:25: error: use of undefined value '@i'\n@t = ifunc void (), ptr @i\n                        ^\n",
    ),
    (
        "an undefined aliasee",
        "@t = alias i32, ptr @i\n",
        "llvm-as: <stdin>:1:21: error: use of undefined value '@i'\n@t = alias i32, ptr @i\n                    ^\n",
    ),
    (
        "an undefined value in metadata",
        "!0 = !{ptr @g}\n",
        "llvm-as: <stdin>:1:12: error: use of undefined value '@g'\n!0 = !{ptr @g}\n           ^\n",
    ),
    (
        "an undefined no_cfi",
        "@g = global ptr no_cfi @f\n",
        "llvm-as: <stdin>:1:24: error: use of undefined value '@f'\n@g = global ptr no_cfi @f\n                       ^\n",
    ),
    (
        "an undefined callee of no_cfi",
        "define void @g() {\n  call void no_cfi @f()\n  ret void\n}\n",
        "llvm-as: <stdin>:2:20: error: use of undefined value '@f'\n  call void no_cfi @f()\n                   ^\n",
    ),
    (
        "an undefined dso_local_equivalent",
        "@h = global ptr @f\n@g = global ptr dso_local_equivalent @f\n",
        "llvm-as: <stdin>:2:38: error: unknown function 'f' referenced by dso_local_equivalent\n@g = global ptr dso_local_equivalent @f\n                                     ^\n",
    ),
    (
        "an undefined number in dso_local_equivalent",
        "@g = global ptr dso_local_equivalent @7\n",
        "llvm-as: <stdin>:1:38: error: unknown function '' referenced by dso_local_equivalent\n@g = global ptr dso_local_equivalent @7\n                                     ^\n",
    ),
    (
        "dso_local_equivalent of a variable",
        "@f = global i32 0\n@g = global ptr dso_local_equivalent @f\n",
        "llvm-as: <stdin>:2:38: error: expected a function, alias to function, or ifunc in dso_local_equivalent\n@g = global ptr dso_local_equivalent @f\n                                     ^\n",
    ),
    (
        "dso_local_equivalent of a later variable",
        "@g = global ptr dso_local_equivalent @f\n@f = global i32 0\n",
        "llvm-as: <stdin>:1:38: error: expected a function, alias to function, or ifunc in dso_local_equivalent\n@g = global ptr dso_local_equivalent @f\n                                     ^\n",
    ),
    (
        "dso_local_equivalent in another address space",
        "define void @f() addrspace(1) { ret void }\n@g = global ptr dso_local_equivalent @f\n",
        "llvm-as: <stdin>:2:17: error: constant expression type mismatch: got type 'ptr addrspace(1)' but expected 'ptr'\n@g = global ptr dso_local_equivalent @f\n                ^\n",
    ),
    (
        "a later dso_local_equivalent in another address space",
        "@g = global ptr addrspace(1) dso_local_equivalent @f\ndefine void @f() addrspace(1) { ret void }\n",
        "llvm-as: <stdin>:1:30: error: constant expression type mismatch: got type 'ptr' but expected 'ptr addrspace(1)'\n@g = global ptr addrspace(1) dso_local_equivalent @f\n                             ^\n",
    ),
    (
        "a callee of dso_local_equivalent in another address space",
        "define void @f() addrspace(1) { ret void }\ndefine void @g() {\n  call void dso_local_equivalent @f()\n  ret void\n}\n",
        "llvm-as: <stdin>:3:13: error: constant expression type mismatch: got type 'ptr addrspace(1)' but expected 'ptr'\n  call void dso_local_equivalent @f()\n            ^\n",
    ),
    (
        "a variable of another address space",
        "@g = addrspace(1) global i8 0\n@h = global ptr @g\n",
        "llvm-as: <stdin>:2:17: error: '@g' defined with type 'ptr addrspace(1)' but expected 'ptr'\n@h = global ptr @g\n                ^\n",
    ),
    (
        "a later variable of another address space",
        "define ptr @f() {\n  ret ptr @g\n}\n@g = addrspace(1) global i8 0\n",
        "llvm-as: <stdin>:4:26: error: forward reference and definition of global have different types\n@g = addrspace(1) global i8 0\n                         ^\n",
    ),
    (
        "a function of another address space",
        "define void @f() { ret void }\n@h = global ptr addrspace(2) @f\n",
        "llvm-as: <stdin>:2:30: error: '@f' defined with type 'ptr' but expected 'ptr addrspace(2)'\n@h = global ptr addrspace(2) @f\n                             ^\n",
    ),
    (
        "two address spaces for a later function",
        "@h = global ptr addrspace(2) @f\n@i = global ptr addrspace(1) @f\ndefine void @f() { ret void }\n",
        "llvm-as: <stdin>:2:30: error: '@f' defined with type 'ptr addrspace(2)' but expected 'ptr addrspace(1)'\n@i = global ptr addrspace(1) @f\n                             ^\n",
    ),
    (
        "a later function of another address space",
        "@h = global ptr addrspace(2) @f\ndefine void @f() { ret void }\n",
        "llvm-as: <stdin>:1:30: error: invalid forward reference to function 'f' with wrong type: expected 'ptr' but was 'ptr addrspace(2)'\n@h = global ptr addrspace(2) @f\n                             ^\n",
    ),
    (
        "a later number of another address space",
        "define void @f() {\n  call addrspace(4) void @0()\n  ret void\n}\ndeclare void @0()\n",
        "llvm-as: <stdin>:5:14: error: type of definition and forward reference of '@0' disagree: expected 'ptr' but was 'ptr addrspace(4)'\ndeclare void @0()\n             ^\n",
    ),
    (
        "a later alias of another address space",
        "@a = global ptr addrspace(1) @b\n@b = alias i8, ptr @c\n@c = global i8 0\n",
        "llvm-as: <stdin>:2:12: error: forward reference and definition of alias have different types\n@b = alias i8, ptr @c\n           ^\n",
    ),
    (
        "the function itself in another address space",
        "define ptr @f() addrspace(1) {\n  ret ptr @f\n}\n",
        "llvm-as: <stdin>:2:11: error: '@f' defined with type 'ptr addrspace(1)' but expected 'ptr'\n  ret ptr @f\n          ^\n",
    ),
    (
        "a callee of another address space",
        "declare i32 @g()\ndefine void @f() {\n  %v = call zeroext addrspace(1) i32 @g()\n  ret void\n}\n",
        "llvm-as: <stdin>:3:38: error: '@g' defined with type 'ptr' but expected 'ptr addrspace(1)'\n  %v = call zeroext addrspace(1) i32 @g()\n                                     ^\n",
    ),
    (
        "a callee that is a variable",
        "@f = addrspace(3) global i8 0\ndefine void @g() {\n  call void @f()\n  ret void\n}\n",
        "llvm-as: <stdin>:3:13: error: '@f' defined with type 'ptr addrspace(3)' but expected 'ptr'\n  call void @f()\n            ^\n",
    ),
    (
        "a callee of the program address space",
        "target datalayout = \"P1\"\ndeclare void @g() addrspace(0)\ndefine void @f() {\n  call void @g()\n  ret void\n}\n",
        "llvm-as: <stdin>:4:13: error: '@g' defined with type 'ptr' but expected 'ptr addrspace(1)'\n  call void @g()\n            ^\n",
    ),
    (
        "a later callee of another address space",
        "define void @caller() {\n  call addrspace(1) void @f()\n  ret void\n}\ndefine void @f() {\n  ret void\n}\n",
        "llvm-as: <stdin>:2:26: error: invalid forward reference to function 'f' with wrong type: expected 'ptr' but was 'ptr addrspace(1)'\n  call addrspace(1) void @f()\n                         ^\n",
    ),
    (
        "a personality of another address space",
        "@g = global i32 0\ndefine void @f() personality ptr addrspace(1) @g {\n  ret void\n}\n",
        "llvm-as: <stdin>:2:47: error: '@g' defined with type 'ptr' but expected 'ptr addrspace(1)'\ndefine void @f() personality ptr addrspace(1) @g {\n                                              ^\n",
    ),
    (
        "an operand bundle of another address space",
        "declare void @g()\ndefine void @f() {\n  call void @g() [ \"tag\"(ptr @later) ]\n  ret void\n}\ndeclare void @later() addrspace(1)\n",
        "llvm-as: <stdin>:3:30: error: invalid forward reference to function 'later' with wrong type: expected 'ptr addrspace(1)' but was 'ptr'\n  call void @g() [ \"tag\"(ptr @later) ]\n                             ^\n",
    ),
    (
        "an aliasee of another address space",
        "@f = addrspace(3) global i8 0\n@a = alias i8, ptr @f\n",
        "llvm-as: <stdin>:2:20: error: '@f' defined with type 'ptr addrspace(3)' but expected 'ptr'\n@a = alias i8, ptr @f\n                   ^\n",
    ),
    (
        "a callee that is a constant of another address space",
        "define void @f() {\n  call void getelementptr (i8, ptr addrspace(1) null, i64 1)()\n  ret void\n}\n",
        "llvm-as: <stdin>:2:13: error: constant expression type mismatch: got type 'ptr addrspace(1)' but expected 'ptr'\n  call void getelementptr (i8, ptr addrspace(1) null, i64 1)()\n            ^\n",
    ),
    (
        "metadata in metadata",
        "!0 = !{metadata !1}\n!1 = !{}\n",
        "llvm-as: <stdin>:1:8: error: invalid metadata-value-metadata roundtrip\n!0 = !{metadata !1}\n       ^\n",
    ),
    (
        "metadata null in metadata",
        "@g = global i32 0, !foo !{metadata null}\n",
        "llvm-as: <stdin>:1:27: error: invalid metadata-value-metadata roundtrip\n@g = global i32 0, !foo !{metadata null}\n                          ^\n",
    ),
    (
        "a metadata argument in metadata",
        "define void @g(ptr %p) {\n  call void @llvm.foo(metadata metadata !0)\n  ret void\n}\ndeclare void @llvm.foo(metadata)\n!0 = !{}\n",
        "llvm-as: <stdin>:2:32: error: invalid metadata-value-metadata roundtrip\n  call void @llvm.foo(metadata metadata !0)\n                               ^\n",
    ),
    (
        "a metadata string as a value",
        "@one = global fp128!\"text\"\n",
        "llvm-as: <stdin>:1:20: error: expected value token\n@one = global fp128!\"text\"\n                   ^\n",
    ),
    (
        "a metadata name as a value",
        "@one = global fp128 !name\n",
        "llvm-as: <stdin>:1:21: error: expected value token\n@one = global fp128 !name\n                    ^\n",
    ),
    (
        "a masked load aligned to 0",
        "define <2 x i8> @f(ptr %p, <2 x i1> %m) {\n  %r = call <2 x i8> @llvm.masked.load.v2i8.p0(ptr %p, i32 0, <2 x i1> %m, <2 x i8> undef)\n  ret <2 x i8> %r\n}\ndeclare <2 x i8> @llvm.masked.load.v2i8.p0(ptr, i32, <2 x i1>, <2 x i8>)\n",
        "LLVM ERROR: Invalid zero alignment argument\n",
    ),
    (
        "a masked store aligned to 3",
        "define void @f(ptr %p, <2 x i1> %m, <2 x i8> %v) {\n  call void @llvm.masked.store.v2i8.p0(<2 x i8> %v, ptr %p, i32 3, <2 x i1> %m)\n  ret void\n}\ndeclare void @llvm.masked.store.v2i8.p0(<2 x i8>, ptr, i32, <2 x i1>)\n",
        "LLVM ERROR: Invalid alignment argument\n",
    ),
    (
        "prefalign of 3",
        "define void @f() prefalign(3) { ret void }\n",
        "llvm-as: <stdin>:1:27: error: alignment is not a power of two\ndefine void @f() prefalign(3) { ret void }\n                          ^\n",
    ),
    (
        "prefalign without a parenthesis",
        "define void @f() prefalign 8 { ret void }\n",
        "llvm-as: <stdin>:1:28: error: expected '('\ndefine void @f() prefalign 8 { ret void }\n                           ^\n",
    ),
    (
        "an interrupt handler without its frame",
        "declare x86_intrcc void @f(ptr)\n",
        "llvm-as: assembly parsed, but does not verify as correct!\nCalling convention parameter requires byval\nptr @f\n",
    ),
    (
        "a kernel that returns",
        "declare amdgpu_kernel i32 @f()\n",
        "llvm-as: assembly parsed, but does not verify as correct!\nCalling convention requires void return type\nptr @f\n",
    ),
    (
        "a kernel with sret",
        "declare spir_kernel void @f(ptr sret(i32))\n",
        "llvm-as: assembly parsed, but does not verify as correct!\nCalling convention does not allow sret\nptr @f\n",
    ),
    (
        "a kernel with byref on the stack",
        "declare amdgpu_kernel void @f(ptr byref(i32))\n",
        "llvm-as: assembly parsed, but does not verify as correct!\nCalling convention disallows stack byref\nptr @f\n",
    ),
    (
        "a shader with inalloca",
        "declare amdgpu_cs void @f(ptr inalloca(i32))\n",
        "llvm-as: assembly parsed, but does not verify as correct!\nCalling convention disallows inalloca\nptr @f\n",
    ),
    (
        "a whole wave function without i1",
        "declare amdgpu_gfx_whole_wave void @f()\n",
        "llvm-as: assembly parsed, but does not verify as correct!\nCalling convention requires first argument to be i1\nptr @f\n",
    ),
    (
        "a variadic ptx kernel",
        "declare ptx_kernel void @f(...)\n",
        "llvm-as: assembly parsed, but does not verify as correct!\nCalling convention does not support varargs or perfect forwarding!\nptr @f\n",
    ),
    (
        "a variadic fastcc function",
        "declare fastcc void @f(...)\n",
        "llvm-as: assembly parsed, but does not verify as correct!\nCalling convention does not support varargs or perfect forwarding!\nptr @f\n",
    ),
    (
        "a three-way comparison of one bit",
        "define i1 @f(i8 %a, i8 %b) {\n  %r = call i1 @llvm.scmp.i1.i8(i8 %a, i8 %b)\n  ret i1 %r\n}\ndeclare i1 @llvm.scmp.i1.i8(i8, i8)\n",
        "llvm-as: assembly parsed, but does not verify as correct!\nresult type must be at least 2 bits wide\n  %r = call i1 @llvm.scmp.i1.i8(i8 %a, i8 %b)\n",
    ),
];

#[test]
fn errors_are_those_of_cxx_llvm_as() {
    let program = env!("CARGO_BIN_EXE_llvm-as-rust");
    let mut differences = String::new();
    for (what, source, expected) in REJECTED {
        let mut child = Command::new(program)
            .args(["-", "-o", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run llvm-as-rust");
        let mut stdin = child.stdin.take().expect("its input");
        stdin
            .write_all(source.as_bytes())
            .expect("write the module");
        drop(stdin);
        let output = child.wait_with_output().expect("wait for llvm-as-rust");
        let printed = String::from_utf8_lossy(&output.stderr).replace(program, "llvm-as");
        if output.status.code() != Some(1) || !output.stdout.is_empty() || printed != *expected {
            differences.push_str(&format!(
                "{what}: status {}\n--- expected\n{expected}--- printed\n{printed}",
                output.status
            ));
        }
    }
    assert!(differences.is_empty(), "{differences}");
}
