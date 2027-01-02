//! `llvm-rust-sweep`: the steps of `llvm-as-rust | llvm-dis-rust` on many
//! files in one process, for `cargo xtask sweep` (utils/rust-native/rn_sweep.py).
//!
//! Reads file names from standard input, one per line. For each it writes
//! `<status> <bytes>`, a line end, and that many bytes and a line end: with
//! status 0 the printed module, with status 1 the messages, and with status
//! 101 the message of a panic, which is a bug (rule R7).

use std::io::{self, BufWriter, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

use llvm_rust_bitcode::{read_bitcode, write_bitcode};
use llvm_rust_ir::{parse_module_bytes, print_module};
use llvm_rust_support::ErrorKind;
use llvm_rust_tools::diag::{render_fatal_usage, render_source_error};
use llvm_rust_tools::verify::{Verdict, upgrade_and_verify};

/// The tool name in messages: the sweep compares them with C++ llvm-as's.
const PROGRAM: &str = "llvm-as";

/// The module after a bitcode round trip, or the messages.
fn round_trip(path: &str) -> Result<String, Vec<u8>> {
    let source =
        std::fs::read(path).map_err(|error| format!("{PROGRAM}: {path}: error: {error}\n"))?;
    let mut module = parse_module_bytes(&source, true)
        .map_err(|error| render_source_error(PROGRAM, path, &source, &error))?;
    module.cache_metadata_liveness();
    match upgrade_and_verify(&mut module, PROGRAM, path) {
        Verdict::Valid(_) => {}
        Verdict::Invalid(message) | Verdict::Broken(message) => return Err(message.into()),
    }
    // `llvm-as` writes the index only when it has an entry or a flag
    // (`WriteOutputFile`).
    module.drop_index_with_no_entry_or_flag();
    let bitcode = write_bitcode(&mut module).map_err(|error| match error.kind {
        ErrorKind::FatalUsage => render_fatal_usage(&error),
        _ => format!("{error}\n"),
    })?;
    let module = read_bitcode(&bitcode).map_err(|error| format!("{error}\n"))?;
    Ok(print_module(&module))
}

fn main() -> io::Result<()> {
    let mut files = String::new();
    io::stdin().read_to_string(&mut files)?;
    // The report of a panic is in the output.
    std::panic::set_hook(Box::new(|_| {}));
    let mut output = BufWriter::new(io::stdout().lock());
    for path in files.lines() {
        let result = catch_unwind(AssertUnwindSafe(|| round_trip(path)));
        let (status, text) = match result {
            Ok(Ok(text)) => (0, text.into_bytes()),
            Ok(Err(message)) => (1, message),
            Err(panic) => {
                let message = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_string()));
                let message = message.unwrap_or_else(|| "panic".to_string());
                (101, message.into_bytes())
            }
        };
        writeln!(output, "{status} {}", text.len())?;
        output.write_all(&text)?;
        output.write_all(b"\n")?;
        // A file that ends the process must not take the results before it.
        output.flush()?;
    }
    Ok(())
}
