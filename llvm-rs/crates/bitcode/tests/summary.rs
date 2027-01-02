//! Module summaries through bitcode, against what C++ `llvm-as | llvm-dis`
//! makes of the same text.

use llvm_rust_bitcode::{read_bitcode, write_bitcode};
use llvm_rust_ir::summary::{TypeIdSummary, WpdByArg, WpdResolution, type_id_guid};
use llvm_rust_ir::{Module, parse_module, print_module};

const FLAGS: &str = "flags: (linkage: external, visibility: default, notEligibleToImport: 0, \
    live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0)";

const VAR_FLAGS: &str = "varFlags: (readonly: 0, writeonly: 0, constant: 0)";

/// The module of `globals` and the summary `entries`, where `VAR` and `FUNC`
/// start the summary of a variable and a function.
fn parse(globals: &str, entries: &str) -> Module {
    let entries = entries
        .replace(
            "VAR",
            &format!("variable: (module: ^0, {FLAGS}, {VAR_FLAGS}"),
        )
        .replace("FUNC", &format!("function: (module: ^0, {FLAGS}, insts: 1"));
    let module = "^0 = module: (path: \"m.o\", hash: (0, 0, 0, 0, 0))\n";
    parse_module(&format!("{globals}{module}{entries}")).expect("parses")
}

/// The lines of the summary after the module went through bitcode.
fn summary_lines(module: &mut Module) -> Vec<String> {
    let bytes = write_bitcode(module).expect("writes");
    let read = read_bitcode(&bytes).expect("reads");
    print_module(&read)
        .lines()
        .filter(|line| line.starts_with('^') && !line.contains(" = module: "))
        .map(str::to_string)
        .collect()
}

#[test]
fn an_entry_that_gives_only_a_guid_is_about_the_global_that_has_it() {
    let mut module = parse(
        "@v = global i32 0\ndefine void @f() {\n  ret void\n}\n",
        "^1 = gv: (guid: 15373995671890245278, summaries: (VAR)))\n\
         ^2 = gv: (guid: 14740650423002898831, summaries: (FUNC)))\n",
    );
    let lines = summary_lines(&mut module);
    assert!(
        lines[0].starts_with("^1 = gv: (name: \"f\", summaries: (function: ")
            && lines[0].ends_with(" ; guid = 14740650423002898831"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].starts_with("^2 = gv: (name: \"v\", summaries: (variable: ")
            && lines[1].ends_with(" ; guid = 15373995671890245278"),
        "{}",
        lines[1]
    );
}

#[test]
fn a_defined_function_without_a_summary_is_an_error() {
    let globals = "define void @f() {\n  ret void\n}\ndefine void @g() {\n  ret void\n}\n\
        declare void @h()\n";
    for entries in [
        "^1 = gv: (name: \"f\", summaries: (FUNC)))\n",
        "^1 = gv: (name: \"f\", summaries: (FUNC)))\n^2 = gv: (name: \"g\")\n",
    ] {
        let error = write_bitcode(&mut parse(globals, entries)).expect_err("does not write");
        assert!(
            error
                .to_string()
                .ends_with("expected function definition g to have an associated value info."),
            "{error}"
        );
    }
    // An index without entries says nothing about them.
    write_bitcode(&mut parse(globals, "^1 = flags: 8\n")).expect("writes");
}

#[test]
fn the_references_of_a_function_keep_their_order() {
    let mut module = parse(
        "@v = global i32 0\n@w = global i32 0\ndefine void @f() {\n  ret void\n}\n",
        "^1 = gv: (name: \"v\", summaries: (VAR)))\n\
         ^2 = gv: (name: \"w\", summaries: (VAR)))\n\
         ^3 = gv: (name: \"f\", summaries: (FUNC, refs: (^2, ^1))))\n",
    );
    let before = print_module(&module);
    let lines = summary_lines(&mut module);
    let refs = |line: &str| line.split_once("refs: ").map(|(_, refs)| refs.to_string());
    let before = before.lines().find_map(refs);
    assert!(before.is_some());
    assert_eq!(lines.iter().find_map(|line| refs(line)), before);
}

