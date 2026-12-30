use std::env;
use std::fs;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::process::exit;

use llvm_rust_bitcode::{read_bitcode_named_for_print, read_bitcode_named_without_output};
use llvm_rust_ir::{Module, TEXT_TOO_LARGE, print_module_chunks};
use llvm_rust_tools::cli::{self, Spec};
use llvm_rust_tools::mmap_source::MappedSource;

const SPECS: &[Spec] = &[
    Spec::value("o"),
    Spec::flag("f"),
    Spec::flag("disable-output"),
];

const USAGE: &str = "OVERVIEW: llvm .bc -> .ll disassembler

USAGE: llvm-dis [options] [input bitcode]...

OPTIONS:
  -f            - Enable binary output on terminals
  -o <filename> - Override output filename
";

fn main() {
    let argv0 = env::args().next().unwrap_or_else(|| "llvm-dis".to_string());
    if let Err(message) = run(&argv0) {
        eprint!("{message}");
        exit(1);
    }
}

/// `std::io::Error` text without Rust's ` (os error N)` suffix, which is what
/// LLVM's `std::error_code::message()` prints.
fn io_message(error: &io::Error) -> String {
    let text = error.to_string();
    match text.find(" (os error ") {
        Some(index) => text[..index].to_string(),
        None => text,
    }
}

fn run(argv0: &str) -> Result<(), String> {
    let args = cli::parse(argv0, env::args().skip(1), SPECS, None)
        .map_err(|message| format!("{message}\n"))?;
    if args.help {
        print!("{USAGE}");
        return Ok(());
    }
    let output = args.value("o").unwrap_or("");
    let mut inputs = args.positionals.clone();
    if inputs.is_empty() {
        inputs.push("-".to_string());
    } else if inputs.len() > 1 && !output.is_empty() {
        return Err("error: output file name cannot be set for multiple input files\n".into());
    }
    let dont_print = args.flag("disable-output");
    let (last, earlier) = inputs.split_last().expect("at least one input");
    // Drop each earlier module before decoding the next, so only one is in
    // memory at a time.
    for input in earlier {
        drop(disassemble(argv0, input, output, dont_print)?);
    }
    // The last module is still alive at exit, so the kernel reclaims it
    // instead of a walk over the arena and every owned string (about 3% of
    // a disassembly).
    let _module = disassemble(argv0, last, output, dont_print)?;
    std::process::exit(0);
}

fn disassemble(argv0: &str, input: &str, output: &str, dont_print: bool) -> Result<Module, String> {
    let from_stdin = input == "-";
    let (owned, mapped) = if from_stdin {
        let mut bytes = Vec::new();
        io::stdin()
            .read_to_end(&mut bytes)
            .map_err(|error| format!("error: {input}: {}\n", io_message(&error)))?;
        (Some(bytes), None)
    } else {
        let mapped = MappedSource::open(Path::new(input))
            .map_err(|error| format!("error: {input}: {}\n", io_message(&error)))?;
        (None, Some(mapped))
    };
    let bytes = match &mapped {
        Some(mapped) => mapped.as_bytes(),
        None => owned.as_deref().expect("stdin bytes"),
    };
    let module_id = if from_stdin { "<stdin>" } else { input };
    let input_len = bytes.len();
    // `ExitOnErr` with the banner "<argv0>: error: ".
    let mut release = |consumed| {
        if let Some(mapped) = &mapped {
            mapped.release(consumed);
        }
    };
    let read = if dont_print {
        read_bitcode_named_without_output(bytes, Some(module_id), &mut release)
    } else {
        read_bitcode_named_for_print(bytes, Some(module_id), &mut release)
    };
    let mut module = read.map_err(|error| format!("{argv0}: error: {}\n", error.message))?;
    if module.source_filename.is_none() {
        module.source_filename = Some(module_id.to_string());
    }
    if let Some(summary) = module.summary.as_mut() {
        summary.set_single_module_path(module_id);
    }
    drop(mapped);
    drop(owned);
    if dont_print {
        return Ok(module);
    }

    let path = if !output.is_empty() {
        output.to_string()
    } else if from_stdin {
        "-".to_string()
    } else {
        cli::derive_output_name(input, ".bc", ".ll")
    };
    let sink: Box<dyn Write> = if path == "-" {
        Box::new(io::stdout())
    } else {
        Box::new(fs::File::create(&path).map_err(|error| format!("{}\n", io_message(&error)))?)
    };
    // The printer hands over text in chunks of about 64 KiB (a function, or
    // a run of globals or metadata nodes), so a buffer of the same size keeps
    // writes few without holding a large block of output in memory.
    let mut writer = BufWriter::with_capacity(64 * 1024, sink);
    let written = (|| -> io::Result<()> {
        writeln!(writer, "; ModuleID = '{module_id}'")?;
        print_module_chunks(&module, input_len, &mut |chunk| {
            writer.write_all(chunk.as_bytes())
        })?;
        writer.flush()
    })();
    if let Err(error) = &written
        && error.to_string() == TEXT_TOO_LARGE
    {
        // As with any fatal error, no output stays behind.
        drop(writer);
        if path != "-" && fs::metadata(&path).is_ok_and(|file| file.is_file()) {
            let _ = fs::remove_file(&path);
        }
        return Err(format!("{argv0}: error: {TEXT_TOO_LARGE}\n"));
    }
    written.map_err(|error| format!("{}\n", io_message(&error)))?;
    Ok(module)
}
