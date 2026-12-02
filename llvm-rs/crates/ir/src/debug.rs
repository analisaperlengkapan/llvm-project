//! Structured debug-info metadata nodes.
//!
//! LLVM stores specialized debug metadata in `MDNode` subclasses whose
//! non-metadata fields live outside the operand list. The bitcode writer uses
//! dedicated record codes for those nodes. Keeping the fields explicit lets the
//! text printer, verifier, and bitcode layer agree without reconstructing the
//! C++ subclass layout from generic operands.

use crate::module::MetadataId;

/// A specialized debug metadata node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugNode {
    pub distinct: bool,
    pub kind: DebugKind,
}

/// The supported specialized debug metadata kinds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugKind {
    File {
        filename: Option<MetadataId>,
        directory: Option<MetadataId>,
        checksum_kind: u32,
        checksum: Option<MetadataId>,
        source: Option<MetadataId>,
    },
    BasicType {
        tag: u32,
        name: Option<MetadataId>,
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        size: Option<MetadataId>,
        align: u32,
        data_size: u32,
        encoding: u32,
        extra_inhabitants: u32,
        flags: u32,
    },
    SubroutineType {
        flags: u32,
        cc: u32,
        types: Option<MetadataId>,
    },
    CompileUnit {
        language: u64,
        file: Option<MetadataId>,
        producer: Option<MetadataId>,
        is_optimized: bool,
        flags: Option<MetadataId>,
        runtime_version: u32,
        split_debug_filename: Option<MetadataId>,
        emission_kind: u32,
        enums: Option<MetadataId>,
        retained_types: Option<MetadataId>,
        globals: Option<MetadataId>,
        imports: Option<MetadataId>,
        macros: Option<MetadataId>,
        dwo_id: u64,
        split_debug_inlining: bool,
        debug_info_for_profiling: bool,
        name_table_kind: u32,
        ranges_base_address: bool,
        sysroot: Option<MetadataId>,
        sdk: Option<MetadataId>,
        source_language_version: u32,
        dialect: u16,
    },
    Subprogram {
        scope: Option<MetadataId>,
        name: Option<MetadataId>,
        linkage_name: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        ty: Option<MetadataId>,
        scope_line: u32,
        containing_type: Option<MetadataId>,
        virtual_index: u32,
        this_adjustment: i64,
        flags: u32,
        sp_flags: u32,
        unit: Option<MetadataId>,
        template_params: Option<MetadataId>,
        declaration: Option<MetadataId>,
        retained_nodes: Option<MetadataId>,
        thrown_types: Option<MetadataId>,
        annotations: Option<MetadataId>,
        target_func_name: Option<MetadataId>,
        key_instructions: bool,
    },
    Location {
        line: u32,
        column: u32,
        scope: Option<MetadataId>,
        inlined_at: Option<MetadataId>,
        implicit_code: bool,
        atom_group: u64,
        atom_rank: u8,
    },
    LocalVariable {
        scope: Option<MetadataId>,
        name: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        ty: Option<MetadataId>,
        arg: u32,
        flags: u32,
        align: u32,
        annotations: Option<MetadataId>,
    },
    LexicalBlock {
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        column: u32,
    },
    LexicalBlockFile {
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
        discriminator: u32,
    },
    Expression {
        elements: Vec<u64>,
    },
    ArgList {
        values: Vec<MetadataId>,
    },
    Label {
        scope: Option<MetadataId>,
        name: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
    },
    Macro {
        macinfo: u32,
        line: u32,
        name: Option<MetadataId>,
        value: Option<MetadataId>,
    },
    MacroFile {
        macinfo: u32,
        line: u32,
        file: Option<MetadataId>,
        nodes: Option<MetadataId>,
    },
    TemplateTypeParameter {
        name: Option<MetadataId>,
        ty: Option<MetadataId>,
        defaulted: bool,
    },
    TemplateValueParameter {
        tag: u32,
        name: Option<MetadataId>,
        ty: Option<MetadataId>,
        defaulted: bool,
        value: Option<MetadataId>,
    },
    Namespace {
        scope: Option<MetadataId>,
        name: Option<MetadataId>,
        export_symbols: bool,
    },
    ImportedEntity {
        tag: u32,
        name: Option<MetadataId>,
        scope: Option<MetadataId>,
        entity: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        elements: Option<MetadataId>,
    },
    GlobalVariable {
        name: Option<MetadataId>,
        linkage_name: Option<MetadataId>,
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        ty: Option<MetadataId>,
        is_local: bool,
        is_definition: bool,
        declaration: Option<MetadataId>,
        template_params: Option<MetadataId>,
        align: u32,
        annotations: Option<MetadataId>,
    },
    GlobalVariableExpression {
        variable: Option<MetadataId>,
        expression: Option<MetadataId>,
    },
    DerivedType {
        tag: u32,
        name: Option<MetadataId>,
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        base_type: Option<MetadataId>,
        size: u64,
        align: u32,
        offset: u64,
        flags: u32,
        extra_data: Option<MetadataId>,
        address_space: Option<u32>,
        annotations: Option<MetadataId>,
        ptr_auth: u64,
    },
    Enumerator {
        value: u64,
        bit_width: u32,
        is_unsigned: bool,
        name: Option<MetadataId>,
    },
    Subrange {
        count: Option<MetadataId>,
        lower_bound: Option<MetadataId>,
        upper_bound: Option<MetadataId>,
        stride: Option<MetadataId>,
    },
    CompositeType {
        tag: u32,
        name: Option<MetadataId>,
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        base_type: Option<MetadataId>,
        size: u64,
        align: u32,
        offset: u64,
        flags: u32,
        elements: Option<MetadataId>,
        runtime_lang: u32,
        vtable_holder: Option<MetadataId>,
        template_params: Option<MetadataId>,
        identifier: Option<MetadataId>,
        discriminator: Option<MetadataId>,
        data_location: Option<MetadataId>,
        associated: Option<MetadataId>,
        allocated: Option<MetadataId>,
        rank: Option<MetadataId>,
        annotations: Option<MetadataId>,
    },
    AssignId,
}

