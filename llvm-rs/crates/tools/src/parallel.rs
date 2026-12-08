//! Parallel textual-IR parsing.
//!
//! LLVM modules conventionally place a large debug-metadata block after the
//! function bodies. The prefix and the metadata lines are independent, and
//! metadata chunks may reference numbers defined by another chunk.

use llvm_rust_ir::{
    Module, metadata_suffix_start, parse_metadata_chunk, parse_module, parse_prefix,
};
use llvm_rust_support::{Error, Result};

fn chunk_ranges(suffix: &str, workers: usize) -> Vec<(usize, usize)> {
    let mut starts = vec![0];
    for line in suffix.split_inclusive('\n') {
        let last = *starts.last().expect("start offset");
        starts.push(last + line.len());
    }
    let lines = starts.len() - 1;
    if lines == 0 {
        return Vec::new();
    }
    let workers = workers.min(lines).max(1);
    (0..workers)
        .map(|index| {
            (
                starts[index * lines / workers],
                starts[(index + 1) * lines / workers],
            )
        })
        .filter(|(start, end)| start < end)
        .collect()
}

/// Parses a module, splitting a trailing metadata block across worker threads.
///
/// Any split or merge failure falls back to the serial parser so diagnostics
/// and unsupported inputs keep their existing behavior.
pub fn parse_module_parallel(source: &str) -> Result<Module> {
    let Some(split) = metadata_suffix_start(source) else {
        return Ok(parse_module(source)?);
    };
    let suffix = &source[split..];
    let workers = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1)
        .min(3);
    let ranges = chunk_ranges(suffix, workers);
    if ranges.is_empty() {
        return Ok(parse_module(source)?);
    }
    let result = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(ranges.len());
        for (start, end) in ranges {
            let chunk = &suffix[start..end];
            handles.push(scope.spawn(move || parse_metadata_chunk(chunk)));
        }
        let prefix = parse_prefix(&source[..split]);
        let mut chunks = Vec::with_capacity(handles.len());
        for handle in handles {
            let chunk = handle
                .join()
                .map_err(|_| Error::parse("metadata parser thread panicked"))?;
            chunks.push(chunk?);
        }
        prefix?.merge_chunks_and_finish(&chunks)
    });
    match result {
        Ok(module) => Ok(module),
        Err(_) => Ok(parse_module(source)?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llvm_rust_bitcode::write_bitcode;
    use llvm_rust_ir::print_module;

    #[test]
    fn chunked_metadata_matches_serial_parser() {
        let source = r#"define i32 @f(i32 %x) {
entry:
  ret i32 %x
}
define i32 @g(i32 %x) {
entry:
  ret i32 %x
}
!0 = !{i32 7}
!1 = !DILocation(line: 3, column: 1, scope: !2)
!2 = distinct !DISubprogram(name: "f", scope: !3, file: !4, line: 1, type: !5, spFlags: DISPFlagDefinition)
!3 = !DIFile(filename: "a.rs", directory: "/tmp")
!4 = !DIFile(filename: "a.rs", directory: "/tmp")
!5 = !DISubroutineType(types: !6)
!6 = !{null}
!7 = !DILocation(line: 4, column: 2, scope: !2)
!llvm.module.flags = !{!0}
"#;
        let serial = parse_module(source).expect("serial parse");
        let parallel = parse_module_parallel(source).expect("parallel parse");
        assert_eq!(print_module(&parallel), print_module(&serial));
        let mut serial = serial;
        let mut parallel = parallel;
        assert_eq!(
            write_bitcode(&mut parallel).expect("parallel bitcode"),
            write_bitcode(&mut serial).expect("serial bitcode")
        );
    }
}
