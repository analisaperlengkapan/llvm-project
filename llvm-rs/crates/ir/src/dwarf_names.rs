//! The DWARF constants that debug-info metadata names, from
//! `llvm/include/llvm/BinaryFormat/Dwarf.def`. The test below reads that file.

/// Two functions for one list of constants: the value of a name, and the
/// name of a value.
macro_rules! dwarf_names {
    ($what:literal, $parse:ident, $name:ident, $prefix:literal, [$($value:literal $suffix:ident),* $(,)?]) => {
        #[doc = concat!("Parses a ", $what, " name.")]
        pub fn $parse(name: &str) -> Option<u64> {
            Some(match name {
                $(concat!($prefix, stringify!($suffix)) => $value,)*
                _ => return None,
            })
        }

        #[doc = concat!("The name of a ", $what, " value.")]
        pub fn $name(value: u64) -> Option<&'static str> {
            Some(match value {
                $($value => concat!($prefix, stringify!($suffix)),)*
                _ => return None,
            })
        }
    };
}

dwarf_names!("`DW_TAG_*`", parse_tag, tag_name, "DW_TAG_", [
    0x0000 null,
    0x0001 array_type,
    0x0002 class_type,
    0x0003 entry_point,
    0x0004 enumeration_type,
    0x0005 formal_parameter,
    0x0008 imported_declaration,
    0x000a label,
    0x000b lexical_block,
    0x000d member,
    0x000f pointer_type,
    0x0010 reference_type,
    0x0011 compile_unit,
    0x0012 string_type,
    0x0013 structure_type,
    0x0015 subroutine_type,
    0x0016 typedef,
    0x0017 union_type,
    0x0018 unspecified_parameters,
    0x0019 variant,
    0x001a common_block,
    0x001b common_inclusion,
    0x001c inheritance,
    0x001d inlined_subroutine,
    0x001e module,
    0x001f ptr_to_member_type,
    0x0020 set_type,
    0x0021 subrange_type,
    0x0022 with_stmt,
    0x0023 access_declaration,
    0x0024 base_type,
    0x0025 catch_block,
    0x0026 const_type,
    0x0027 constant,
    0x0028 enumerator,
    0x0029 file_type,
    0x002a friend,
    0x002b namelist,
    0x002c namelist_item,
    0x002d packed_type,
    0x002e subprogram,
    0x002f template_type_parameter,
    0x0030 template_value_parameter,
    0x0031 thrown_type,
    0x0032 try_block,
    0x0033 variant_part,
    0x0034 variable,
    0x0035 volatile_type,
    0x0036 dwarf_procedure,
    0x0037 restrict_type,
    0x0038 interface_type,
    0x0039 namespace,
    0x003a imported_module,
    0x003b unspecified_type,
    0x003c partial_unit,
    0x003d imported_unit,
    0x003f condition,
    0x0040 shared_type,
    0x0041 type_unit,
    0x0042 rvalue_reference_type,
    0x0043 template_alias,
    0x0044 coarray_type,
    0x0045 generic_subrange,
    0x0046 dynamic_type,
    0x0047 atomic_type,
    0x0048 call_site,
    0x0049 call_site_parameter,
    0x004a skeleton_unit,
    0x004b immutable_type,
    0x004c property,
    0x004d property_getter,
    0x004e property_setter,
    0x004f property_stored,
    0x4081 MIPS_loop,
    0x4101 format_label,
    0x4102 function_template,
    0x4103 class_template,
    0x4104 GNU_BINCL,
    0x4105 GNU_EINCL,
    0x4106 GNU_template_template_param,
    0x4107 GNU_template_parameter_pack,
    0x4108 GNU_formal_parameter_pack,
    0x4109 GNU_call_site,
    0x410a GNU_call_site_parameter,
    0x4200 APPLE_property,
    0x4201 SUN_function_template,
    0x4202 SUN_class_template,
    0x4203 SUN_struct_template,
    0x4204 SUN_union_template,
    0x4205 SUN_indirect_inheritance,
    0x4206 SUN_codeflags,
    0x4207 SUN_memop_info,
    0x4208 SUN_omp_child_func,
    0x4209 SUN_rtti_descriptor,
    0x420a SUN_dtor_info,
    0x420b SUN_dtor,
    0x420c SUN_f90_interface,
    0x420d SUN_fortran_vax_structure,
    0x42ff SUN_hi,
    0x4300 LLVM_ptrauth_type,
    0x5101 ALTIUM_circ_type,
    0x5102 ALTIUM_mwa_circ_type,
    0x5103 ALTIUM_rev_carry_type,
    0x5111 ALTIUM_rom,
    0x6000 LLVM_annotation,
    0x8004 GHS_namespace,
    0x8005 GHS_using_namespace,
    0x8006 GHS_using_declaration,
    0x8007 GHS_template_templ_param,
    0x8765 UPC_shared_type,
    0x8766 UPC_strict_type,
    0x8767 UPC_relaxed,
    0xa000 PGI_kanji_type,
    0xa020 PGI_interface_block,
    0xb000 BORLAND_property,
    0xb001 BORLAND_Delphi_string,
    0xb002 BORLAND_Delphi_dynamic_array,
    0xb003 BORLAND_Delphi_set,
    0xb004 BORLAND_Delphi_variant,
]);