/// A non-instruction debug record attached to an instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugRecordKind {
    Value,
    Declare,
    DeclareValue,
    Assign,
    Label,
}

impl DebugRecordKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::Declare => "declare",
            Self::DeclareValue => "declare_value",
            Self::Assign => "assign",
            Self::Label => "label",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "value" => Self::Value,
            "declare" => Self::Declare,
            "declare_value" => Self::DeclareValue,
            "assign" => Self::Assign,
            "label" => Self::Label,
            _ => return None,
        })
    }
}

/// One `#dbg_*` record attached to the instruction that follows it in text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugRecord {
    pub kind: DebugRecordKind,
    /// Raw location for variable records: a value or `DIArgList` metadata node.
    pub location: Option<MetadataId>,
    pub variable: Option<MetadataId>,
    pub expression: Option<MetadataId>,
    pub assign_id: Option<MetadataId>,
    pub address: Option<MetadataId>,
    pub address_expression: Option<MetadataId>,
    pub label: Option<MetadataId>,
    pub debug_loc: Option<MetadataId>,
}

impl DebugRecord {
    pub fn new(kind: DebugRecordKind) -> Self {
        Self {
            kind,
            location: None,
            variable: None,
            expression: None,
            assign_id: None,
            address: None,
            address_expression: None,
            label: None,
            debug_loc: None,
        }
    }

    /// Appends every metadata operand to `out`.
    pub fn push_metadata_refs(&self, out: &mut Vec<MetadataId>) {
        for id in [
            self.location,
            self.variable,
            self.expression,
            self.assign_id,
            self.address,
            self.address_expression,
            self.label,
            self.debug_loc,
        ]
        .into_iter()
        .flatten()
        {
            out.push(id);
        }
    }
}

/// Returns true for a supported specialized debug tag.
pub fn is_tag(name: &str) -> bool {
    matches!(
        name,
        "DIFile"
            | "DIBasicType"
            | "DISubroutineType"
            | "DICompileUnit"
            | "DISubprogram"
            | "DILocation"
            | "DILocalVariable"
            | "DILexicalBlock"
            | "DILexicalBlockFile"
            | "DILabel"
            | "DIAssignID"
            | "DIExpression"
            | "DIArgList"
            | "DICompositeType"
            | "DISubrange"
            | "DIEnumerator"
            | "DIDerivedType"
            | "DIGlobalVariable"
            | "DIGlobalVariableExpression"
            | "DINamespace"
            | "DIImportedEntity"
            | "DIMacro"
            | "DIMacroFile"
            | "DITemplateTypeParameter"
            | "DITemplateValueParameter"
    )
}

