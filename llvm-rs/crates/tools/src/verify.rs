//! Parallel structural verification.
//!
//! Module-level tables are checked once, then function bodies are verified in
//! source order across worker threads. Error order matches the serial verifier.

use llvm_rust_ir::{
    DebugInfoUpgrade, FuncId, Module, VerifyError, verify_functions_errors, verify_module,
    verify_module_globals, verify_module_tail,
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
        for function_errors in verify_functions_errors(module, &ids) {
            errors.extend(function_errors);
        }
        return verify_module_tail(module, errors);
    }
    let chunk = ids.len().div_ceil(workers);
    let results = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for chunk_ids in ids.chunks(chunk) {
            handles.push(scope.spawn(move || verify_functions_errors(module, chunk_ids)));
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

/// What llvm-as says about a parsed module.
pub enum Verdict {
    /// The module is valid; the warnings about debug info it dropped.
    Valid(String),
    /// llvm-as prints this and exits with status 1.
    Invalid(String),
    /// llvm-as prints this and aborts.
    Broken(String),
}

/// The checks of llvm-as after parsing: LLParser runs `UpgradeDebugInfo` at
/// the end of the module, unless llvm-as is given `-disable-verify`, and
/// llvm-as then verifies the result. `program` and `buffer` name the tool and
/// the input in messages.
pub fn upgrade_and_verify(module: &mut Module, program: &str, buffer: &str) -> Verdict {
    let mut warnings = String::new();
    match module.upgrade_debug_info(verify_module_parallel) {
        DebugInfoUpgrade::Verified => return Verdict::Valid(warnings),
        DebugInfoUpgrade::Unchanged => {}
        DebugInfoUpgrade::Broken(errors) => {
            let mut message = verifier_messages(&errors);
            message.push_str("LLVM ERROR: Broken module found, compilation aborted!\n");
            return Verdict::Broken(message);
        }
        DebugInfoUpgrade::InvalidDebugInfo(errors) => {
            warnings = verifier_messages(&errors);
            warnings.push_str(&format!(
                "warning: ignoring invalid debug info in {buffer}\n"
            ));
        }
        DebugInfoUpgrade::InvalidVersion(version) => {
            warnings = format!(
                "warning: ignoring debug info with an invalid version ({version}) in {buffer}\n"
            );
        }
    }
    match verify_module_parallel(module) {
        Ok(()) => Verdict::Valid(warnings),
        Err(errors) => Verdict::Invalid(format!(
            "{warnings}{program}: assembly parsed, but does not verify as correct!\n{}",
            verifier_messages(&errors)
        )),
    }
}

/// Each verifier message and the values printed after it, a line each.
fn verifier_messages(errors: &[VerifyError]) -> String {
    let mut message = String::new();
    for error in errors {
        for line in std::iter::once(&error.message).chain(&error.notes) {
            message.push_str(line);
            message.push('\n');
        }
    }
    message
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