dwarf_names!("`DW_LANG_*`", parse_language, language_name, "DW_LANG_", [
    0x0001 C89,
    0x0002 C,
    0x0003 Ada83,
    0x0004 C_plus_plus,
    0x0005 Cobol74,
    0x0006 Cobol85,
    0x0007 Fortran77,
    0x0008 Fortran90,
    0x0009 Pascal83,
    0x000a Modula2,
    0x000b Java,
    0x000c C99,
    0x000d Ada95,
    0x000e Fortran95,
    0x000f PLI,
    0x0010 ObjC,
    0x0011 ObjC_plus_plus,
    0x0012 UPC,
    0x0013 D,
    0x0014 Python,
    0x0015 OpenCL,
    0x0016 Go,
    0x0017 Modula3,
    0x0018 Haskell,
    0x0019 C_plus_plus_03,
    0x001a C_plus_plus_11,
    0x001b OCaml,
    0x001c Rust,
    0x001d C11,
    0x001e Swift,
    0x001f Julia,
    0x0020 Dylan,
    0x0021 C_plus_plus_14,
    0x0022 Fortran03,
    0x0023 Fortran08,
    0x0024 RenderScript,
    0x0025 BLISS,
    0x0026 Kotlin,
    0x0027 Zig,
    0x0028 Crystal,
    0x002a C_plus_plus_17,
    0x002b C_plus_plus_20,
    0x002c C17,
    0x002d Fortran18,
    0x002e Ada2005,
    0x002f Ada2012,
    0x0030 HIP,
    0x0031 Assembly,
    0x0032 C_sharp,
    0x0033 Mojo,
    0x0034 GLSL,
    0x0035 GLSL_ES,
    0x0036 HLSL,
    0x0037 OpenCL_CPP,
    0x0038 CPP_for_OpenCL,
    0x0039 SYCL,
    0x003a C_plus_plus_23,
    0x003b Odin,
    0x003c P4,
    0x003d Metal,
    0x003e C23,
    0x003f Fortran23,
    0x0040 Ruby,
    0x0041 Move,
    0x0042 Hylo,
    0x0043 V,
    0x0044 Algol68,
    0x0045 Nim,
    0x0046 Erlang,
    0x0047 Elixir,
    0x0048 Gleam,
    0x0049 Roc,
    0x8001 Mips_Assembler,
    0x8e57 GOOGLE_RenderScript,
    0xb000 BORLAND_Delphi,
]);

dwarf_names!("`DW_LNAME_*`", parse_language_name, language_name_name, "DW_LNAME_", [
    0x0001 Ada,
    0x0002 BLISS,
    0x0003 C,
    0x0004 C_plus_plus,
    0x0005 Cobol,
    0x0006 Crystal,
    0x0007 D,
    0x0008 Dylan,
    0x0009 Fortran,
    0x000a Go,
    0x000b Haskell,
    0x000c Java,
    0x000d Julia,
    0x000e Kotlin,
    0x000f Modula2,
    0x0010 Modula3,
    0x0011 ObjC,
    0x0012 ObjC_plus_plus,
    0x0013 OCaml,
    0x0014 OpenCL_C,
    0x0015 Pascal,
    0x0016 PLI,
    0x0017 Python,
    0x0018 RenderScript,
    0x0019 Rust,
    0x001a Swift,
    0x001b UPC,
    0x001c Zig,
    0x001d Assembly,
    0x001e C_sharp,
    0x001f Mojo,
    0x0020 GLSL,
    0x0021 GLSL_ES,
    0x0022 HLSL,
    0x0023 OpenCL_CPP,
    0x0024 CPP_for_OpenCL,
    0x0025 SYCL,
    0x0026 Ruby,
    0x0027 Move,
    0x0028 Hylo,
    0x0029 HIP,
    0x002a Odin,
    0x002b P4,
    0x002c Metal,
    0x002d V,
    0x002e Algol68,
    0x002f Nim,
    0x0030 Erlang,
    0x0031 Elixir,
    0x0032 Gleam,
    0x0033 Roc,
]);