impl DebugNode {
    /// Returns the textual tag, without the leading `!`.
    pub const fn tag(&self) -> &'static str {
        match self.kind {
            DebugKind::File { .. } => "DIFile",
            DebugKind::BasicType { .. } => "DIBasicType",
            DebugKind::SubroutineType { .. } => "DISubroutineType",
            DebugKind::CompileUnit { .. } => "DICompileUnit",
            DebugKind::Subprogram { .. } => "DISubprogram",
            DebugKind::Location { .. } => "DILocation",
            DebugKind::LocalVariable { .. } => "DILocalVariable",
            DebugKind::LexicalBlock { .. } => "DILexicalBlock",
            DebugKind::LexicalBlockFile { .. } => "DILexicalBlockFile",
            DebugKind::Expression { .. } => "DIExpression",
            DebugKind::ArgList { .. } => "DIArgList",
            DebugKind::Label { .. } => "DILabel",
            DebugKind::Macro { .. } => "DIMacro",
            DebugKind::MacroFile { .. } => "DIMacroFile",
            DebugKind::TemplateTypeParameter { .. } => "DITemplateTypeParameter",
            DebugKind::TemplateValueParameter { .. } => "DITemplateValueParameter",
            DebugKind::Namespace { .. } => "DINamespace",
            DebugKind::ImportedEntity { .. } => "DIImportedEntity",
            DebugKind::GlobalVariable { .. } => "DIGlobalVariable",
            DebugKind::GlobalVariableExpression { .. } => "DIGlobalVariableExpression",
            DebugKind::DerivedType { .. } => "DIDerivedType",
            DebugKind::Enumerator { .. } => "DIEnumerator",
            DebugKind::Subrange { .. } => "DISubrange",
            DebugKind::CompositeType { .. } => "DICompositeType",
            DebugKind::AssignId => "DIAssignID",
        }
    }

    /// Returns true when LLVM prints the node inline instead of numbering it.
    pub const fn is_inline(&self) -> bool {
        matches!(
            self.kind,
            DebugKind::Expression { .. } | DebugKind::ArgList { .. }
        )
    }

    /// Returns true for `DIArgList`, which is emitted in function metadata.
    pub const fn is_arg_list(&self) -> bool {
        matches!(self.kind, DebugKind::ArgList { .. })
    }

    /// Appends every metadata operand to `out`.
    pub fn push_metadata_refs(&self, out: &mut Vec<MetadataId>) {
        let mut push = |value: Option<MetadataId>| {
            if let Some(id) = value {
                out.push(id);
            }
        };
        match &self.kind {
            DebugKind::File {
                filename,
                directory,
                checksum,
                source,
                ..
            } => {
                push(*filename);
                push(*directory);
                push(*checksum);
                push(*source);
            }
            DebugKind::BasicType {
                name,
                scope,
                file,
                size,
                ..
            } => {
                push(*name);
                push(*scope);
                push(*file);
                push(*size);
            }
            DebugKind::SubroutineType { types, .. } => push(*types),
            DebugKind::CompileUnit {
                file,
                producer,
                flags,
                split_debug_filename,
                enums,
                retained_types,
                globals,
                imports,
                macros,
                sysroot,
                sdk,
                ..
            } => {
                push(*file);
                push(*producer);
                push(*flags);
                push(*split_debug_filename);
                push(*enums);
                push(*retained_types);
                push(*globals);
                push(*imports);
                push(*macros);
                push(*sysroot);
                push(*sdk);
            }
            DebugKind::Subprogram {
                scope,
                name,
                linkage_name,
                file,
                ty,
                containing_type,
                unit,
                template_params,
                declaration,
                retained_nodes,
                thrown_types,
                annotations,
                target_func_name,
                ..
            } => {
                push(*scope);
                push(*name);
                push(*linkage_name);
                push(*file);
                push(*ty);
                push(*containing_type);
                push(*unit);
                push(*template_params);
                push(*declaration);
                push(*retained_nodes);
                push(*thrown_types);
                push(*annotations);
                push(*target_func_name);
            }
            DebugKind::Location {
                scope, inlined_at, ..
            } => {
                push(*scope);
                push(*inlined_at);
            }
            DebugKind::LocalVariable {
                scope,
                name,
                file,
                ty,
                annotations,
                ..
            } => {
                push(*scope);
                push(*name);
                push(*file);
                push(*ty);
                push(*annotations);
            }
            DebugKind::LexicalBlock { scope, file, .. }
            | DebugKind::LexicalBlockFile { scope, file, .. } => {
                push(*scope);
                push(*file);
            }
            DebugKind::Expression { .. } | DebugKind::AssignId => {}
            DebugKind::ArgList { values } => out.extend(values.iter().copied()),
            DebugKind::Label {
                scope, name, file, ..
            } => {
                push(*scope);
                push(*name);
                push(*file);
            }
            DebugKind::Macro { name, value, .. } => {
                push(*name);
                push(*value);
            }
            DebugKind::MacroFile { file, nodes, .. } => {
                push(*file);
                push(*nodes);
            }
            DebugKind::TemplateTypeParameter { name, ty, .. } => {
                push(*name);
                push(*ty);
            }
            DebugKind::TemplateValueParameter {
                name, ty, value, ..
            } => {
                push(*name);
                push(*ty);
                push(*value);
            }
            DebugKind::Namespace { scope, name, .. } => {
                push(*scope);
                push(*name);
            }
            DebugKind::ImportedEntity {
                name,
                scope,
                entity,
                file,
                elements,
                ..
            } => {
                push(*name);
                push(*scope);
                push(*entity);
                push(*file);
                push(*elements);
            }
            DebugKind::GlobalVariable {
                name,
                linkage_name,
                scope,
                file,
                ty,
                declaration,
                template_params,
                annotations,
                ..
            } => {
                push(*name);
                push(*linkage_name);
                push(*scope);
                push(*file);
                push(*ty);
                push(*declaration);
                push(*template_params);
                push(*annotations);
            }
            DebugKind::GlobalVariableExpression {
                variable,
                expression,
            } => {
                push(*variable);
                push(*expression);
            }
            DebugKind::DerivedType {
                name,
                scope,
                file,
                base_type,
                extra_data,
                annotations,
                ..
            } => {
                push(*name);
                push(*scope);
                push(*file);
                push(*base_type);
                push(*extra_data);
                push(*annotations);
            }
            DebugKind::Enumerator { name, .. } => push(*name),
            DebugKind::Subrange {
                count,
                lower_bound,
                upper_bound,
                stride,
            } => {
                push(*count);
                push(*lower_bound);
                push(*upper_bound);
                push(*stride);
            }
            DebugKind::CompositeType {
                name,
                scope,
                file,
                base_type,
                elements,
                vtable_holder,
                template_params,
                identifier,
                discriminator,
                data_location,
                associated,
                allocated,
                rank,
                annotations,
                ..
            } => {
                push(*name);
                push(*scope);
                push(*file);
                push(*base_type);
                push(*elements);
                push(*vtable_holder);
                push(*template_params);
                push(*identifier);
                push(*discriminator);
                push(*data_location);
                push(*associated);
                push(*allocated);
                push(*rank);
                push(*annotations);
            }
        }
    }
}

