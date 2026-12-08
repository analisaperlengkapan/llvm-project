use std::env;
use std::fs;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::process::exit;

use llvm_rust_bitcode::read_bitcode_with_release;
use llvm_rust_ir::print_module_chunks;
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
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" => {
                output = Some(
                    args.next()
                        .ok_or_else(|| Error::io("missing argument to -o"))?,
                );
            }
            "-h" | "--help" => {
                println!("usage: llvm-dis-rust [input.bc] [-o output.ll]");
                return Ok(());
            }
            other if other.starts_with('-') => {
                return Err(Error::io(format!("unknown option `{other}`")));
            }
            other => input = Some(other.to_string()),
        }
    }

    let (owned, mapped) = match input {
        Some(ref path) => (None, Some(MappedSource::open(Path::new(path))?)),
        None => {
            let mut bytes = Vec::new();
            io::stdin().read_to_end(&mut bytes)?;
            (Some(bytes), None)
        }
    };
    let bytes = match &mapped {
        Some(mapped) => mapped.as_bytes(),
        None => owned.as_deref().expect("stdin bytes"),
    };
    let mut module = read_bitcode_with_release(bytes, |consumed| {
        if let Some(mapped) = &mapped {
            mapped.release(consumed);
        }
    })?;
    let module_id = input.as_deref().unwrap_or("<stdin>");
    if module.source_filename.is_none() {
        module.source_filename = Some(module_id.to_string());
    }
    if let Some(summary) = module.summary.as_mut() {
        summary.set_single_module_path(module_id);
    }
    drop(mapped);
    drop(owned);
    let mut writer: BufWriter<Box<dyn Write>> = BufWriter::with_capacity(
        1 << 20,
        match output.as_deref() {
            Some("-") | None => Box::new(io::stdout()),
            Some(path) => Box::new(fs::File::create(path)?),
        },
    );
    writeln!(writer, "; ModuleID = '{module_id}'")?;
    if module.source_filename.is_none()
        && module.data_layout.is_none()
        && module.target_triple.is_none()
        && module.has_body()
    {
        writer.write_all(b"\n")?;
    }
    print_module_chunks(&module, &mut |chunk| writer.write_all(chunk.as_bytes()))?;
    writer.flush()?;
    // The process is exiting; let the kernel reclaim the module allocations
    // instead of walking the arena and every owned string.
    std::process::exit(0);
}
