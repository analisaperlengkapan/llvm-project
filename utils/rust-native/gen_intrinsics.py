#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Generate the intrinsic tables of llvm-rs from the .td files in this tree.

Runs the C++ oracle's llvm-min-tblgen on Intrinsics.td and Attributes.td and
writes llvm-rs/crates/ir/src/intrinsic_attrs.rs: the name of every intrinsic,
its attributes and its type signature. The C++ emitters pack the same facts
into C++ source, which is what this script reads, so the two cannot disagree
about an intrinsic. Run it after an upstream sync that changes
llvm/include/llvm/IR/Intrinsics*.td or Attributes.td, with the oracle built
(cargo xtask oracle). It goes away when llvm-rs has its own TableGen
(ADR-0005, milestone M2).

  gen_intrinsics.py            write the table
  gen_intrinsics.py --check    fail if the table is out of date
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
INCLUDE = REPO_ROOT / "llvm/include"
OUTPUT = REPO_ROOT / "llvm-rs/crates/ir/src/intrinsic_attrs.rs"
TBLGEN_DIRS = ("build/oracle-assert/bin", "build/oracle-perf/bin")


def fail(message: str) -> None:
    sys.exit(f"gen_intrinsics: {message}")


def find_tblgen(given: str | None) -> Path:
    if given:
        return Path(given)
    for directory in TBLGEN_DIRS:
        path = REPO_ROOT / directory / "llvm-min-tblgen"
        if path.exists():
            return path
    fail(f"no llvm-min-tblgen in {', '.join(TBLGEN_DIRS)}: run `cargo xtask oracle` or pass --tblgen")


def emit(tblgen: Path, emitter: str, source: str) -> str:
    command = [str(tblgen), emitter, "-I", str(INCLUDE), str(INCLUDE / "llvm/IR" / source)]
    return subprocess.run(command, check=True, stdout=subprocess.PIPE, text=True).stdout


def section(text: str, guard: str) -> str:
    """The part of a .inc file between `#ifdef guard` and its `#endif`."""
    match = re.search(rf"^#ifdef {guard}$(.*?)^#endif // {guard}$", text, re.M | re.S)
    if not match:
        fail(f"no {guard} section: did the C++ emitter change?")
    return match.group(1)


def table(text: str, declaration: str) -> str:
    """The braced initialiser of the array declared as `declaration`."""
    match = re.search(rf"{re.escape(declaration)}\[\] = {{\n(.*?)^}};", text, re.M | re.S)
    if not match:
        fail(f"no {declaration} table: did the C++ emitter change?")
    return match.group(1)


def without_comments(text: str) -> str:
    return re.sub(r"/\*.*?\*/|//[^\n]*", "", text, flags=re.S)


# Attributes


