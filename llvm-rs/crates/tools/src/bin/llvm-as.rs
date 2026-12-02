use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::exit;

use llvm_rust_bitcode::{WriteOptions, write_bitcode_to_file, write_bitcode_with_options};
use llvm_rust_ir::{ParseOptions, parse_module_with_release, verify_module};
use llvm_rust_support::{Error, Result};
use llvm_rust_tools::mmap_source::MappedSource;

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        exit(1);
    }
}

fn run() -> Result<()> {
    let mut input = None;
    let mut output = None;
    let mut llvm19 = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" => {
                output = Some(
                    args.next()
                        .ok_or_else(|| Error::io("missing argument to -o"))?,
                );
            }
            "--llvm19" => llvm19 = true,
            "-h" | "--help" => {
                println!("usage: llvm-as-rust [--llvm19] [input.ll] [-o output.bc]");
                return Ok(());
            }
            other if other.starts_with('-') => {
                return Err(Error::io(format!("unknown option `{other}`")));
            }
            other => input = Some(other.to_string()),
        }
    }

    let (path, owned_source, mapped) = match input {
        Some(path) => {
            let mapped = MappedSource::open(Path::new(&path))?;
            (path, None, Some(mapped))
        }
        None => {
            let mut source = String::new();
            io::stdin().read_to_string(&mut source)?;
            ("<stdin>".to_string(), Some(source), None)
        }
    };
    let source = match &mapped {
        Some(mapped) => mapped
            .as_str()
            .map_err(|_| Error::io("source is not valid UTF-8"))?,
        None => owned_source.as_deref().expect("stdin source"),
    };

    let mut module = parse_module_with_release(
        source,
        ParseOptions {
            llvm19_compat: llvm19,
        },
        |consumed| {
            if let Some(mapped) = &mapped {
                mapped.release(consumed);
            }
        },
    )
    .map_err(|error| Error::parse(error.render(&path, source)))?;
    // Streaming pays a seek per block-size patch; keep small outputs in memory.
    let stream_output = source.len() >= 2 * 1024 * 1024;
    drop(mapped);
    drop(owned_source);
    if let Err(errors) = verify_module(&module) {
        for error in &errors {
            eprintln!("{}: {}", path, error.message);
        }
        return Err(Error::verify("module failed verification"));
    }
    let options = WriteOptions {
        llvm19_compat: llvm19,
    };
    match output.as_deref() {
        Some(path) if path != "-" && stream_output => {
            let file = fs::File::create(path)?;
            write_bitcode_to_file(&mut module, options, file)?;
        }
        Some(path) if path != "-" => {
            let bytes = write_bitcode_with_options(&mut module, options)?;
            fs::write(path, &bytes)?;
        }
        _ => {
            let bytes = write_bitcode_with_options(&mut module, options)?;
            io::stdout().write_all(&bytes)?;
        }
    }
    io::stdout().flush()?;
    // The process is exiting; let the kernel reclaim the module and output
    // allocations instead of walking hundreds of thousands of arena entries.
    std::process::exit(0);
}
