//! Parallel structural verification.
//!
//! Module-level tables are checked once, then function bodies are verified in
//! source order across worker threads. Error order matches the serial verifier.

use llvm_rust_ir::{
    FuncId, Module, VerifyError, verify_function_errors, verify_module, verify_module_globals,
    verify_module_tail,
};

pub fn verify_module_parallel(module: &Module) -> Result<(), Vec<VerifyError>> {
    let mut errors = verify_module_globals(module);
    let ids: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    let workers = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1)
        .min(3)
        .min(ids.len().max(1));
    if workers <= 1 || ids.len() <= 1 {
        for id in ids {
            errors.extend(verify_function_errors(module, id));
        }
        return verify_module_tail(module, errors);
    }
    let chunk = ids.len().div_ceil(workers);
    let results = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for chunk_ids in ids.chunks(chunk) {
            handles.push(scope.spawn(move || {
                chunk_ids
                    .iter()
                    .map(|&id| verify_function_errors(module, id))
                    .collect::<Vec<_>>()
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join())
            .collect::<Vec<_>>()
    });
    if results.iter().any(Result::is_err) {
        return verify_module(module);
    }
    for chunk in results.into_iter().flatten() {
        for function_errors in chunk {
            errors.extend(function_errors);
        }
    }
    verify_module_tail(module, errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use llvm_rust_ir::parse_module;

    #[test]
    fn parallel_verification_matches_serial() {
        let source = r#"
define i32 @f(i32 %x) {
entry:
  ret i32 %x
}
define i32 @g(i32 %x) {
entry:
  ret i32 %x
}
define i32 @h(i32 %x) {
entry:
  ret i32 %x
}
define i32 @i(i32 %x) {
entry:
  ret i32 %x
}
"#;
        let module = parse_module(source).expect("parse module");
        assert_eq!(verify_module_parallel(&module), verify_module(&module));
    }

    #[test]
    fn parallel_verification_keeps_error_order() {
        // The parser accepts this; the verifier rejects it, as in C++.
        let mut source = String::from("declare ptr @allocate() allocsize(5)\n");
        for index in 0..8 {
            source.push_str(&format!(
                "define void @f{index}() {{\nentry:\n  ret void\n}}\n"
            ));
        }
        let module = parse_module(&source).expect("parse module");
        assert_eq!(verify_module_parallel(&module), verify_module(&module));
    }
}