#[test]
fn functions_that_share_a_guid_share_an_entry() {
    // `\01` does not count for the GUID. Each function writes the first
    // summary of the entry, and the last one names it.
    let globals = "define void @f() {\n  ret void\n}\ndefine void @\"\\01f\"() {\n  ret void\n}\n";
    for entries in [
        "^1 = gv: (name: \"f\", summaries: (FUNC)))\n",
        "^1 = gv: (name: \"f\", summaries: (FUNC)))\n^2 = gv: (name: \"\\01f\", summaries: (FUNC)))\n",
    ] {
        let lines = summary_lines(&mut parse(globals, entries));
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].starts_with("^1 = gv: (name: \"\\01f\", summaries: (function: ")
                && lines[0].matches("function: ").count() == 2,
            "{}",
            lines[0]
        );
    }
}

#[test]
fn references_to_a_guid_that_no_global_has_are_kept() {
    let mut module = parse(
        "define void @f() {\n  ret void\n}\n",
        "^1 = gv: (guid: 123)\n^2 = gv: (guid: 7)\n\
         ^3 = gv: (name: \"f\", summaries: (FUNC, calls: ((callee: ^1)), refs: (readonly ^2))))\n",
    );
    let lines = summary_lines(&mut module);
    assert_eq!(lines[0], "^1 = gv: (guid: 7)");
    assert_eq!(lines[1], "^2 = gv: (guid: 123)");
    assert!(
        lines[2].contains("calls: ((callee: ^2))") && lines[2].contains("refs: (readonly ^1)"),
        "{}",
        lines[2]
    );
}

#[test]
fn a_function_without_a_name_has_no_summary() {
    for globals in ["define void @0() {\n  ret void\n}\n", "declare void @0()\n"] {
        let globals = format!("@v = global i32 0\n{globals}");
        let mut module = parse(&globals, "^1 = gv: (name: \"v\", summaries: (VAR)))\n");
        let error = write_bitcode(&mut module).expect_err("does not write");
        assert_eq!(
            error.message,
            "Unexpected anonymous function when writing summary"
        );
    }
}

#[test]
fn a_module_keeps_only_some_of_its_summary() {
    // The first summary of a global, two of the flags, and no `typeid`.
    let mut module = parse(
        "@v = global i32 0\n",
        "^1 = gv: (name: \"v\", summaries: (VAR, refs: (^1)), VAR)))\n\
         ^2 = typeid: (name: \"T\", summary: (typeTestRes: (kind: unsat, sizeM1BitWidth: 0)))\n\
         ^3 = flags: 9\n^4 = blockcount: 5\n",
    );
    let lines = summary_lines(&mut module);
    assert!(
        lines[0].matches("variable: ").count() == 1 && lines[0].contains("refs: (^1)"),
        "{}",
        lines[0]
    );
    assert_eq!(lines[1..], ["^2 = flags: 8", "^3 = blockcount: 5"]);
    // Without entries, the flags are all there is.
    let mut module = parse("@v = global i32 0\n", "^1 = flags: 8\n^2 = blockcount: 5\n");
    let lines = summary_lines(&mut module);
    assert_eq!(lines[1..], ["^2 = flags: 8", "^3 = blockcount: 0"]);
}

#[test]
fn summaries_that_the_writer_asserts_on_are_written() {
    // divergence D-0043: a variable without a summary, one that refers to an
    // entry without a name, and such an entry in a `typeidCompatibleVTable`.
    let globals = "@v = global i32 0\n@w = global i32 0\n";
    let mut module = parse(
        globals,
        "^1 = gv: (guid: 123)\n\
         ^2 = gv: (name: \"v\", summaries: (VAR, refs: (^1))))\n\
         ^3 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 16, ^1)))\n",
    );
    let lines = summary_lines(&mut module);
    assert!(lines[2].contains("refs: (^1)"), "{}", lines[2]);
    assert_eq!(
        lines[1],
        "^2 = gv: (name: \"w\") ; guid = 14893914852027345393"
    );
    assert!(lines[3].contains("((offset: 16, ^1))"), "{}", lines[3]);
}