dwarf_names!("`DW_ATE_*`", parse_attribute_encoding, attribute_encoding_name, "DW_ATE_", [
    0x01 address,
    0x02 boolean,
    0x03 complex_float,
    0x04 float,
    0x05 signed,
    0x06 signed_char,
    0x07 unsigned,
    0x08 unsigned_char,
    0x09 imaginary_float,
    0x0a packed_decimal,
    0x0b numeric_string,
    0x0c edited,
    0x0d signed_fixed,
    0x0e unsigned_fixed,
    0x0f decimal_float,
    0x10 UTF,
    0x11 UCS,
    0x12 ASCII,
    0x81 HP_complex_float,
    0x82 HP_float128,
    0x83 HP_complex_float128,
    0x84 HP_floathpintel,
    0x85 HP_imaginary_float90,
    0x86 HP_imaginary_float128,
]);

dwarf_names!("`DW_CC_*`", parse_calling_convention, calling_convention_name, "DW_CC_", [
    0x01 normal,
    0x02 program,
    0x03 nocall,
    0x04 pass_by_reference,
    0x05 pass_by_value,
    0x40 GNU_renesas_sh,
    0x41 GNU_borland_fastcall_i386,
    0xb0 BORLAND_safecall,
    0xb1 BORLAND_stdcall,
    0xb2 BORLAND_pascal,
    0xb3 BORLAND_msfastcall,
    0xb4 BORLAND_msreturn,
    0xb5 BORLAND_thiscall,
    0xb6 BORLAND_fastcall,
    0xc0 LLVM_vectorcall,
    0xc1 LLVM_Win64,
    0xc2 LLVM_X86_64SysV,
    0xc3 LLVM_AAPCS,
    0xc4 LLVM_AAPCS_VFP,
    0xc5 LLVM_IntelOclBicc,
    0xc6 LLVM_SpirFunction,
    0xc7 LLVM_DeviceKernel,
    0xc8 LLVM_Swift,
    0xc9 LLVM_PreserveMost,
    0xca LLVM_PreserveAll,
    0xcb LLVM_X86RegCall,
    0xcc LLVM_M68kRTD,
    0xcd LLVM_PreserveNone,
    0xce LLVM_RISCVVectorCall,
    0xcf LLVM_SwiftTail,
    0xd0 LLVM_RISCVVLSCall,
    0xff GDB_IBM_OpenCL,
]);

dwarf_names!(
    "`DW_MACINFO_*`",
    parse_macinfo,
    macinfo_name,
    "DW_MACINFO_",
    [
        0x01 define,
        0x02 undef,
        0x03 start_file,
        0x04 end_file,
        0xff vendor_ext,
    ]
);

#[cfg(test)]
mod tests {
    use super::*;

    type Parse = fn(&str) -> Option<u64>;
    type Name = fn(u64) -> Option<&'static str>;

    /// The tables agree with Dwarf.def and are not far behind it. A name that
    /// upstream just added does not fail the test, or it would hold up every
    /// sync that brings one: `cargo xtask upstream-delta` reports the commit,
    /// since the port map lists the file.
    #[test]
    fn the_names_are_those_of_dwarf_def() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../llvm/include/llvm/BinaryFormat/Dwarf.def"
        );
        let source = std::fs::read_to_string(path).expect("read Dwarf.def");
        let lists: [(&str, Parse, Name, usize); 5] = [
            ("DW_TAG", parse_tag, tag_name, 100),
            ("DW_LANG", parse_language, language_name, 60),
            ("DW_LNAME", parse_language_name, language_name_name, 50),
            (
                "DW_ATE",
                parse_attribute_encoding,
                attribute_encoding_name,
                20,
            ),
            (
                "DW_CC",
                parse_calling_convention,
                calling_convention_name,
                30,
            ),
        ];
        for (prefix, parse, name, at_least) in lists {
            let macro_name = format!("HANDLE_{prefix}(");
            let (mut count, mut missing) = (0, Vec::new());
            for line in source.lines() {
                let Some(arguments) = line.strip_prefix(&macro_name) else {
                    continue;
                };
                let mut fields = arguments.split([',', ')']).map(str::trim);
                // The `#define` lines of the file start with `#`.
                let value = fields.next().and_then(|text| text.strip_prefix("0x"));
                let value = value.expect("a hex value");
                let value = u64::from_str_radix(value, 16).expect("a hex value");
                let text = format!("{prefix}_{}", fields.next().expect("a name"));
                count += 1;
                if parse(&text).is_none() && name(value).is_none() {
                    missing.push(text);
                    continue;
                }
                assert_eq!(parse(&text), Some(value), "{text}");
                assert_eq!(name(value), Some(text.as_str()), "{value:#x}");
            }
            assert!(count >= at_least, "{prefix}: {count} names read");
            assert!(missing.len() * 10 < count, "{prefix}: missing {missing:?}");
        }
        assert_eq!(parse_tag("DW_TAG_nonsense"), None);
        assert_eq!(parse_macinfo("DW_MACINFO_vendor_ext"), Some(0xff));
    }
}