/// Parses a `DW_TAG_*` name.
pub fn parse_tag(name: &str) -> Option<u64> {
    Some(match name {
        "DW_TAG_base_type" => 0x24,
        "DW_TAG_pointer_type" => 0x0f,
        "DW_TAG_reference_type" => 0x10,
        "DW_TAG_const_type" => 0x26,
        "DW_TAG_volatile_type" => 0x35,
        "DW_TAG_typedef" => 0x16,
        "DW_TAG_structure_type" => 0x13,
        "DW_TAG_class_type" => 0x02,
        "DW_TAG_union_type" => 0x17,
        "DW_TAG_enumeration_type" => 0x04,
        "DW_TAG_subroutine_type" => 0x15,
        "DW_TAG_array_type" => 0x01,
        "DW_TAG_member" => 0x0d,
        "DW_TAG_variable" => 0x34,
        "DW_TAG_formal_parameter" => 0x05,
        "DW_TAG_unspecified_parameters" => 0x18,
        "DW_TAG_namespace" => 0x39,
        "DW_TAG_module" => 0x1e,
        "DW_TAG_imported_module" => 0x3a,
        "DW_TAG_imported_declaration" => 0x08,
        "DW_TAG_imported_unit" => 0x3d,
        "DW_TAG_template_type_parameter" => 0x2f,
        "DW_TAG_template_value_parameter" => 0x30,
        _ => return None,
    })
}