#[test]
fn records_of_one_type_add_their_arguments() {
    // BitcodeReader's parseWholeProgramDevirtResolution changes the map.
    let resolution = |kind, name: Option<&str>, arg| WpdResolution {
        offset: 8,
        kind,
        single_impl_name: name.map(str::to_string),
        by_arg: vec![WpdByArg {
            args: vec![arg],
            ..WpdByArg::default()
        }],
    };
    let tests = format!("typeIdInfo: (typeTests: ({}))", type_id_guid("T"));
    let mut module = parse(
        "",
        &format!("^1 = gv: (guid: 1, summaries: (FUNC, {tests})))\n"),
    );
    let summary = module.summary.as_mut().expect("a summary");
    let wpds = [
        ("T", resolution(1, Some("impl"), 1)),
        ("T", resolution(2, None, 2)),
        ("U", resolution(2, None, 2)),
    ];
    for (name, wpd) in wpds {
        summary.type_ids.push(TypeIdSummary {
            guid: type_id_guid(name),
            name: name.to_string(),
            wpd: vec![wpd],
            ..TypeIdSummary::default()
        });
    }
    let lines = summary_lines(&mut module);
    let types: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("= typeid"))
        .collect();
    // No function names the other type.
    assert_eq!(types.len(), 1, "{lines:?}");
    assert!(
        types[0].contains(
            "(offset: 8, wpdRes: (kind: branchFunnel, resByArg: (args: (1), byArg: (kind: indir), \
             args: (2), byArg: (kind: indir)))"
        ),
        "{}",
        types[0]
    );
}

#[test]
fn the_names_of_types_keep_their_bytes() {
    let mut module = parse(
        "@v = global i32 0\n",
        "^1 = gv: (name: \"v\", summaries: (VAR)))\n\
         ^2 = typeidCompatibleVTable: (name: \"\\C3\\A9\\FF\\22\", summary: ((offset: 16, ^1)))\n",
    );
    let lines = summary_lines(&mut module);
    assert_eq!(
        lines[1],
        "^2 = typeidCompatibleVTable: (name: \"\\C3\\A9\\FF\\22\", summary: ((offset: 16, ^1))) \
         ; guid = 6315781131506405576"
    );
}

#[test]
fn an_ifunc_has_an_entry_only_if_a_summary_names_it() {
    let globals = "@v = global i32 0\n@i = ifunc void (), ptr @r\n\
                   define ptr @r() {\n  ret ptr null\n}\n";
    let variable = "^1 = gv: (name: \"v\", summaries: (VAR)))\n";
    let mut module = parse(
        globals,
        &format!("{variable}^2 = gv: (name: \"r\", summaries: (FUNC)))\n"),
    );
    let lines = summary_lines(&mut module);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        !lines.iter().any(|line| line.contains("name: \"i\"")),
        "{lines:?}"
    );

    // divergence D-0043: llvm-dis finds no entry for the reference.
    for (uses, printed) in [
        ("refs: (^3)", "refs: (^2)"),
        ("calls: ((callee: ^3))", "calls: ((callee: ^2))"),
    ] {
        let function = format!("^2 = gv: (name: \"r\", summaries: (FUNC, {uses})))\n");
        let ifunc = "^3 = gv: (name: \"i\")\n";
        let mut module = parse(globals, &format!("{variable}{function}{ifunc}"));
        let lines = summary_lines(&mut module);
        assert_eq!(lines.len(), 4, "{lines:?}");
        let number = lines.iter().position(|line| line.contains("name: \"i\""));
        let number = number.expect("an entry for the ifunc") + 1;
        let printed = printed.replace("^2", &format!("^{number}"));
        assert!(
            lines.iter().any(|line| line.contains(&printed)),
            "{printed}: {lines:?}"
        );
    }
}

#[test]
fn a_type_without_an_entry_makes_no_summary() {
    let mut module = parse(
        "define void @f() {\n  ret void\n}\n",
        "^1 = typeid: (name: \"A\", summary: (typeTestRes: (kind: allOnes, sizeM1BitWidth: 7)))\n",
    );
    // `llvm-as` writes an index only when it has an entry or a flag
    // (`WriteOutputFile`). The writer keeps one that says nothing, so that a
    // reader makes the same index of it again.
    module.drop_index_with_no_entry_or_flag();
    let bytes = write_bitcode(&mut module).expect("writes");
    let read = read_bitcode(&bytes).expect("reads");
    assert!(read.summary.is_none(), "{:?}", read.summary);
}