class Attributes:
    """Attribute::getAsString for the attributes the .td files can give."""

    ACCESS = ("none", "read", "write", "readwrite")
    # IRMemLocation, in order. All but `Other` are printed by name.
    LOCATIONS = ("argmem", "inaccessiblemem", "errnomem", None, "target_mem0", "target_mem1")

    def __init__(self, inc: str) -> None:
        self.names = dict(re.findall(r"^ATTRIBUTE_ENUM\((\w+),(\w+)\)$", inc, re.M))
        kinds = section_until_endif(inc, "GET_ATTR_ENUM")
        order = [
            (int(value), self.names[kind])
            for kind, value in re.findall(r"^(\w+) = (\d+),$", kinds, re.M)
            if kind in self.names
        ]
        self.order = sorted(order)
        self.rank = {name: value for value, name in self.order}
        if len(self.rank) != len(self.names):
            fail("attributes without a kind: did the C++ emitter change?")

    def memory(self, value: int) -> str:
        access = [value >> (2 * index) & 3 for index in range(len(self.LOCATIONS))]
        if value >> (2 * len(self.LOCATIONS)):
            fail(f"memory effects {value} have a location this script does not know")
        other = access[3]
        union = 0
        for item in access:
            union |= item
        parts = [self.ACCESS[other]] if other or union == other else []
        same_target = access[4] == access[5]
        for name, item in zip(self.LOCATIONS, access):
            if name is None or item == other:
                continue
            if same_target and name.startswith("target_mem"):
                name = "target_mem"
                if any(part.startswith(name) for part in parts):
                    continue
            parts.append(f"{name}: {self.ACCESS[item]}")
        return f"memory({', '.join(parts)})"

    @staticmethod
    def capture_components(value: int) -> str:
        if value == 0:
            return "none"
        parts = []
        if value & 3:
            parts.append("address_is_null" if value & 3 == 1 else "address")
        if value & 12:
            parts.append("read_provenance" if value & 12 == 4 else "provenance")
        return ", ".join(parts)

    def captures(self, value: int) -> str:
        other, ret = value >> 4, value & 15
        parts = [self.capture_components(other)] if other or other == ret else []
        if other != ret:
            parts.append(f"ret: {self.capture_components(ret)}")
        return f"captures({', '.join(parts)})"

    def text(self, body: str) -> str:
        """One `AttributeSet::get(C, {...})` body, in the order C++ prints it."""
        found: list[tuple[int, str]] = []
        lines = [line.strip() for line in without_comments(body).splitlines() if line.strip()]
        for line in lines:
            if match := re.fullmatch(
                r"Attribute::getWithMemoryEffects\(C, MemoryEffects::createFromIntValue\((\d+)\)\),", line
            ):
                name, text = "memory", self.memory(int(match[1]))
            elif match := re.fullmatch(r"Attribute::get\(C, Attribute::(\w+)\),", line):
                name = text = self.names[match[1]]
            elif match := re.fullmatch(r"Attribute::get\(C, Attribute::(\w+), uint64_t\((\d+)\)\),", line):
                name, value = self.names[match[1]], int(match[2])
                if name == "captures":
                    text = self.captures(value)
                elif name == "align":
                    text = f"align {value}"
                elif name in ("dereferenceable", "dereferenceable_or_null"):
                    text = f"{name}({value})"
                else:
                    fail(f"no text rule for attribute {name}")
            elif match := re.fullmatch(
                r"Attribute::get\(C, Attribute::Range, "
                r"ConstantRange\(APInt\(BitWidth, (-?\d+), .*?\), APInt\(BitWidth, (-?\d+), .*?\)\)\),",
                re.sub(r"\s+", " ", line),
            ):
                # The width is the argument's; the reader puts it in place of i32.
                name, text = "range", f"range(i32 {match[1]}, {match[2]})"
            else:
                fail(f"no rule for attribute `{line}`")
            found.append((self.rank[name], text))
        return " ".join(text for _, text in sorted(found))


def section_until_endif(text: str, guard: str) -> str:
    match = re.search(rf"^#ifdef {guard}$(.*?)^#endif$", text, re.M | re.S)
    if not match:
        fail(f"no {guard} section: did the C++ emitter change?")
    return match.group(1)


def attribute_sets(attributes: Attributes, text: str, function: str) -> list[str]:
    """The sets a `switch (ID)` in the C++ source returns, by case number."""
    match = re.search(rf"^static AttributeSet {function}\(.*?^}} // {function}$", text, re.M | re.S)
    if not match:
        fail(f"no {function}: did the C++ emitter change?")
    cases = re.findall(
        r"^\s*case (\d+):[^\n]*\n\s*return AttributeSet::get\(C, \{\n(.*?)^\s*\}\);", match[0], re.M | re.S
    )
    # The comments with `//` in a body are the memory effects in words.
    sets = {
        int(number): attributes.text("\n".join(line for line in body.splitlines()
                                               if not line.strip().startswith("//")))
        for number, body in cases
    }
    if sorted(sets) != list(range(len(sets))):
        fail(f"{function} has gaps")
    return [sets[number] for number in range(len(sets))]


# Tables


def compact(values: list, used: list[int]) -> tuple[list, dict[int, int]]:
    """The distinct used `values`, sorted, and the new index of each old one."""
    distinct = sorted({values[index] for index in used})
    position = {value: index for index, value in enumerate(distinct)}
    return distinct, {index: position[values[index]] for index in set(used)}


