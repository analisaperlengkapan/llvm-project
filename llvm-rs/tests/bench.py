#!/usr/bin/env python3
"""Compare Rust bitcode tools with the C++ LLVM oracle on a synthetic corpus."""

import argparse
import os
import shutil
import statistics
import subprocess
import tempfile
import time


def run(cmd):
    start = time.perf_counter()
    process = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    _, status, usage = os.wait4(process.pid, 0)
    if status != 0:
        raise SystemExit(f"command failed: {' '.join(cmd)}")
    return (
        time.perf_counter() - start,
        usage.ru_maxrss,
        usage.ru_utime + usage.ru_stime,
    )


def measure(name, cmd, runs, warmup):
    for _ in range(warmup):
        run(cmd)
    samples = [run(cmd) for _ in range(runs)]
    times = [sample[0] for sample in samples]
    cpus = [sample[2] for sample in samples]
    rss = max(sample[1] for sample in samples)
    print(
        f"{name:34s} median={statistics.median(times) * 1000:7.1f}ms "
        f"min={min(times) * 1000:7.1f}ms max={max(times) * 1000:7.1f}ms "
        f"cpu_median={statistics.median(cpus) * 1000:7.1f}ms "
        f"cpu_min={min(cpus) * 1000:7.1f}ms cpu_max={max(cpus) * 1000:7.1f}ms "
        f"peak_rss={rss / 1024:6.1f}MiB"
    )