/// Parses a `DW_MACINFO_*` spelling into its record type.
pub fn parse_macinfo(name: &str) -> Option<u64> {
    Some(match name {
        "DW_MACINFO_define" => 1,
        "DW_MACINFO_undef" => 2,
        "DW_MACINFO_start_file" => 3,
        "DW_MACINFO_end_file" => 4,
        "DW_MACINFO_vendor_ext" => 5,
        _ => return None,
    })
}

/// Formats a `DW_MACINFO_*` record type.
pub fn macinfo_name(value: u64) -> Option<&'static str> {
    Some(match value {
        1 => "DW_MACINFO_define",
        2 => "DW_MACINFO_undef",
        3 => "DW_MACINFO_start_file",
        4 => "DW_MACINFO_end_file",
        5 => "DW_MACINFO_vendor_ext",
        _ => return None,
    })
}

/// Returns the APInt bit width LLVM assigns to a `DIEnumerator` value.
pub fn enumerator_bit_width(value: u64, is_unsigned: bool) -> u32 {
    if is_unsigned {
        return 64u32.saturating_sub(value.leading_zeros()).max(1);
    }
    let signed = value as i64;
    if signed >= 0 {
        (64 - value.leading_zeros())
            .saturating_add(1)
            .min(64)
            .max(1)
    } else {
        let magnitude = signed.wrapping_neg() as u64 - 1;
        (64 - magnitude.leading_zeros()).saturating_add(1).max(1)
    }
}

/// Formats a `DW_TAG_*` value.
pub fn tag_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0x24 => "DW_TAG_base_type",
        0x0f => "DW_TAG_pointer_type",
        0x10 => "DW_TAG_reference_type",
        0x26 => "DW_TAG_const_type",
        0x35 => "DW_TAG_volatile_type",
        0x16 => "DW_TAG_typedef",
        0x13 => "DW_TAG_structure_type",
        0x02 => "DW_TAG_class_type",
        0x17 => "DW_TAG_union_type",
        0x04 => "DW_TAG_enumeration_type",
        0x15 => "DW_TAG_subroutine_type",
        0x01 => "DW_TAG_array_type",
        0x0d => "DW_TAG_member",
        0x34 => "DW_TAG_variable",
        0x05 => "DW_TAG_formal_parameter",
        0x18 => "DW_TAG_unspecified_parameters",
        0x39 => "DW_TAG_namespace",
        0x1e => "DW_TAG_module",
        0x3a => "DW_TAG_imported_module",
        0x08 => "DW_TAG_imported_declaration",
        0x3d => "DW_TAG_imported_unit",
        0x2f => "DW_TAG_template_type_parameter",
        0x30 => "DW_TAG_template_value_parameter",
        _ => return None,
    })
}

/// Parses a `DW_LANG_*` name.
pub fn parse_language(name: &str) -> Option<u64> {
    Some(match name {
        "DW_LANG_C" => 0x0002,
        "DW_LANG_C89" => 0x0001,
        "DW_LANG_C99" => 0x000c,
        "DW_LANG_C11" => 0x001d,
        "DW_LANG_C17" => 0x002c,
        "DW_LANG_C_plus_plus" => 0x0004,
        "DW_LANG_C_plus_plus_03" => 0x0019,
        "DW_LANG_C_plus_plus_11" => 0x001a,
        "DW_LANG_C_plus_plus_14" => 0x0021,
        "DW_LANG_C_plus_plus_17" => 0x002a,
        "DW_LANG_C_plus_plus_20" => 0x002b,
        "DW_LANG_ObjC" => 0x0010,
        "DW_LANG_ObjC_plus_plus" => 0x0011,
        "DW_LANG_Fortran90" => 0x000f,
        "DW_LANG_Rust" => 0x001c,
        "DW_LANG_Swift" => 0x001e,
        _ => return None,
    })
}