def generate(tblgen: Path) -> str:
    impl = emit(tblgen, "-gen-intrinsic-impl", "Intrinsics.td")
    enums = emit(tblgen, "-gen-intrinsic-enums", "Intrinsics.td")
    attributes = Attributes(emit(tblgen, "-gen-attrs", "Attributes.td"))

    source = section(impl, "GET_INTRINSIC_ATTRIBUTES")
    fn_sets = attribute_sets(attributes, source, "getIntrinsicFnAttributeSet")
    arg_sets = attribute_sets(attributes, source, "getIntrinsicArgAttributeSet")
    bits = int(re.search(r"UniqAttributesBitSize = (\d+);", source)[1])
    no_fn_attrs = int(re.search(r"if \(FnAttrID != (\d+)\)", source)[1])
    if no_fn_attrs < len(fn_sets):
        fail("the `no function attributes` number is also a set")
    pairs = [
        (int(slot), int(attrs))
        for slot, attrs in re.findall(r"\{(\d+), (\d+)\}",
                                      table(source, "static constexpr ArgNoAttrIDPair ArgAttrIdTable"))
    ]
    lists = [
        pairs[int(start):int(start) + int(count)]
        for start, count in re.findall(
            r"\{(\d+), (\d+)\}", table(source, "static constexpr ArgAttributesInfo ArgAttributesInfoTable"))
    ]
    intrinsics = [
        (name, int(fn_attrs), int(args))
        for fn_attrs, args, name in re.findall(
            rf"^\s*(\d+) << {bits} \| (\d+), // (llvm\.\S+)$",
            table(source, "static constexpr uint16_t IntrinsicsToAttributesMap"), re.M)
    ]

    types = section(impl, "GET_INTRINSIC_GENERATOR_GLOBAL")
    if "using FixedEncodingTy = uint16_t;" not in types:
        fail("signatures are not packed into 16 bits: did the C++ emitter change?")
    signatures = [
        int(offset) | 1 << 15 if offset else int(inline, 0)
        for offset, inline in re.findall(
            r"\(1U<<15\) \| (\d+)|(0x[0-9a-fA-F]+)",
            table(types, "static constexpr FixedEncodingTy IIT_Table"))
    ]
    long_signatures = [
        int(value)
        for value in re.findall(
            r"\d+", without_comments(table(types, "static constexpr unsigned char IIT_LongEncodingTable")))
    ]
    if len(signatures) != len(intrinsics):
        fail(f"{len(signatures)} signatures for {len(intrinsics)} intrinsics")
    defaults = section(impl, "GET_INTRINSIC_DEFAULT_ARG_VALUES")
    default_values = [
        int(value) for value in re.findall(
            r"\d+", without_comments(table(defaults, "static constexpr uint64_t DefaultArgValuesTable")))
    ]
    # Entry 0 is not an intrinsic. A header has the first argument with a
    # default in its low half and the number of them in its high half.
    default_headers = [
        default_values[int(offset)]
        for offset in re.findall(
            r"\d+", without_comments(
                table(defaults, "static constexpr uint32_t DefaultArgValuesTableOffset")))
    ][1:]
    if len(default_headers) != len(intrinsics):
        fail(f"{len(default_headers)} default argument entries for {len(intrinsics)} intrinsics")
    codes = re.findall(r"^\s*IIT_(\w+) = (\d+),$", section(impl, "GET_INTRINSIC_IITINFO"), re.M)
    constraints = re.findall(r"^\s*((?:VC|EC)_\w+) = (\d+),$",
                             section(enums, "GET_INTRINSIC_ANYKIND_ENUMS"), re.M)
    if not codes or not constraints:
        fail("no signature codes: did the C++ emitter change?")

    fn_texts = [*fn_sets, *[""] * (no_fn_attrs + 1 - len(fn_sets))]
    fn_attrs, fn_index = compact(fn_texts, [item[1] for item in intrinsics])
    arg_attrs, arg_index = compact(arg_sets, [attrs for _, attrs in pairs])
    arg_lists, list_index = compact(
        [tuple((slot, arg_index[attrs]) for slot, attrs in item) for item in lists],
        [item[2] for item in intrinsics])

    # Intrinsic IDs put the generic names before each target's; the Rust
    # table is one list in byte order.
    rows = sorted(
        (name.encode(), fn_index[fn], list_index[args], signature, header)
        for (name, fn, args), signature, header in zip(intrinsics, signatures, default_headers)
    )
    lines = [
        "// Generated from llvm/include/llvm/IR/Intrinsics.td and Attributes.td.",
        "// Do not edit by hand; regenerate with utils/rust-native/gen_intrinsics.py.",
        "",
        "use crate::intrinsics::{NameTable, name_table};",
        "",
        "/// Function attribute sets, indexed by the first value in `INTRINSIC_INFO`.",
        "pub(crate) const FN_ATTRS: &[&str] = &[",
        *[f'    "{text}",' for text in fn_attrs],
        "];",
        "",
        "/// Parameter and return attribute sets, indexed by `ARG_LISTS`.",
        "pub(crate) const ARG_ATTRS: &[&str] = &[",
        *[f'    "{text}",' for text in arg_attrs],
        "];",
        "",
        "/// Attribute lists as (argument number, `ARG_ATTRS` index) pairs, indexed by the",
        "/// second value in `INTRINSIC_INFO`. Number 0 is the return value.",
        "pub(crate) const ARG_LISTS: &[&[(u8, u16)]] = &[",
        *[f"    &[{', '.join(f'({slot}, {attrs})' for slot, attrs in item)}]," for item in arg_lists],
        "];",
        "",
        "/// Attributes in the order LLVM prints them.",
        "pub(crate) const ATTR_ORDER: &[(&str, u16)] = &[",
        *[f'    ("{name}", {value}),' for value, name in attributes.order],
        "];",
        "",
        "/// The codes of a type signature (`IIT_Info`).",
        "pub(crate) mod iit {",
        *[f"    pub(crate) const {name.upper()}: u8 = {value};" for name, value in codes],
        "}",
        "",
        "/// The constraints of an overloaded type (`AnyKindVectorConstraint` and",
        "/// `AnyKindElementConstraint`).",
        "pub(crate) mod any_kind {",
        *[f"    pub(crate) const {name.upper()}: u8 = {value};" for name, value in constraints],
        "}",
        "",
        "/// Signatures that do not fit in `INTRINSIC_INFO`.",
        "#[rustfmt::skip]",
        "pub(crate) static LONG_SIGNATURES: &[u8] = &[",
        *["    " + " ".join(f"{value}," for value in long_signatures[start:start + 24])
          for start in range(0, len(long_signatures), 24)],
        "];",
        "",
        "/// Intrinsics whose last arguments have default values, as (index in",
        "/// `INTRINSIC_INFO`, first such argument, number of them). C++ adds the ones",
        "/// that an old declaration lacks.",
        "pub(crate) const DEFAULT_ARGS: &[(u16, u8, u8)] = &[",
        *[f"    ({index}, {row[4] & 0xffffffff}, {row[4] >> 32})," for index, row in enumerate(rows) if row[4]],
        "];",
        "",
        "/// Declares the sorted intrinsic base names as a `NameTable` and, at the same",
        "/// index, their function attributes, argument attributes and signature: up to",
        "/// four codes of four bits, or 0x8000 and an offset in `LONG_SIGNATURES`.",
        "macro_rules! intrinsics {",
        "    ($($name:literal $fn_attrs:literal $args:literal $signature:literal,)*) => {",
        "        pub(crate) static INTRINSIC_NAMES: NameTable = name_table![$($name),*];",
        "        pub(crate) static INTRINSIC_INFO: &[(u16, u16, u16)] =",
        "            &[$(($fn_attrs, $args, $signature)),*];",
        "    };",
        "}",
        "",
        "intrinsics! {",
        *[f'    "{name.decode()}" {fn} {args} {signature:#x},' for name, fn, args, signature, _ in rows],
        "}",
        "",
    ]
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--tblgen", help="llvm-min-tblgen of the same upstream revision")
    parser.add_argument("--check", action="store_true", help="fail if the table is out of date")
    args = parser.parse_args()

    # rustfmt breaks the long lists, so compare and write what it makes.
    formatted = subprocess.run(["rustfmt", "--edition", "2024", "--emit", "stdout"],
                               input=generate(find_tblgen(args.tblgen)), check=True,
                               stdout=subprocess.PIPE, text=True, cwd=REPO_ROOT / "llvm-rs").stdout
    if args.check:
        if OUTPUT.read_text() != formatted:
            fail(f"{OUTPUT.relative_to(REPO_ROOT)} is out of date: run {Path(__file__).name}")
        return 0
    OUTPUT.write_text(formatted)
    print(f"wrote {OUTPUT.relative_to(REPO_ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
