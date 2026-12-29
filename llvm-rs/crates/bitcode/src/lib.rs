//! LLVM bitstream and bitcode support for the Track B Rust core.

#![forbid(unsafe_code)]

mod attrs;
pub mod bitstream;
pub mod reader;
pub mod writer;

pub use attrs::NUL_IN_ATTRIBUTE;
pub use reader::{
    read_bitcode, read_bitcode_named, read_bitcode_named_for_print,
    read_bitcode_named_without_output, read_bitcode_with_release,
};
pub use writer::{ANONYMOUS_FUNCTION, NO_VALUE_INFO, write_bitcode, write_bitcode_to_file};