/// Formats a `DW_LANG_*` value.
pub fn language_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0x0001 => "DW_LANG_C89",
        0x0002 => "DW_LANG_C",
        0x000c => "DW_LANG_C99",
        0x001d => "DW_LANG_C11",
        0x002c => "DW_LANG_C17",
        0x0004 => "DW_LANG_C_plus_plus",
        0x0019 => "DW_LANG_C_plus_plus_03",
        0x001a => "DW_LANG_C_plus_plus_11",
        0x0021 => "DW_LANG_C_plus_plus_14",
        0x002a => "DW_LANG_C_plus_plus_17",
        0x002b => "DW_LANG_C_plus_plus_20",
        0x0010 => "DW_LANG_ObjC",
        0x0011 => "DW_LANG_ObjC_plus_plus",
        0x000f => "DW_LANG_Fortran90",
        0x001c => "DW_LANG_Rust",
        0x001e => "DW_LANG_Swift",
        _ => return None,
    })
}

/// Parses a `DW_ATE_*` name.
pub fn parse_attribute_encoding(name: &str) -> Option<u64> {
    Some(match name {
        "DW_ATE_address" => 0x01,
        "DW_ATE_boolean" => 0x02,
        "DW_ATE_complex_float" => 0x03,
        "DW_ATE_float" => 0x04,
        "DW_ATE_signed" => 0x05,
        "DW_ATE_signed_char" => 0x06,
        "DW_ATE_unsigned" => 0x07,
        "DW_ATE_unsigned_char" => 0x08,
        "DW_ATE_imaginary_float" => 0x09,
        "DW_ATE_packed_decimal" => 0x0a,
        "DW_ATE_numeric_string" => 0x0b,
        "DW_ATE_edited" => 0x0c,
        "DW_ATE_signed_fixed" => 0x0d,
        "DW_ATE_unsigned_fixed" => 0x0e,
        "DW_ATE_decimal_float" => 0x0f,
        "DW_ATE_UTF" => 0x10,
        "DW_ATE_UCS" => 0x11,
        "DW_ATE_ASCII" => 0x12,
        _ => return None,
    })
}

/// Formats a `DW_ATE_*` value.
pub fn attribute_encoding_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0x01 => "DW_ATE_address",
        0x02 => "DW_ATE_boolean",
        0x03 => "DW_ATE_complex_float",
        0x04 => "DW_ATE_float",
        0x05 => "DW_ATE_signed",
        0x06 => "DW_ATE_signed_char",
        0x07 => "DW_ATE_unsigned",
        0x08 => "DW_ATE_unsigned_char",
        0x09 => "DW_ATE_imaginary_float",
        0x0a => "DW_ATE_packed_decimal",
        0x0b => "DW_ATE_numeric_string",
        0x0c => "DW_ATE_edited",
        0x0d => "DW_ATE_signed_fixed",
        0x0e => "DW_ATE_unsigned_fixed",
        0x0f => "DW_ATE_decimal_float",
        0x10 => "DW_ATE_UTF",
        0x11 => "DW_ATE_UCS",
        0x12 => "DW_ATE_ASCII",
        _ => return None,
    })
}

/// Parses a `DW_CC_*` name.
pub fn parse_calling_convention(name: &str) -> Option<u64> {
    Some(match name {
        "DW_CC_normal" => 0x01,
        "DW_CC_program" => 0x02,
        "DW_CC_nocall" => 0x03,
        "DW_CC_pass_by_reference" => 0x04,
        "DW_CC_pass_by_value" => 0x05,
        _ => return None,
    })
}

/// Formats a `DW_CC_*` value.
pub fn calling_convention_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0x01 => "DW_CC_normal",
        0x02 => "DW_CC_program",
        0x03 => "DW_CC_nocall",
        0x04 => "DW_CC_pass_by_reference",
        0x05 => "DW_CC_pass_by_value",
        _ => return None,
    })
}