#[test]
fn an_alias_has_the_aliasee_of_the_module() {
    let globals = "@v = global i32 0\n@a = alias void (), ptr @b\n@b = alias void (), ptr @f\n\
                   define void @f() {\n  ret void\n}\ndefine void @h() {\n  ret void\n}\n";
    for aliasee in ["null", "^3", "^2"] {
        let alias = |slot: u32, name: &str| {
            format!(
                "^{slot} = gv: (name: \"{name}\", summaries: (alias: (module: ^0, {FLAGS}, \
                 aliasee: {aliasee})))\n"
            )
        };
        let entries = format!(
            "^1 = gv: (name: \"v\", summaries: (VAR)))\n\
             ^2 = gv: (name: \"f\", summaries: (FUNC)))\n\
             ^3 = gv: (name: \"h\", summaries: (FUNC)))\n{}{}",
            alias(4, "a"),
            alias(5, "b")
        );
        let lines = summary_lines(&mut parse(globals, &entries));
        let function = lines.iter().position(|line| line.contains("name: \"f\""));
        let function = format!("aliasee: ^{})", function.expect("the function") + 1);
        let aliases = lines.iter().filter(|line| line.contains("(alias: "));
        assert_eq!(
            aliases.filter(|line| line.contains(&function)).count(),
            2,
            "{aliasee}: {lines:?}"
        );
    }
}

#[test]
fn an_alias_of_an_ifunc_has_no_summary() {
    let mut module = parse(
        "@v = global i32 0\n@i = ifunc void (), ptr @r\n@a = alias void (), ptr @i\n\
         define ptr @r() {\n  ret ptr null\n}\n",
        &format!(
            "^1 = gv: (name: \"v\", summaries: (VAR)))\n\
             ^2 = gv: (name: \"r\", summaries: (FUNC)))\n\
             ^3 = gv: (name: \"a\", summaries: (alias: (module: ^0, {FLAGS}, aliasee: null)))\n"
        ),
    );
    let lines = summary_lines(&mut module);
    let alias = lines.iter().find(|line| line.contains("name: \"a\""));
    let alias = alias.expect("an entry for the alias");
    assert!(alias.contains("gv: (name: \"a\") ; guid = "), "{alias}");
}

#[test]
fn aliases_that_the_writer_asserts_on_are_written() {
    // divergence D-0043: an alias without a summary, an aliasee without one,
    // and a GUID that a function and an alias or a variable share.
    let function = "define void @f() {\n  ret void\n}\n";
    let alias =
        format!("(alias: (module: ^0, {FLAGS}, aliasee: ^1)))\n^3 = gv: (name: \"\\01f\")\n");
    for (globals, entries) in [
        (
            "@a = alias void (), ptr @f\n",
            "^1 = gv: (name: \"f\", summaries: (FUNC)))\n^2 = gv: (name: \"a\")\n".to_string(),
        ),
        (
            "@\"\\01f\" = alias void (), ptr @f\n",
            format!(
                "^1 = gv: (name: \"f\", summaries: (FUNC)))\n\
                 ^2 = gv: (name: \"\\01f\", summaries: {alias}"
            ),
        ),
        (
            "@\"\\01f\" = global i32 0\n",
            "^1 = gv: (name: \"f\", summaries: (FUNC)))\n".to_string(),
        ),
    ] {
        let mut module = parse(&format!("{globals}{function}"), &entries);
        let lines = summary_lines(&mut module);
        assert!(
            lines.iter().any(|line| line.contains("(function: ")),
            "{entries}{lines:?}"
        );
    }
}

#[test]
fn a_combined_index_leaves_out_uses_of_values_without_a_summary() {
    let mut module = parse(
        "",
        "^1 = gv: (guid: 1, summaries: (FUNC, calls: ((callee: ^2)), refs: (^3, ^4))))\n\
         ^2 = gv: (guid: 2)\n^3 = gv: (guid: 3)\n^4 = gv: (guid: 4, summaries: (VAR)))\n",
    );
    let lines = summary_lines(&mut module);
    assert!(
        lines[0].ends_with("insts: 1, refs: (^2))))"),
        "{}",
        lines[0]
    );
    assert!(lines[1].starts_with("^2 = gv: (guid: 4, "), "{}", lines[1]);
    assert_eq!(lines.len(), 3, "{lines:?}");
}
