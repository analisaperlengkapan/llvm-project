//! Text and bitcode round trips of modules that verify.
//! See `llvm_rust_tools::fuzz::roundtrip`.
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| llvm_rust_tools::fuzz::roundtrip(data));