/// Parses a `DICompileUnit::DebugEmissionKind` name.
pub fn parse_emission_kind(name: &str) -> Option<u64> {
    Some(match name {
        "NoDebug" => 0,
        "FullDebug" => 1,
        "LineTablesOnly" => 2,
        "DebugDirectivesOnly" => 3,
        _ => return None,
    })
}

/// Formats a `DICompileUnit::DebugEmissionKind` value.
pub fn emission_kind_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0 => "NoDebug",
        1 => "FullDebug",
        2 => "LineTablesOnly",
        3 => "DebugDirectivesOnly",
        _ => return None,
    })
}

/// Parses a `DICompileUnit::DebugNameTableKind` name.
pub fn parse_name_table_kind(name: &str) -> Option<u64> {
    Some(match name {
        "Default" => 0,
        "GNU" => 1,
        "None" => 2,
        _ => return None,
    })
}

/// Formats a `DICompileUnit::DebugNameTableKind` value.
pub fn name_table_kind_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0 => "Default",
        1 => "GNU",
        2 => "None",
        _ => return None,
    })
}

/// Parses one `DISPFlag*` name.
pub fn parse_subprogram_flag(name: &str) -> Option<u64> {
    Some(match name {
        "DISPFlagZero" => 0,
        "DISPFlagVirtual" => 1,
        "DISPFlagPureVirtual" => 2,
        "DISPFlagLocalToUnit" => 1 << 2,
        "DISPFlagDefinition" => 1 << 3,
        "DISPFlagOptimized" => 1 << 4,
        "DISPFlagPure" => 1 << 5,
        "DISPFlagElemental" => 1 << 6,
        "DISPFlagRecursive" => 1 << 7,
        "DISPFlagMainSubprogram" => 1 << 8,
        "DISPFlagDeleted" => 1 << 9,
        "DISPFlagObjCDirect" => 1 << 11,
        _ => return None,
    })
}

/// Formats one `DISPFlag*` bit.
pub fn subprogram_flag_name(bit: u64) -> Option<&'static str> {
    Some(match bit {
        1 => "DISPFlagVirtual",
        2 => "DISPFlagPureVirtual",
        4 => "DISPFlagLocalToUnit",
        8 => "DISPFlagDefinition",
        16 => "DISPFlagOptimized",
        32 => "DISPFlagPure",
        64 => "DISPFlagElemental",
        128 => "DISPFlagRecursive",
        256 => "DISPFlagMainSubprogram",
        512 => "DISPFlagDeleted",
        2048 => "DISPFlagObjCDirect",
        _ => return None,
    })
}

/// Parses one `DIFlag*` name.
pub fn parse_di_flag(name: &str) -> Option<u64> {
    Some(match name {
        "DIFlagZero" => 0,
        "DIFlagPrivate" => 1,
        "DIFlagProtected" => 2,
        "DIFlagPublic" => 3,
        "DIFlagFwdDecl" => 1 << 2,
        "DIFlagAppleBlock" => 1 << 3,
        "DIFlagBlockByrefStruct" => 1 << 4,
        "DIFlagVirtual" => 1 << 5,
        "DIFlagArtificial" => 1 << 6,
        "DIFlagExplicit" => 1 << 7,
        "DIFlagPrototyped" => 1 << 8,
        "DIFlagObjcClassComplete" => 1 << 9,
        "DIFlagObjectPointer" => 1 << 10,
        "DIFlagVector" => 1 << 11,
        "DIFlagStaticMember" => 1 << 12,
        "DIFlagLValueReference" => 1 << 13,
        "DIFlagRValueReference" => 1 << 14,
        "DIFlagExportSymbols" => 1 << 15,
        "DIFlagSingleInheritance" => 1 << 16,
        "DIFlagMultipleInheritance" => 2 << 16,
        "DIFlagVirtualInheritance" => 3 << 16,
        "DIFlagIntroducedVirtual" => 1 << 18,
        "DIFlagBitField" => 1 << 19,
        "DIFlagNoReturn" => 1 << 20,
        "DIFlagTypePassByValue" => 1 << 22,
        "DIFlagTypePassByReference" => 1 << 23,
        "DIFlagEnumClass" => 1 << 24,
        "DIFlagFixedEnum" => 1 << 25,
        "DIFlagThunk" => 1 << 26,
        "DIFlagNonTrivial" => 1 << 27,
        "DIFlagBigEndian" => 1 << 28,
        "DIFlagLittleEndian" => 1 << 29,
        "DIFlagIndirectVirtualBase" => (1 << 2) | (1 << 5),
        "DIFlagAllCallsDescribed" => 1 << 30,
        _ => return None,
    })
}

