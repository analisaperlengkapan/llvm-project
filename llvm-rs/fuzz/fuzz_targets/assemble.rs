//! llvm-as: parse textual IR, verify it, print it.
//! See `llvm_rust_tools::fuzz::assemble`.
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| llvm_rust_tools::fuzz::assemble(data));