def main():
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group()
    parser.add_argument("--llvm-bin", default="/usr/lib/llvm-23/bin")
    parser.add_argument("--rust-bin", default="/tmp/llvm-rust-target/release")
    parser.add_argument("--functions", type=int, default=1000)
    parser.add_argument("--runs", type=int, default=11)
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument(
        "--emit",
        metavar="PATH",
        help="write the generated corpus to PATH before benchmarking",
    )
    parser.add_argument(
        "--emit-only",
        action="store_true",
        help="write --emit and exit without running the benchmark",
    )
    mode.add_argument(
        "--eh",
        action="store_true",
        help="generate invoke/landingpad/resume functions instead of the mixed corpus",
    )
    mode.add_argument(
        "--wineh",
        action="store_true",
        help="generate catchswitch/catchpad/cleanuppad functions instead of the mixed corpus",
    )
    mode.add_argument(
        "--constants",
        action="store_true",
        help="generate a constants-heavy global corpus instead of functions",
    )
    mode.add_argument(
        "--scalars",
        action="store_true",
        help="generate scalar loads and stores without explicit alignment",
    )
    mode.add_argument(
        "--intattrs",
        action="store_true",
        help="generate functions with allocsize and vscale_range attributes",
    )
    mode.add_argument(
        "--allockind",
        action="store_true",
        help="generate declarations and calls with allockind attributes",
    )
    mode.add_argument(
        "--global-props",
        action="store_true",
        help="generate globals with partition, code model, and sanitizer properties",
    )
    mode.add_argument(
        "--legacy-attrs",
        action="store_true",
        help="generate declarations with writable, range, and initializes attributes",
    )
    mode.add_argument(
        "--metadata",
        action="store_true",
        help="generate a module-level metadata-heavy corpus instead of functions",
    )
    mode.add_argument(
        "--metadata-call",
        action="store_true",
        help="generate functions with repeated metadata call arguments",
    )
    mode.add_argument(
        "--local-metadata",
        action="store_true",
        help="generate functions with function-local metadata call arguments",
    )
    mode.add_argument(
        "--attachments",
        action="store_true",
        help="generate functions with instruction metadata attachments",
    )
    mode.add_argument(
        "--debug-records",
        action="store_true",
        help="generate functions with every debug record kind",
    )
    mode.add_argument(
        "--debug-arglist",
        action="store_true",
        help="generate functions with DIArgList debug value records",
    )
    mode.add_argument(
        "--debug-intrinsics",
        action="store_true",
        help="generate functions with legacy llvm.dbg intrinsics",
    )
    mode.add_argument(
        "--debug-composite",
        action="store_true",
        help="generate module metadata with DICompositeType nodes",
    )
    mode.add_argument(
        "--object-attachments",
        action="store_true",
        help="generate globals and functions with object metadata attachments",
    )
    mode.add_argument(
        "--numeric",
        action="store_true",
        help="generate functions whose locals use numbered slots instead of names",
    )
    mode.add_argument(
        "--locals",
        action="store_true",
        help="generate one function with many short named locals",
    )
    mode.add_argument(
        "--attr-groups",
        action="store_true",
        help="generate functions with a unique inline string attribute group each",
    )
    mode.add_argument(
        "--attr-refs",
        action="store_true",
        help="generate unique numbered attribute groups and reference them",
    )
    args = parser.parse_args()
    if args.emit_only and not args.emit:
        parser.error("--emit-only requires --emit")

    with tempfile.TemporaryDirectory() as tmp:
        source = os.path.join(tmp, "corpus.ll")
        cpp_bc = os.path.join(tmp, "cpp.bc")
        rust_bc = os.path.join(tmp, "rust.bc")
        if args.metadata:
            with open(source, "w", encoding="utf-8") as out:
                for index in range(args.functions):
                    out.write(f"!rust.meta.{index} = !{{!{index}}}\n")
                out.write("\n")
                for index in range(args.functions):
                    distinct = "distinct " if index % 10 == 0 else ""
                    out.write(
                        f"!{index} = {distinct}!{{i32 {index}, "
                        f'!"rust metadata {index}"}}\n'
                    )
        elif args.numeric:
            with open(source, "w", encoding="utf-8") as out:
                for index in range(args.functions):
                    out.write(
                        f"define i64 @n{index}(i64 %0, i64 %1, i64 %2) {{\nentry:\n"
                    )
                    out.write("  %3 = add i64 %0, %1\n")
                    out.write("  %4 = mul i64 %3, %2\n")
                    out.write("  %5 = sub i64 %4, %0\n")
                    out.write("  %6 = xor i64 %5, %1\n")
                    out.write("  %7 = shl i64 %6, 2\n")
                    out.write("  %8 = ashr i64 %7, 1\n")
                    out.write("  %9 = icmp slt i64 %8, %2\n")
                    out.write("  %10 = select i1 %9, i64 %8, i64 %4\n")
                    out.write("  %11 = alloca i32, align 4\n")
                    out.write("  store i32 7, ptr %11, align 4\n")
                    out.write("  %12 = load i32, ptr %11, align 4\n")
                    out.write("  %13 = zext i32 %12 to i64\n")
                    out.write("  %14 = add i64 %10, %13\n")
                    out.write(
                        "  %15 = insertelement <4 x i64> zeroinitializer, "
                        "i64 %14, i32 0\n"
                    )
                    out.write(
                        "  %16 = shufflevector <4 x i64> %15, "
                        "<4 x i64> zeroinitializer, <4 x i32> zeroinitializer\n"
                    )
                    out.write("  %17 = extractelement <4 x i64> %16, i32 1\n")
                    out.write("  %18 = add i64 %14, %17\n")
                    out.write("  ret i64 %18\n")
                    out.write("}\n\n")
        elif args.locals:
            with open(source, "w", encoding="utf-8") as out:
                out.write("define i32 @locals() {\nentry:\n")
                out.write("  %add0 = add i32 0, 0\n")
                for index in range(1, args.functions):
                    out.write(f"  %add{index} = add i32 %add{index - 1}, 1\n")
                out.write(f"  ret i32 %add{args.functions - 1}\n}}\n")
        elif args.attr_groups:
            with open(source, "w", encoding="utf-8") as out:
                out.write("declare void @use()\n\n")
                for index in range(args.functions):
                    out.write(
                        f'define void @f{index}() "rust.attr.{index}" {{\n'
                        "entry:\n  ret void\n}\n\n"
                    )
        elif args.attr_refs:
            with open(source, "w", encoding="utf-8") as out:
                out.write("declare void @use()\n\n")
                for index in range(args.functions):
                    out.write(
                        f"define void @f{index}() #{index} {{\n"
                        "entry:\n  ret void\n}\n\n"
                    )
                for index in range(args.functions):
                    out.write(f'attributes #{index} = {{ "rust.attr.{index}" }}\n')
        elif not (
            args.eh
            or args.wineh
            or args.constants
            or args.scalars
            or args.intattrs
            or args.allockind
            or args.global_props
            or args.legacy_attrs
            or args.metadata_call
            or args.local_metadata
            or args.locals
            or args.debug_records
            or args.debug_arglist
            or args.debug_intrinsics
            or args.debug_composite
        ):
            with open(source, "w", encoding="utf-8") as out:
                out.write("declare void @use(ptr align 8, i32 noundef)\n")
                out.write("@slot = global i32 0\n")
                out.write("@dispatch = global ptr blockaddress(@f0, %done)\n")
                out.write("%pair = type { i32, [2 x i8] }\n\n")
                for index in range(args.functions):
                    out.write(
                        f"define i32 @f{index}(i32 %a, i32 %b, %pair %p, <4 x i32> %vec, ptr %ap) {{\nentry:\n"
                    )
                    out.write("  %v0 = add i32 %a, %b\n")
                    for step in range(1, 10):
                        out.write(f"  %v{step} = mul i32 %v{step - 1}, {step + 1}\n")
                    out.write("  %e = extractvalue %pair %p, 1, 0\n")
                    out.write("  %x = sext i8 %e to i32\n")
                    out.write("  %q = insertvalue %pair %p, i8 %e, 1, 1\n")
                    out.write("  %el = extractelement <4 x i32> %vec, i32 0\n")
                    out.write("  %n = insertelement <4 x i32> %vec, i32 %el, i32 0\n")
                    out.write("  %r = extractelement <4 x i32> %n, i32 0\n")
                    out.write("  %vsum = add <4 x i32> %vec, %n\n")
                    out.write(
                        "  %vsh = shufflevector <4 x i32> %vec, <4 x i32> %n, "
                        "<4 x i32> <i32 0, i32 5, i32 2, i32 7>\n"
                    )
                    out.write("  %vcmp = icmp slt <4 x i32> %vsh, %vsum\n")
                    out.write(
                        "  %vsel = select <4 x i1> %vcmp, <4 x i32> %vsh, <4 x i32> %vsum\n"
                    )
                    out.write("  %vr = extractelement <4 x i32> %vsel, i32 1\n")
                    out.write("  %sum = add i32 %v9, %x\n")
                    out.write("  %sum2 = add i32 %sum, %r\n")
                    out.write("  %sum3 = add i32 %sum2, %vr\n")
                    out.write("  %av = load atomic i32, ptr @slot seq_cst, align 4\n")
                    out.write("  %sum4 = add i32 %sum3, %av\n")
                    out.write("  %va = va_arg ptr %ap, i32\n")
                    out.write("  %sum5 = add i32 %sum4, %va\n")
                    out.write("  store atomic i32 %sum5, ptr @slot release, align 4\n")
                    out.write("  call void @use(ptr align 8 @slot, i32 noundef %sum5)\n")
                    out.write("  br label %dispatch\n\n")
                    out.write("dispatch:\n")
                    out.write(
                        f"  %target = phi ptr [ blockaddress(@f{index}, %done), %entry ]\n"
                    )
                    out.write("  indirectbr ptr %target, [label %done]\n\n")
                    out.write("done:\n")
                    out.write("  ret i32 %sum5\n}\n\n")

        if args.debug_records:
            with open(source, "w", encoding="utf-8") as out:
                for index in range(args.functions):
                    base = 4 + index * 8
                    out.write(
                        f"define i32 @f{index}(i32 %x) !dbg !{base} {{\nentry:\n"
                    )
                    out.write("  %p = alloca i32, align 4\n")
                    out.write(
                        f"    #dbg_declare(ptr %p, !{base + 4}, "
                        f"!DIExpression(), !{base + 5})\n"
                    )
                    out.write(
                        f"    #dbg_value(i32 %x, !{base + 4}, "
                        f"!DIExpression(), !{base + 5})\n"
                    )
                    out.write(
                        f"    #dbg_assign(i32 %x, !{base + 4}, !DIExpression(), "
                        f"!{base + 6}, ptr %p, !DIExpression(), !{base + 5})\n"
                    )
                    out.write(
                        f"    #dbg_label(!{base + 7}, !{base + 5})\n"
                    )
                    out.write(f"  ret i32 %x, !dbg !{base + 5}\n}}\n\n")
                out.write("!llvm.dbg.cu = !{!0}\n")
                out.write("!llvm.module.flags = !{!2, !3}\n\n")
                out.write(
                    '!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, '
                    'producer: "bench", isOptimized: false, runtimeVersion: 0, '
                    "emissionKind: FullDebug)\n"
                )
                out.write('!1 = !DIFile(filename: "bench.c", directory: "/")\n')
                out.write('!2 = !{i32 7, !"Dwarf Version", i32 5}\n')
                out.write('!3 = !{i32 2, !"Debug Info Version", i32 3}\n')
                for index in range(args.functions):
                    base = 4 + index * 8
                    out.write(
                        f'!{base} = distinct !DISubprogram(name: "f{index}", '
                        f"scope: !1, file: !1, line: 1, type: !{base + 1}, "
                        f"scopeLine: 1, spFlags: DISPFlagDefinition, unit: !0)\n"
                    )
                    out.write(
                        f"!{base + 1} = !DISubroutineType(types: !{base + 2})\n"
                    )
                    out.write(f"!{base + 2} = !{{null, !{base + 3}}}\n")
                    out.write(
                        f'!{base + 3} = !DIBasicType(name: "int", size: 32, '
                        "encoding: DW_ATE_signed)\n"
                    )
                    out.write(
                        f'!{base + 4} = !DILocalVariable(name: "x", arg: 1, '
                        f"scope: !{base}, file: !1, line: 1, type: !{base + 3})\n"
                    )
                    out.write(
                        f"!{base + 5} = !DILocation(line: 1, column: 1, "
                        f"scope: !{base})\n"
                    )
                    out.write(f"!{base + 6} = distinct !DIAssignID()\n")
                    out.write(
                        f'!{base + 7} = !DILabel(scope: !{base}, name: "l{index}", '
                        "file: !1, line: 1)\n"
                    )

        if args.debug_arglist:
            with open(source, "w", encoding="utf-8") as out:
                for index in range(args.functions):
                    base = 4 + index * 8
                    out.write(
                        f"define i32 @f{index}(i32 %x, i32 %y) !dbg !{base} {{\nentry:\n"
                    )
                    out.write(
                        f"    #dbg_value(!DIArgList(i32 %x, i32 %y), !{base + 4}, "
                        f"!DIExpression(), !{base + 5})\n"
                    )
                    out.write(
                        f"    #dbg_value(!DIArgList(i32 %x, i32 7), !{base + 4}, "
                        f"!DIExpression(), !{base + 5})\n"
                    )
                    out.write(f"  ret i32 %x, !dbg !{base + 5}\n}}\n\n")
                out.write("!llvm.dbg.cu = !{!0}\n")
                out.write("!llvm.module.flags = !{!2, !3}\n\n")
                out.write(
                    '!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, '
                    'producer: "bench", isOptimized: false, runtimeVersion: 0, '
                    "emissionKind: FullDebug)\n"
                )
                out.write('!1 = !DIFile(filename: "bench.c", directory: "/")\n')
                out.write('!2 = !{i32 7, !"Dwarf Version", i32 5}\n')
                out.write('!3 = !{i32 2, !"Debug Info Version", i32 3}\n')
                for index in range(args.functions):
                    base = 4 + index * 8
                    out.write(
                        f'!{base} = distinct !DISubprogram(name: "f{index}", '
                        f"scope: !1, file: !1, line: 1, type: !{base + 1}, "
                        f"scopeLine: 1, spFlags: DISPFlagDefinition, unit: !0)\n"
                    )
                    out.write(
                        f"!{base + 1} = !DISubroutineType(types: !{base + 2})\n"
                    )
                    out.write(f"!{base + 2} = !{{null, !{base + 3}, !{base + 3}}}\n")
                    out.write(
                        f'!{base + 3} = !DIBasicType(name: "int", size: 32, '
                        "encoding: DW_ATE_signed)\n"
                    )
                    out.write(
                        f'!{base + 4} = !DILocalVariable(name: "x", arg: 1, '
                        f"scope: !{base}, file: !1, line: 1, type: !{base + 3})\n"
                    )
                    out.write(
                        f"!{base + 5} = !DILocation(line: 1, column: 1, "
                        f"scope: !{base})\n"
                    )

        if args.debug_composite:
            with open(source, "w", encoding="utf-8") as out:
                out.write("!named = !{")
                for index in range(args.functions):
                    if index:
                        out.write(", ")
                    out.write(f"!{2 + index * 3}")
                out.write("}\n")
                for index in range(args.functions):
                    base = 2 + index * 3
                    out.write(
                        f'!{base} = !DICompositeType(tag: DW_TAG_class_type, '
                        f'name: "C{index}", scope: !1, file: !1, line: {index + 1}, '
                        f"size: 64, align: 64, offset: 8, "
                        f"flags: DIFlagTypePassByValue, elements: !{base + 1}, "
                        f"runtimeLang: DW_LANG_C_plus_plus, identifier: \"C{index}\", "
                        f"annotations: !{base + 1})\n"
                    )
                    out.write(f"!{base + 1} = !{{!{base + 2}}}\n")
                    out.write(f"!{base + 2} = !{{i32 {index}}}\n")
                out.write('!1 = !DIFile(filename: "bench.cpp", directory: "/")\n')

        if args.debug_intrinsics:
            with open(source, "w", encoding="utf-8") as out:
                out.write(
                    "declare void @llvm.dbg.declare(metadata, metadata, metadata)\n"
                )
                out.write("declare void @llvm.dbg.value(metadata, metadata, metadata)\n")
                out.write("declare void @llvm.dbg.addr(metadata, metadata, metadata)\n")
                out.write(
                    "declare void @llvm.dbg.assign(metadata, metadata, metadata, "
                    "metadata, metadata, metadata)\n"
                )
                out.write("declare void @llvm.dbg.label(metadata)\n\n")
                for index in range(args.functions):
                    base = 4 + index * 8
                    out.write(
                        f"define i32 @f{index}(i32 %x) !dbg !{base} {{\nentry:\n"
                    )
                    out.write("  %p = alloca i32, align 4\n")
                    out.write(
                        f"  call void @llvm.dbg.declare(metadata ptr %p, "
                        f"metadata !{base + 4}, metadata !DIExpression()), "
                        f"!dbg !{base + 5}\n"
                    )
                    out.write(
                        f"  call void @llvm.dbg.value(metadata i32 %x, "
                        f"metadata !{base + 4}, metadata !DIExpression()), "
                        f"!dbg !{base + 5}\n"
                    )
                    out.write(
                        f"  call void @llvm.dbg.addr(metadata ptr %p, "
                        f"metadata !{base + 4}, metadata !DIExpression()), "
                        f"!dbg !{base + 5}\n"
                    )
                    out.write(
                        f"  call void @llvm.dbg.assign(metadata i32 %x, "
                        f"metadata !{base + 4}, metadata !DIExpression(), "
                        f"metadata !{base + 6}, metadata ptr %p, "
                        f"metadata !DIExpression()), !dbg !{base + 5}\n"
                    )
                    out.write(
                        f"  call void @llvm.dbg.label(metadata !{base + 7}), "
                        f"!dbg !{base + 5}\n"
                    )
                    out.write(f"  ret i32 %x, !dbg !{base + 5}\n}}\n\n")
                out.write("!llvm.dbg.cu = !{!0}\n")
                out.write("!llvm.module.flags = !{!2, !3}\n\n")
                out.write(
                    '!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, '
                    'producer: "bench", isOptimized: false, runtimeVersion: 0, '
                    "emissionKind: FullDebug)\n"
                )
                out.write('!1 = !DIFile(filename: "bench.c", directory: "/")\n')
                out.write('!2 = !{i32 7, !"Dwarf Version", i32 5}\n')
                out.write('!3 = !{i32 2, !"Debug Info Version", i32 3}\n')
                for index in range(args.functions):
                    base = 4 + index * 8
                    out.write(
                        f'!{base} = distinct !DISubprogram(name: "f{index}", '
                        f"scope: !1, file: !1, line: 1, type: !{base + 1}, "
                        f"scopeLine: 1, spFlags: DISPFlagDefinition, unit: !0)\n"
                    )
                    out.write(
                        f"!{base + 1} = !DISubroutineType(types: !{base + 2})\n"
                    )
                    out.write(f"!{base + 2} = !{{null, !{base + 3}}}\n")
                    out.write(
                        f'!{base + 3} = !DIBasicType(name: "int", size: 32, '
                        "encoding: DW_ATE_signed)\n"
                    )
                    out.write(
                        f'!{base + 4} = !DILocalVariable(name: "x", arg: 1, '
                        f"scope: !{base}, file: !1, line: 1, type: !{base + 3})\n"
                    )
                    out.write(
                        f"!{base + 5} = !DILocation(line: 1, column: 1, "
                        f"scope: !{base})\n"
                    )
                    out.write(f"!{base + 6} = distinct !DIAssignID()\n")
                    out.write(
                        f'!{base + 7} = !DILabel(scope: !{base}, name: "l{index}", '
                        "file: !1, line: 1)\n"
                    )

        if args.attachments:
            with open(source, "w", encoding="utf-8") as out:
                out.write("declare void @use(i32)\n")
                out.write("@slot = global i32 0\n\n")
                for index in range(args.functions):
                    out.write(f"define i32 @f{index}(i32 %a) {{\nentry:\n")
                    out.write(
                        "  %x = load i32, ptr @slot, "
                        f"!range !{{i32 0, i32 100}}, !custom !{index}\n"
                    )
                    out.write(f"  call void @use(i32 %x), !foo !{index}\n")
                    out.write(f"  ret i32 %x, !bar !{index}\n}}\n\n")
                for index in range(args.functions):
                    out.write(f'!{index} = !{{i32 {index}, !"attachment {index}"}}\n')

        if args.object_attachments:
            with open(source, "w", encoding="utf-8") as out:
                out.write("declare void @use(i32)\n\n")
                for index in range(args.functions):
                    out.write(f"@g{index} = global i32 {index}, !g !{index}\n")
                out.write("\n")
                for index in range(args.functions):
                    out.write(f"define i32 @f{index}(i32 %a) !function !{index} {{\nentry:\n")
                    out.write(
                        f"  %x = load i32, ptr @g{index}, !inst !{index}\n"
                    )
                    out.write(f"  call void @use(i32 %x), !call !{index}\n")
                    out.write(f"  ret i32 %x, !ret !{index}\n}}\n\n")
                for index in range(args.functions):
                    out.write(f'!{index} = !{{i32 {index}, !"attachment {index}"}}\n')

        if args.allockind:
            with open(source, "w", encoding="utf-8") as out:
                for index in range(args.functions):
                    out.write(
                        f"declare ptr @alloc{index}(i64) "
                        'allockind("alloc,zeroed,aligned") allocsize(0)\n'
                    )
                out.write("\n")
                for index in range(args.functions):
                    out.write(f"define ptr @f{index}(i64 %n) {{\nentry:\n")
                    out.write(
                        f"  %p = call ptr @alloc{index}(i64 %n) "
                        'allockind("realloc,aligned") allocsize(0)\n'
                    )
                    out.write("  ret ptr %p\n}\n\n")

        if args.global_props:
            with open(source, "w", encoding="utf-8") as out:
                for index in range(args.functions):
                    out.write(
                        f"@g{index} = global i32 {index}, section \"data\", "
                        f'partition "part{index}", code_model "large", '
                        "no_sanitize_address, sanitize_memtag, align 16\n"
                    )

        if args.legacy_attrs:
            with open(source, "w", encoding="utf-8") as out:
                for index in range(args.functions):
                    out.write(
                        f"declare void @f{index}("
                        "ptr dead_on_unwind writable sret(i32) align 4, "
                        f"i32 range(i32 0, {index + 10}), "
                        f"ptr initializes((0, 4), (8, {index + 12})), "
                        f"i128 range(i128 {-index}, {index + 10}))\n"
                    )

        if args.metadata_call:
            with open(source, "w", encoding="utf-8") as out:
                out.write("declare i1 @llvm.type.test(ptr, metadata)\n\n")
                for index in range(args.functions):
                    out.write(f"define i1 @f{index}(ptr %p) {{\nentry:\n")
                    out.write(
                        '  %a = call i1 @llvm.type.test(ptr %p, metadata !"vtable")\n'
                    )
                    out.write(
                        '  %b = call i1 @llvm.type.test(ptr %p, metadata !"vtable")\n'
                    )
                    out.write("  %c = and i1 %a, %b\n  ret i1 %c\n}\n\n")

        if args.local_metadata:
            with open(source, "w", encoding="utf-8") as out:
                out.write("declare i64 @llvm.read_register.i64(metadata)\n\n")
                for index in range(args.functions):
                    out.write(f"define i64 @f{index}(i64 %x) {{\nentry:\n")
                    out.write(f"  %a = add i64 %x, {index}\n")
                    out.write(
                        "  %r = call i64 @llvm.read_register.i64"
                        "(metadata i64 %a)\n"
                    )
                    out.write("  ret i64 %r\n}\n\n")

        if args.constants:
            with open(source, "w", encoding="utf-8") as out:
                for index in range(args.functions):
                    out.write(f"@g{index} = global i64 {index}\n")

        if args.scalars:
            with open(source, "w", encoding="utf-8") as out:
                for index in range(args.functions):
                    out.write(f"define i32 @f{index}(ptr %p) {{\nentry:\n")
                    out.write("  %a = load i32, ptr %p\n")
                    out.write(f"  %b = add i32 %a, {index}\n")
                    out.write("  store i32 %b, ptr %p\n")
                    out.write("  ret i32 %b\n}\n\n")

        if args.intattrs:
            with open(source, "w", encoding="utf-8") as out:
                out.write(
                    "declare ptr @alloc(i64, i64, i64) allocsize(1,2) vscale_range(2,32)\n\n"
                )
                for index in range(args.functions):
                    out.write(
                        f"define ptr @f{index}(i64 %a, i64 %b, i64 %c) "
                        "allocsize(1,2) vscale_range(2,32) {\nentry:\n"
                    )
                    out.write(
                        "  %p = call ptr @alloc(i64 %a, i64 %b, i64 %c) "
                        "allocsize(1,2) vscale_range(2,32)\n"
                    )
                    out.write("  ret ptr %p\n}\n\n")

        if args.eh:
            with open(source, "w", encoding="utf-8") as out:
                out.write("declare i32 @may_throw()\n")
                out.write("declare i32 @__gxx_personality_v0(...)\n\n")
                for index in range(args.functions):
                    out.write(
                        f"define i32 @f{index}() personality ptr @__gxx_personality_v0 {{\n"
                    )
                    out.write("entry:\n")
                    out.write(
                        "  %r = invoke i32 @may_throw() to label %normal unwind label %lpad\n"
                    )
                    out.write("normal:\n")
                    out.write("  ret i32 %r\n")
                    out.write("lpad:\n")
                    out.write(
                        "  %lp = landingpad { ptr, i32 } cleanup catch ptr null "
                        "filter [0 x ptr] zeroinitializer\n"
                    )
                    out.write("  resume { ptr, i32 } %lp\n}\n\n")

        if args.wineh:
            with open(source, "w", encoding="utf-8") as out:
                out.write("declare i32 @may_throw()\n")
                out.write("declare i32 @__CxxFrameHandler3(...)\n")
                out.write("declare void @dtor(ptr)\n\n")
                for index in range(args.functions):
                    out.write(
                        f"define i32 @f{index}() personality ptr @__CxxFrameHandler3 {{\n"
                    )
                    out.write("entry:\n")
                    out.write(
                        "  %r = invoke i32 @may_throw() to label %cont unwind label %dispatch\n"
                    )
                    out.write("dispatch:\n")
                    out.write(
                        "  %cs = catchswitch within none [label %catch1, label %catch2] "
                        "unwind label %cleanup\n"
                    )
                    out.write("catch1:\n")
                    out.write(
                        "  %cp1 = catchpad within %cs [ptr null, i32 64, ptr null]\n"
                    )
                    out.write("  catchret from %cp1 to label %cont\n")
                    out.write("catch2:\n")
                    out.write(
                        "  %cp2 = catchpad within %cs [ptr null, i32 64, ptr null]\n"
                    )
                    out.write("  catchret from %cp2 to label %cont\n")
                    out.write("cleanup:\n")
                    out.write("  %lp = cleanuppad within none [ptr @dtor]\n")
                    out.write("  cleanupret from %lp unwind to caller\n")
                    out.write("cont:\n")
                    out.write("  ret i32 0\n}\n\n")

        if args.emit:
            shutil.copyfile(source, args.emit)
            print(f"wrote {args.emit} ({os.path.getsize(args.emit)} bytes)")
            if args.emit_only:
                return

        prefix = ["taskset", "-c", "0"]
        cpp_as = [*prefix, os.path.join(args.llvm_bin, "llvm-as"), source, "-o", cpp_bc]
        rust_as = [*prefix, os.path.join(args.rust_bin, "llvm-as-rust"), source, "-o", rust_bc]
        measure("llvm-as (C++)", cpp_as, args.runs, args.warmup)
        measure("llvm-as-rust", rust_as, args.runs, args.warmup)
        # Both disassemblers consume the same C++-produced bitcode so the
        # comparison isolates decoder work from writer record layout.
        cpp_dis = [*prefix, os.path.join(args.llvm_bin, "llvm-dis"), cpp_bc, "-o", os.devnull]
        rust_dis = [*prefix, os.path.join(args.rust_bin, "llvm-dis-rust"), cpp_bc, "-o", os.devnull]
        measure("llvm-dis (C++) on C++ bitcode", cpp_dis, args.runs, args.warmup)
        measure("llvm-dis-rust on C++ bitcode", rust_dis, args.runs, args.warmup)
        mode_name = (
            "constants"
            if args.constants
            else "scalars"
            if args.scalars
            else "eh"
            if args.eh
            else "wineh"
            if args.wineh
            else "intattrs"
            if args.intattrs
            else "allockind"
            if args.allockind
            else "global-props"
            if args.global_props
            else "legacy-attrs"
            if args.legacy_attrs
            else "metadata"
            if args.metadata
            else "metadata-call"
            if args.metadata_call
            else "local-metadata"
            if args.local_metadata
            else "debug-arglist"
            if args.debug_arglist
            else "debug-intrinsics"
            if args.debug_intrinsics
            else "debug-composite"
            if args.debug_composite
            else "attachments"
            if args.attachments
            else "object-attachments"
            if args.object_attachments
            else "numeric"
            if args.numeric
            else "locals"
            if args.locals
            else "attr-groups"
            if args.attr_groups
            else "attr-refs"
            if args.attr_refs
            else "mixed"
        )
        unit = (
            "metadata nodes"
            if args.metadata
            else             "metadata calls"
            if args.metadata_call
            else "local metadata calls"
            if args.local_metadata
            else "DIArgList functions"
            if args.debug_arglist
            else "legacy debug functions"
            if args.debug_intrinsics
            else "composite type nodes"
            if args.debug_composite
            else "allockind functions"
            if args.allockind
            else "global-property globals"
            if args.global_props
            else "legacy attribute declarations"
            if args.legacy_attrs
            else "attachment functions"
            if args.attachments
            else "object-attachment functions"
            if args.object_attachments
            else "globals"
            if args.constants
            else "short locals"
            if args.locals
            else "functions"
        )
        print(
            f"input: {os.path.getsize(source)} bytes, {args.functions} {unit}, mode={mode_name}"
        )


if __name__ == "__main__":
    main()