/// Formats one `DIFlag*` bit.
pub fn di_flag_name(bit: u64) -> Option<&'static str> {
    Some(match bit {
        1 => "DIFlagPrivate",
        2 => "DIFlagProtected",
        3 => "DIFlagPublic",
        4 => "DIFlagFwdDecl",
        8 => "DIFlagAppleBlock",
        16 => "DIFlagBlockByrefStruct",
        32 => "DIFlagVirtual",
        64 => "DIFlagArtificial",
        128 => "DIFlagExplicit",
        256 => "DIFlagPrototyped",
        512 => "DIFlagObjcClassComplete",
        1024 => "DIFlagObjectPointer",
        2048 => "DIFlagVector",
        4096 => "DIFlagStaticMember",
        8192 => "DIFlagLValueReference",
        16384 => "DIFlagRValueReference",
        32768 => "DIFlagExportSymbols",
        65536 => "DIFlagSingleInheritance",
        131072 => "DIFlagMultipleInheritance",
        196608 => "DIFlagVirtualInheritance",
        262144 => "DIFlagIntroducedVirtual",
        524288 => "DIFlagBitField",
        1048576 => "DIFlagNoReturn",
        4194304 => "DIFlagTypePassByValue",
        8388608 => "DIFlagTypePassByReference",
        16777216 => "DIFlagEnumClass",
        33554432 => "DIFlagFixedEnum",
        67108864 => "DIFlagThunk",
        134217728 => "DIFlagNonTrivial",
        268435456 => "DIFlagBigEndian",
        536870912 => "DIFlagLittleEndian",
        1073741824 => "DIFlagAllCallsDescribed",
        _ => return None,
    })
}

/// Parses a `DW_OP_*` expression opcode.
pub fn parse_expression_op(name: &str) -> Option<u64> {
    Some(match name {
        "DW_OP_deref" => 0x06,
        "DW_OP_plus" => 0x22,
        "DW_OP_plus_uconst" => 0x23,
        "DW_OP_dup" => 0x12,
        "DW_OP_drop" => 0x13,
        "DW_OP_over" => 0x14,
        "DW_OP_swap" => 0x16,
        "DW_OP_LLVM_fragment" => 0x1003,
        "DW_OP_LLVM_arg" => 0x1000,
        "DW_OP_LLVM_convert" => 0x1001,
        "DW_OP_LLVM_tag_offset" => 0x1002,
        "DW_OP_LLVM_entry_value" => 0x1004,
        "DW_OP_LLVM_extract_bits_sext" => 0x1005,
        "DW_OP_LLVM_extract_bits_zext" => 0x1006,
        _ => return None,
    })
}

/// Formats a `DW_OP_*` expression opcode.
pub fn expression_op_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0x06 => "DW_OP_deref",
        0x22 => "DW_OP_plus",
        0x23 => "DW_OP_plus_uconst",
        0x12 => "DW_OP_dup",
        0x13 => "DW_OP_drop",
        0x14 => "DW_OP_over",
        0x16 => "DW_OP_swap",
        0x1003 => "DW_OP_LLVM_fragment",
        0x1000 => "DW_OP_LLVM_arg",
        0x1001 => "DW_OP_LLVM_convert",
        0x1002 => "DW_OP_LLVM_tag_offset",
        0x1004 => "DW_OP_LLVM_entry_value",
        0x1005 => "DW_OP_LLVM_extract_bits_sext",
        0x1006 => "DW_OP_LLVM_extract_bits_zext",
        _ => return None,
    })
}
