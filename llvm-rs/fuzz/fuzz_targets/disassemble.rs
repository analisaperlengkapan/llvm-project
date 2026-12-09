//! llvm-dis: read bitcode, verify it, print it.
//! See `llvm_rust_tools::fuzz::disassemble`.
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| llvm_rust_tools::fuzz::disassemble(data));
