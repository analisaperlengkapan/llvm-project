//! Structured debug-info metadata nodes.
//!
//! LLVM stores specialized debug metadata in `MDNode` subclasses whose
//! non-metadata fields live outside the operand list. The bitcode writer uses
//! dedicated record codes for those nodes. Keeping the fields explicit lets the
//! text printer, verifier, and bitcode layer agree without reconstructing the
//! C++ subclass layout from generic operands.

use crate::module::MetadataId;

pub use crate::dwarf_names::*;

/// A specialized debug metadata node.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DebugNode {
    pub distinct: bool,
    pub kind: DebugKind,
}

/// A `!DILocation`, stored inline in the metadata table.
///
/// Locations are about half of the metadata nodes in a module with debug
/// info. As a boxed [`DebugNode`] each one took a 128-byte allocation; this
/// struct is 24 bytes, so `Metadata::Location` fits in the 32 bytes every
/// metadata entry already takes. The column keeps 16 bits, as LLVM's does
/// (see [`location_column`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DebugLocation {
    pub line: u32,
    pub column: u16,
    pub atom_rank: u8,
    pub implicit_code: bool,
    pub scope: Option<MetadataId>,
    pub inlined_at: Option<MetadataId>,
    pub atom_group: u64,
}

impl DebugLocation {
    /// Rewrites every metadata reference in the location.
    pub fn remap_metadata_refs(&mut self, f: impl Fn(MetadataId) -> MetadataId) {
        self.scope = self.scope.map(&f);
        self.inlined_at = self.inlined_at.map(&f);
    }

    /// Appends every metadata operand to `out`: the scope, then the
    /// inlined-at location.
    pub fn push_metadata_refs(&self, out: &mut Vec<MetadataId>) {
        out.extend(self.scope);
        out.extend(self.inlined_at);
    }
}

/// The supported specialized debug metadata kinds.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
    StringType {
        tag: u32,
        name: Option<MetadataId>,
        string_length: Option<MetadataId>,
        string_length_exp: Option<MetadataId>,
        string_location_exp: Option<MetadataId>,
        size: Option<MetadataId>,
        align: u32,
        encoding: u32,
        char_type: Option<MetadataId>,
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
        column: u32,
        is_artificial: bool,
        coro_suspend_idx: Option<u32>,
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
        size: Option<MetadataId>,
        align: u32,
        offset: Option<MetadataId>,
        flags: u32,
        extra_data: Option<MetadataId>,
        address_space: Option<u32>,
        annotations: Option<MetadataId>,
        ptr_auth: u64,
    },
    Enumerator {
        value: u128,
        value_high: u64,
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
    GenericSubrange {
        count: Option<MetadataId>,
        lower_bound: Option<MetadataId>,
        upper_bound: Option<MetadataId>,
        stride: Option<MetadataId>,
    },
    FixedPointType {
        tag: u32,
        name: Option<MetadataId>,
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        size: Option<MetadataId>,
        align: u32,
        encoding: u32,
        flags: u32,
        kind: u32,
        factor: u64,
        /// The numerator and the denominator. They are boxed because few
        /// modules have this type, and in here they would make every node
        /// larger.
        ratio: Box<[DebugInt; 2]>,
    },
    SubrangeType {
        name: Option<MetadataId>,
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        size: Option<MetadataId>,
        align: u32,
        flags: u32,
        base_type: Option<MetadataId>,
        lower_bound: Option<MetadataId>,
        upper_bound: Option<MetadataId>,
        stride: Option<MetadataId>,
        bias: Option<MetadataId>,
    },
    CompositeType {
        tag: u32,
        name: Option<MetadataId>,
        scope: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        base_type: Option<MetadataId>,
        size: Option<MetadataId>,
        align: u32,
        offset: Option<MetadataId>,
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
        specification: Option<MetadataId>,
        num_extra_inhabitants: u32,
        enum_kind: Option<u32>,
        bit_stride: Option<MetadataId>,
    },
    CommonBlock {
        scope: Option<MetadataId>,
        declaration: Option<MetadataId>,
        name: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
    },
    Module {
        file: Option<MetadataId>,
        scope: Option<MetadataId>,
        name: Option<MetadataId>,
        config_macros: Option<MetadataId>,
        include_path: Option<MetadataId>,
        apinotes: Option<MetadataId>,
        line: u32,
        is_decl: bool,
    },
    ObjCProperty {
        name: Option<MetadataId>,
        file: Option<MetadataId>,
        line: u32,
        setter: Option<MetadataId>,
        getter: Option<MetadataId>,
        attributes: u32,
        ty: Option<MetadataId>,
    },
    Generic {
        tag: u32,
        header: Option<MetadataId>,
        operands: Vec<Option<MetadataId>>,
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

    /// Rewrites every metadata operand in place.
    pub fn remap_metadata_refs(&mut self, mut f: impl FnMut(MetadataId) -> MetadataId) {
        for id in [
            &mut self.variable,
            &mut self.location,
            &mut self.expression,
            &mut self.assign_id,
            &mut self.address,
            &mut self.address_expression,
            &mut self.label,
            &mut self.debug_loc,
        ]
        .into_iter()
        .flatten()
        {
            *id = f(*id);
        }
    }

    /// Appends every metadata operand to `out`.
    pub fn push_metadata_refs(&self, out: &mut Vec<MetadataId>) {
        for id in [
            self.variable,
            self.location,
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

/// Returns a `DILocation` column as LLVM stores it.
///
/// `DILocation::getImpl` keeps 16 bits of column and sets a wider one to 0
/// (unknown) instead of wrapping it.
pub const fn location_column(column: u32) -> u16 {
    if column >= 1 << 16 { 0 } else { column as u16 }
}

/// Returns a `DILocation` atom group as LLVM stores it.
///
/// `DILocation::getImpl` keeps 60 bits and sets a wider group to 0, because
/// truncating it would wrap into another valid group.
pub const fn location_atom_group(atom_group: u64) -> u64 {
    if atom_group >= 1 << 60 { 0 } else { atom_group }
}

/// Returns true for a supported specialized debug tag.
pub fn is_tag(name: &str) -> bool {
    matches!(
        name,
        "DIFile"
            | "DIBasicType"
            | "DIStringType"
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
            | "DIGenericSubrange"
            | "DIFixedPointType"
            | "DISubrangeType"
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
            | "DICommonBlock"
            | "DIModule"
            | "DIObjCProperty"
            | "GenericDINode"
    )
}

impl DebugKind {
    /// Whether this node derives from `DIType` in LLVM's metadata hierarchy.
    pub fn is_type(&self) -> bool {
        matches!(
            self,
            DebugKind::BasicType { .. }
                | DebugKind::StringType { .. }
                | DebugKind::SubroutineType { .. }
                | DebugKind::DerivedType { .. }
                | DebugKind::CompositeType { .. }
                | DebugKind::FixedPointType { .. }
                | DebugKind::SubrangeType { .. }
        )
    }

    /// Rewrites every metadata reference in place.
    pub fn remap_metadata_refs(&mut self, f: impl Fn(MetadataId) -> MetadataId + Copy) {
        macro_rules! remap {
            ($($field:ident),* $(,)?) => {{
                $(if let Some(id) = $field.as_mut() {
                    *id = f(*id);
                })*
            }};
        }
        match self {
            DebugKind::File {
                filename,
                directory,
                checksum,
                source,
                ..
            } => remap!(filename, directory, checksum, source),
            DebugKind::BasicType {
                name,
                scope,
                file,
                size,
                ..
            } => remap!(name, scope, file, size),
            DebugKind::StringType {
                name,
                string_length,
                string_length_exp,
                string_location_exp,
                size,
                char_type,
                ..
            } => remap!(
                name,
                string_length,
                string_length_exp,
                string_location_exp,
                size,
                char_type
            ),
            DebugKind::SubroutineType { types, .. } => remap!(types),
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
            } => remap!(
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
                sdk
            ),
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
            } => remap!(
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
                target_func_name
            ),
            DebugKind::LocalVariable {
                scope,
                name,
                file,
                ty,
                annotations,
                ..
            } => remap!(scope, name, file, ty, annotations),
            DebugKind::LexicalBlock { scope, file, .. } => remap!(scope, file),
            DebugKind::LexicalBlockFile { scope, file, .. } => remap!(scope, file),
            DebugKind::Expression { .. } | DebugKind::AssignId => {}
            DebugKind::ArgList { values } => {
                for id in values {
                    *id = f(*id);
                }
            }
            DebugKind::Label {
                scope, name, file, ..
            } => remap!(scope, name, file),
            DebugKind::Macro { name, value, .. } => remap!(name, value),
            DebugKind::MacroFile { file, nodes, .. } => remap!(file, nodes),
            DebugKind::TemplateTypeParameter { name, ty, .. } => remap!(name, ty),
            DebugKind::TemplateValueParameter {
                name, ty, value, ..
            } => {
                remap!(name, ty, value)
            }
            DebugKind::Namespace { scope, name, .. } => remap!(scope, name),
            DebugKind::ImportedEntity {
                name,
                scope,
                entity,
                file,
                elements,
                ..
            } => remap!(name, scope, entity, file, elements),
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
            } => remap!(
                name,
                linkage_name,
                scope,
                file,
                ty,
                declaration,
                template_params,
                annotations
            ),
            DebugKind::GlobalVariableExpression {
                variable,
                expression,
            } => remap!(variable, expression),
            DebugKind::DerivedType {
                name,
                scope,
                file,
                base_type,
                size,
                offset,
                extra_data,
                annotations,
                ..
            } => remap!(
                name,
                scope,
                file,
                base_type,
                size,
                offset,
                extra_data,
                annotations
            ),
            DebugKind::Enumerator { name, .. } => remap!(name),
            DebugKind::Subrange {
                count,
                lower_bound,
                upper_bound,
                stride,
            }
            | DebugKind::GenericSubrange {
                count,
                lower_bound,
                upper_bound,
                stride,
            } => remap!(count, lower_bound, upper_bound, stride),
            DebugKind::FixedPointType {
                name,
                scope,
                file,
                size,
                ..
            } => remap!(name, scope, file, size),
            DebugKind::SubrangeType {
                name,
                scope,
                file,
                size,
                base_type,
                lower_bound,
                upper_bound,
                stride,
                bias,
                ..
            } => remap!(
                name,
                scope,
                file,
                size,
                base_type,
                lower_bound,
                upper_bound,
                stride,
                bias
            ),
            DebugKind::CompositeType {
                name,
                scope,
                file,
                base_type,
                size,
                offset,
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
                specification,
                bit_stride,
                ..
            } => remap!(
                name,
                scope,
                file,
                base_type,
                size,
                offset,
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
                specification,
                bit_stride
            ),
            DebugKind::CommonBlock {
                scope,
                declaration,
                name,
                file,
                ..
            } => remap!(scope, declaration, name, file),
            DebugKind::Module {
                file,
                scope,
                name,
                config_macros,
                include_path,
                apinotes,
                ..
            } => remap!(file, scope, name, config_macros, include_path, apinotes),
            DebugKind::ObjCProperty {
                name,
                file,
                setter,
                getter,
                ty,
                ..
            } => remap!(name, file, setter, getter, ty),
            DebugKind::Generic {
                header, operands, ..
            } => {
                remap!(header);
                for id in operands.iter_mut().flatten() {
                    *id = f(*id);
                }
            }
        }
    }
}

impl DebugNode {
    /// Rewrites every metadata reference in the node.
    pub fn remap_metadata_refs(&mut self, f: impl Fn(MetadataId) -> MetadataId + Copy) {
        self.kind.remap_metadata_refs(f);
    }

    /// Returns the textual tag, without the leading `!`.
    pub const fn tag(&self) -> &'static str {
        match self.kind {
            DebugKind::File { .. } => "DIFile",
            DebugKind::BasicType { .. } => "DIBasicType",
            DebugKind::StringType { .. } => "DIStringType",
            DebugKind::SubroutineType { .. } => "DISubroutineType",
            DebugKind::CompileUnit { .. } => "DICompileUnit",
            DebugKind::Subprogram { .. } => "DISubprogram",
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
            DebugKind::GenericSubrange { .. } => "DIGenericSubrange",
            DebugKind::FixedPointType { .. } => "DIFixedPointType",
            DebugKind::SubrangeType { .. } => "DISubrangeType",
            DebugKind::CompositeType { .. } => "DICompositeType",
            DebugKind::CommonBlock { .. } => "DICommonBlock",
            DebugKind::Module { .. } => "DIModule",
            DebugKind::ObjCProperty { .. } => "DIObjCProperty",
            DebugKind::Generic { .. } => "GenericDINode",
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
                push(*file);
                push(*scope);
                push(*name);
                push(*size);
            }
            DebugKind::StringType {
                name,
                string_length,
                string_length_exp,
                string_location_exp,
                size,
                char_type,
                ..
            } => {
                push(*name);
                push(*string_length);
                push(*string_length_exp);
                push(*string_location_exp);
                push(*size);
                push(*char_type);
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
                push(*file);
                push(*scope);
                push(*name);
                push(*linkage_name);
                push(*ty);
                push(*unit);
                push(*declaration);
                push(*retained_nodes);
                push(*containing_type);
                push(*template_params);
                push(*thrown_types);
                push(*annotations);
                push(*target_func_name);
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
                push(*file);
                push(*scope);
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
                push(*scope);
                push(*entity);
                push(*name);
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
                push(*scope);
                push(*name);
                push(*file);
                push(*ty);
                push(*linkage_name);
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
                size,
                offset,
                extra_data,
                annotations,
                ..
            } => {
                push(*file);
                push(*scope);
                push(*name);
                push(*size);
                push(*offset);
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
            }
            | DebugKind::GenericSubrange {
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
            DebugKind::FixedPointType {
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
            DebugKind::SubrangeType {
                name,
                scope,
                file,
                size,
                base_type,
                lower_bound,
                upper_bound,
                stride,
                bias,
                ..
            } => {
                push(*name);
                push(*scope);
                push(*file);
                push(*size);
                push(*base_type);
                push(*lower_bound);
                push(*upper_bound);
                push(*stride);
                push(*bias);
            }
            DebugKind::CompositeType {
                name,
                scope,
                file,
                base_type,
                size,
                offset,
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
                specification,
                bit_stride,
                ..
            } => {
                push(*file);
                push(*scope);
                push(*name);
                push(*size);
                push(*offset);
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
                push(*specification);
                push(*bit_stride);
            }
            DebugKind::CommonBlock {
                scope,
                declaration,
                name,
                file,
                ..
            } => {
                push(*scope);
                push(*declaration);
                push(*name);
                push(*file);
            }
            DebugKind::Module {
                file,
                scope,
                name,
                config_macros,
                include_path,
                apinotes,
                ..
            } => {
                push(*file);
                push(*scope);
                push(*name);
                push(*config_macros);
                push(*include_path);
                push(*apinotes);
            }
            DebugKind::ObjCProperty {
                name,
                file,
                setter,
                getter,
                ty,
                ..
            } => {
                push(*name);
                push(*file);
                push(*setter);
                push(*getter);
                push(*ty);
            }
            DebugKind::Generic {
                header, operands, ..
            } => {
                push(*header);
                out.extend(operands.iter().copied().flatten());
            }
        }
    }
}

pub const DW_ATE_SIGNED_FIXED: u32 = 0x0d;

/// An integer with its width, as the `APInt` of a `DIFixedPointType`.
///
/// The type's encoding says whether the integer has a sign, so C++ LLVM reads
/// `numerator: 1`, which it keeps in one bit, as -1 in a signed type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DebugInt {
    /// The bits, with zeros above the width.
    value: u128,
    /// The width. One above 128 has only zeros there.
    bits: u32,
}

impl DebugInt {
    /// The lower `bits` bits of `value`.
    pub const fn new(value: u128, bits: u32) -> Self {
        let value = if bits < 128 {
            value & ((1 << bits) - 1)
        } else {
            value
        };
        Self { value, bits }
    }

    /// `value` in as few bits as the lexer of C++ LLVM gives it.
    pub fn from_unsigned(value: u128) -> Self {
        Self::new(value, (128 - value.leading_zeros()).max(1))
    }

    /// `value`, which has a minus sign, in as few bits as the lexer of C++ LLVM
    /// gives it.
    pub fn from_negative(value: i128) -> Self {
        let sign = if value < 0 { !value } else { value };
        Self::new(value as u128, 129 - sign.leading_zeros())
    }

    pub const fn is_zero(self) -> bool {
        self.value == 0
    }

    /// The bits, with zeros above the width.
    pub const fn value(self) -> u128 {
        self.value
    }

    pub const fn bits(self) -> u32 {
        self.bits
    }

    /// The value of a signed integer, unless it is above that of an `i128`.
    pub fn signed(self) -> Option<i128> {
        match self.bits {
            0 => Some(0),
            bits @ 1..=128 => {
                let shift = 128 - bits;
                Some(((self.value << shift) as i128) >> shift)
            }
            _ => i128::try_from(self.value).ok(),
        }
    }
}

/// Returns the APInt bit width LLVM assigns to a `DIEnumerator` value.
pub fn enumerator_bit_width(value: u128, value_high: u64, is_unsigned: bool) -> u32 {
    let limbs = [value as u64, (value >> 64) as u64, value_high];
    if is_unsigned {
        return wide_bit_length(limbs).max(1);
    }
    if limbs[2] & (1 << 63) == 0 {
        return (wide_bit_length(limbs) + 1).clamp(1, 192);
    }
    let magnitude = wide_negate(limbs);
    let magnitude = wide_sub_one(magnitude);
    (wide_bit_length(magnitude) + 1).max(1)
}

fn wide_bit_length(limbs: [u64; 3]) -> u32 {
    for (index, limb) in limbs.iter().enumerate().rev() {
        if *limb != 0 {
            return index as u32 * 64 + (64 - limb.leading_zeros());
        }
    }
    0
}

pub(crate) fn wide_negate(mut limbs: [u64; 3]) -> [u64; 3] {
    let mut carry = 1u64;
    for limb in &mut limbs {
        let (value, overflow) = (!*limb).overflowing_add(carry);
        *limb = value;
        carry = u64::from(overflow);
    }
    limbs
}

fn wide_sub_one(mut limbs: [u64; 3]) -> [u64; 3] {
    let mut borrow = 1u64;
    for limb in &mut limbs {
        let (value, overflow) = limb.overflowing_sub(borrow);
        *limb = value;
        borrow = u64::from(overflow);
    }
    limbs
}

/// Parses a decimal literal into a 192-bit unsigned magnitude.
pub fn parse_decimal_wide(text: &str) -> Option<(u128, u64)> {
    let mut limbs = [0u64; 3];
    for byte in text.bytes() {
        if !byte.is_ascii_digit() {
            return None;
        }
        let mut carry = u128::from(byte - b'0');
        for limb in &mut limbs {
            let value = u128::from(*limb) * 10 + carry;
            *limb = value as u64;
            carry = value >> 64;
        }
        if carry != 0 {
            return None;
        }
    }
    Some((
        u128::from(limbs[0]) | (u128::from(limbs[1]) << 64),
        limbs[2],
    ))
}

/// Formats a 192-bit value as a signed decimal literal.
pub fn format_decimal_wide(value: u128, value_high: u64, signed: bool) -> String {
    let mut limbs = [value as u64, (value >> 64) as u64, value_high];
    let negative = signed && limbs[2] & (1 << 63) != 0;
    if negative {
        limbs = wide_negate(limbs);
    }
    let mut digits = Vec::with_capacity(48);
    if limbs.iter().all(|limb| *limb == 0) {
        digits.push(b'0');
    }
    while limbs.iter().any(|limb| *limb != 0) {
        let mut remainder = 0u128;
        for limb in limbs.iter_mut().rev() {
            let current = (remainder << 64) | u128::from(*limb);
            *limb = (current / 10) as u64;
            remainder = current % 10;
        }
        digits.push(b'0' + remainder as u8);
    }
    if negative {
        digits.push(b'-');
    }
    digits.reverse();
    String::from_utf8(digits).expect("decimal digits are ASCII")
}

/// Negates a 192-bit magnitude.
pub fn negate_wide(value: u128, value_high: u64) -> (u128, u64) {
    let limbs = wide_negate([value as u64, (value >> 64) as u64, value_high]);
    (
        u128::from(limbs[0]) | (u128::from(limbs[1]) << 64),
        limbs[2],
    )
}

/// Sign-extends or masks a 192-bit value to `bits` bits.
pub fn mask_wide(value: u128, value_high: u64, bits: u32, signed: bool) -> (u128, u64) {
    if bits >= 192 {
        return (value, value_high);
    }
    let mut limbs = [value as u64, (value >> 64) as u64, value_high];
    let fill = signed && bits > 0 && {
        let index = (bits - 1) as usize / 64;
        limbs[index] & (1 << ((bits - 1) % 64)) != 0
    };
    for (index, limb) in limbs.iter_mut().enumerate() {
        let start = index as u32 * 64;
        if start >= bits {
            *limb = if fill { u64::MAX } else { 0 };
        } else if start + 64 > bits {
            let keep = bits - start;
            let mask = if keep == 64 {
                u64::MAX
            } else {
                (1u64 << keep) - 1
            };
            *limb = if fill { *limb | !mask } else { *limb & mask };
        }
    }
    (
        u128::from(limbs[0]) | (u128::from(limbs[1]) << 64),
        limbs[2],
    )
}

/// Parses a `DW_LLVM_LANG_DIALECT_*` name.
pub fn parse_language_dialect(name: &str) -> Option<u64> {
    Some(match name {
        "DW_LLVM_LANG_DIALECT_simt" => 1,
        "DW_LLVM_LANG_DIALECT_tile" => 2,
        _ => return None,
    })
}

/// Formats a `DW_LLVM_LANG_DIALECT_*` value.
pub fn language_dialect_name(value: u64) -> Option<&'static str> {
    Some(match value {
        1 => "DW_LLVM_LANG_DIALECT_simt",
        2 => "DW_LLVM_LANG_DIALECT_tile",
        _ => return None,
    })
}

/// Parses a `DW_ATE_*` name.
pub fn parse_fixed_point_kind(name: &str) -> Option<u64> {
    Some(match name {
        "Binary" => 0,
        "Decimal" => 1,
        "Rational" => 2,
        _ => return None,
    })
}

pub fn fixed_point_kind_name(kind: u32) -> Option<&'static str> {
    Some(match kind {
        0 => "Binary",
        1 => "Decimal",
        2 => "Rational",
        _ => return None,
    })
}

/// Parses a `DW_VIRTUALITY_*` name.
pub fn parse_virtuality(name: &str) -> Option<u64> {
    Some(match name {
        "DW_VIRTUALITY_none" => 0,
        "DW_VIRTUALITY_virtual" => 1,
        "DW_VIRTUALITY_pure_virtual" => 2,
        _ => return None,
    })
}

/// Parses a `DICompileUnit::DebugEmissionKind` name.
pub fn parse_enum_kind(name: &str) -> Option<u64> {
    Some(match name {
        "DW_APPLE_ENUM_KIND_Closed" => 0,
        "DW_APPLE_ENUM_KIND_Open" => 1,
        _ => return None,
    })
}

pub fn enum_kind_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0 => "DW_APPLE_ENUM_KIND_Closed",
        1 => "DW_APPLE_ENUM_KIND_Open",
        _ => return None,
    })
}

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
        "Apple" => 3,
        _ => return None,
    })
}

/// Formats a `DICompileUnit::DebugNameTableKind` value.
pub fn name_table_kind_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0 => "Default",
        1 => "GNU",
        2 => "None",
        3 => "Apple",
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
        "DIFlagReservedBit4" => 1 << 4,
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
        "DIFlagThunk" => 1 << 25,
        "DIFlagNonTrivial" => 1 << 26,
        "DIFlagBigEndian" => 1 << 27,
        "DIFlagLittleEndian" => 1 << 28,
        "DIFlagAllCallsDescribed" => 1 << 29,
        "DIFlagNameIsSimplified" => 1 << 30,
        "DIFlagIndirectVirtualBase" => (1 << 2) | (1 << 5),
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
        16 => "DIFlagReservedBit4",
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
        33554432 => "DIFlagThunk",
        67108864 => "DIFlagNonTrivial",
        134217728 => "DIFlagBigEndian",
        268435456 => "DIFlagLittleEndian",
        536870912 => "DIFlagAllCallsDescribed",
        1073741824 => "DIFlagNameIsSimplified",
        _ => return None,
    })
}

/// Number of expression elements consumed by an opcode, including the opcode.
pub fn expression_op_size(op: u64) -> usize {
    if (0x70..=0x8f).contains(&op) {
        return 2;
    }
    match op {
        0x1001 | 0x1000 | 0x1006 | 0x1007 | 0x92 => 3,
        0x10 | 0x11 | 0x55 | 0x23 | 0x1002 | 0x1003 | 0x1005 | 0x90 => 2,
        _ => 1,
    }
}

/// Parses a `DW_OP_*` expression opcode.
pub fn parse_expression_op(name: &str) -> Option<u64> {
    Some(match name {
        "DW_OP_addr" => 0x3,
        "DW_OP_deref" => 0x6,
        "DW_OP_const1u" => 0x8,
        "DW_OP_const1s" => 0x9,
        "DW_OP_const2u" => 0xa,
        "DW_OP_const2s" => 0xb,
        "DW_OP_const4u" => 0xc,
        "DW_OP_const4s" => 0xd,
        "DW_OP_const8u" => 0xe,
        "DW_OP_const8s" => 0xf,
        "DW_OP_constu" => 0x10,
        "DW_OP_consts" => 0x11,
        "DW_OP_dup" => 0x12,
        "DW_OP_drop" => 0x13,
        "DW_OP_over" => 0x14,
        "DW_OP_pick" => 0x15,
        "DW_OP_swap" => 0x16,
        "DW_OP_rot" => 0x17,
        "DW_OP_xderef" => 0x18,
        "DW_OP_abs" => 0x19,
        "DW_OP_and" => 0x1a,
        "DW_OP_div" => 0x1b,
        "DW_OP_minus" => 0x1c,
        "DW_OP_mod" => 0x1d,
        "DW_OP_mul" => 0x1e,
        "DW_OP_neg" => 0x1f,
        "DW_OP_not" => 0x20,
        "DW_OP_or" => 0x21,
        "DW_OP_plus" => 0x22,
        "DW_OP_plus_uconst" => 0x23,
        "DW_OP_shl" => 0x24,
        "DW_OP_shr" => 0x25,
        "DW_OP_shra" => 0x26,
        "DW_OP_xor" => 0x27,
        "DW_OP_bra" => 0x28,
        "DW_OP_eq" => 0x29,
        "DW_OP_ge" => 0x2a,
        "DW_OP_gt" => 0x2b,
        "DW_OP_le" => 0x2c,
        "DW_OP_lt" => 0x2d,
        "DW_OP_ne" => 0x2e,
        "DW_OP_skip" => 0x2f,
        "DW_OP_lit0" => 0x30,
        "DW_OP_lit1" => 0x31,
        "DW_OP_lit2" => 0x32,
        "DW_OP_lit3" => 0x33,
        "DW_OP_lit4" => 0x34,
        "DW_OP_lit5" => 0x35,
        "DW_OP_lit6" => 0x36,
        "DW_OP_lit7" => 0x37,
        "DW_OP_lit8" => 0x38,
        "DW_OP_lit9" => 0x39,
        "DW_OP_lit10" => 0x3a,
        "DW_OP_lit11" => 0x3b,
        "DW_OP_lit12" => 0x3c,
        "DW_OP_lit13" => 0x3d,
        "DW_OP_lit14" => 0x3e,
        "DW_OP_lit15" => 0x3f,
        "DW_OP_lit16" => 0x40,
        "DW_OP_lit17" => 0x41,
        "DW_OP_lit18" => 0x42,
        "DW_OP_lit19" => 0x43,
        "DW_OP_lit20" => 0x44,
        "DW_OP_lit21" => 0x45,
        "DW_OP_lit22" => 0x46,
        "DW_OP_lit23" => 0x47,
        "DW_OP_lit24" => 0x48,
        "DW_OP_lit25" => 0x49,
        "DW_OP_lit26" => 0x4a,
        "DW_OP_lit27" => 0x4b,
        "DW_OP_lit28" => 0x4c,
        "DW_OP_lit29" => 0x4d,
        "DW_OP_lit30" => 0x4e,
        "DW_OP_lit31" => 0x4f,
        "DW_OP_reg0" => 0x50,
        "DW_OP_reg1" => 0x51,
        "DW_OP_reg2" => 0x52,
        "DW_OP_reg3" => 0x53,
        "DW_OP_reg4" => 0x54,
        "DW_OP_reg5" => 0x55,
        "DW_OP_reg6" => 0x56,
        "DW_OP_reg7" => 0x57,
        "DW_OP_reg8" => 0x58,
        "DW_OP_reg9" => 0x59,
        "DW_OP_reg10" => 0x5a,
        "DW_OP_reg11" => 0x5b,
        "DW_OP_reg12" => 0x5c,
        "DW_OP_reg13" => 0x5d,
        "DW_OP_reg14" => 0x5e,
        "DW_OP_reg15" => 0x5f,
        "DW_OP_reg16" => 0x60,
        "DW_OP_reg17" => 0x61,
        "DW_OP_reg18" => 0x62,
        "DW_OP_reg19" => 0x63,
        "DW_OP_reg20" => 0x64,
        "DW_OP_reg21" => 0x65,
        "DW_OP_reg22" => 0x66,
        "DW_OP_reg23" => 0x67,
        "DW_OP_reg24" => 0x68,
        "DW_OP_reg25" => 0x69,
        "DW_OP_reg26" => 0x6a,
        "DW_OP_reg27" => 0x6b,
        "DW_OP_reg28" => 0x6c,
        "DW_OP_reg29" => 0x6d,
        "DW_OP_reg30" => 0x6e,
        "DW_OP_reg31" => 0x6f,
        "DW_OP_breg0" => 0x70,
        "DW_OP_breg1" => 0x71,
        "DW_OP_breg2" => 0x72,
        "DW_OP_breg3" => 0x73,
        "DW_OP_breg4" => 0x74,
        "DW_OP_breg5" => 0x75,
        "DW_OP_breg6" => 0x76,
        "DW_OP_breg7" => 0x77,
        "DW_OP_breg8" => 0x78,
        "DW_OP_breg9" => 0x79,
        "DW_OP_breg10" => 0x7a,
        "DW_OP_breg11" => 0x7b,
        "DW_OP_breg12" => 0x7c,
        "DW_OP_breg13" => 0x7d,
        "DW_OP_breg14" => 0x7e,
        "DW_OP_breg15" => 0x7f,
        "DW_OP_breg16" => 0x80,
        "DW_OP_breg17" => 0x81,
        "DW_OP_breg18" => 0x82,
        "DW_OP_breg19" => 0x83,
        "DW_OP_breg20" => 0x84,
        "DW_OP_breg21" => 0x85,
        "DW_OP_breg22" => 0x86,
        "DW_OP_breg23" => 0x87,
        "DW_OP_breg24" => 0x88,
        "DW_OP_breg25" => 0x89,
        "DW_OP_breg26" => 0x8a,
        "DW_OP_breg27" => 0x8b,
        "DW_OP_breg28" => 0x8c,
        "DW_OP_breg29" => 0x8d,
        "DW_OP_breg30" => 0x8e,
        "DW_OP_breg31" => 0x8f,
        "DW_OP_regx" => 0x90,
        "DW_OP_fbreg" => 0x91,
        "DW_OP_bregx" => 0x92,
        "DW_OP_piece" => 0x93,
        "DW_OP_deref_size" => 0x94,
        "DW_OP_xderef_size" => 0x95,
        "DW_OP_nop" => 0x96,
        "DW_OP_push_object_address" => 0x97,
        "DW_OP_call2" => 0x98,
        "DW_OP_call4" => 0x99,
        "DW_OP_call_ref" => 0x9a,
        "DW_OP_form_tls_address" => 0x9b,
        "DW_OP_call_frame_cfa" => 0x9c,
        "DW_OP_bit_piece" => 0x9d,
        "DW_OP_implicit_value" => 0x9e,
        "DW_OP_stack_value" => 0x9f,
        "DW_OP_implicit_pointer" => 0xa0,
        "DW_OP_addrx" => 0xa1,
        "DW_OP_constx" => 0xa2,
        "DW_OP_entry_value" => 0xa3,
        "DW_OP_const_type" => 0xa4,
        "DW_OP_regval_type" => 0xa5,
        "DW_OP_deref_type" => 0xa6,
        "DW_OP_xderef_type" => 0xa7,
        "DW_OP_convert" => 0xa8,
        "DW_OP_reinterpret" => 0xa9,
        "DW_OP_GNU_push_tls_address" => 0xe0,
        "DW_OP_HP_is_value" => 0xe1,
        "DW_OP_HP_fltconst4" => 0xe2,
        "DW_OP_HP_fltconst8" => 0xe3,
        "DW_OP_HP_mod_range" => 0xe4,
        "DW_OP_HP_unmod_range" => 0xe5,
        "DW_OP_HP_tls" => 0xe6,
        "DW_OP_INTEL_bit_piece" => 0xe8,
        "DW_OP_LLVM_user" => 0xe9,
        "DW_OP_WASM_location" => 0xed,
        "DW_OP_WASM_location_int" => 0xee,
        "DW_OP_APPLE_uninit" => 0xf0,
        "DW_OP_GNU_implicit_pointer" => 0xf2,
        "DW_OP_GNU_entry_value" => 0xf3,
        "DW_OP_PGI_omp_thread_num" => 0xf8,
        "DW_OP_GNU_addr_index" => 0xfb,
        "DW_OP_GNU_const_index" => 0xfc,
        "DW_OP_LLVM_fragment" => 0x1000,
        "DW_OP_LLVM_convert" => 0x1001,
        "DW_OP_LLVM_tag_offset" => 0x1002,
        "DW_OP_LLVM_entry_value" => 0x1003,
        "DW_OP_LLVM_implicit_pointer" => 0x1004,
        "DW_OP_LLVM_arg" => 0x1005,
        "DW_OP_LLVM_extract_bits_sext" => 0x1006,
        "DW_OP_LLVM_extract_bits_zext" => 0x1007,
        _ => return None,
    })
}

/// Formats a `DW_OP_*` expression opcode.
pub fn expression_op_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0x3 => "DW_OP_addr",
        0x6 => "DW_OP_deref",
        0x8 => "DW_OP_const1u",
        0x9 => "DW_OP_const1s",
        0xa => "DW_OP_const2u",
        0xb => "DW_OP_const2s",
        0xc => "DW_OP_const4u",
        0xd => "DW_OP_const4s",
        0xe => "DW_OP_const8u",
        0xf => "DW_OP_const8s",
        0x10 => "DW_OP_constu",
        0x11 => "DW_OP_consts",
        0x12 => "DW_OP_dup",
        0x13 => "DW_OP_drop",
        0x14 => "DW_OP_over",
        0x15 => "DW_OP_pick",
        0x16 => "DW_OP_swap",
        0x17 => "DW_OP_rot",
        0x18 => "DW_OP_xderef",
        0x19 => "DW_OP_abs",
        0x1a => "DW_OP_and",
        0x1b => "DW_OP_div",
        0x1c => "DW_OP_minus",
        0x1d => "DW_OP_mod",
        0x1e => "DW_OP_mul",
        0x1f => "DW_OP_neg",
        0x20 => "DW_OP_not",
        0x21 => "DW_OP_or",
        0x22 => "DW_OP_plus",
        0x23 => "DW_OP_plus_uconst",
        0x24 => "DW_OP_shl",
        0x25 => "DW_OP_shr",
        0x26 => "DW_OP_shra",
        0x27 => "DW_OP_xor",
        0x28 => "DW_OP_bra",
        0x29 => "DW_OP_eq",
        0x2a => "DW_OP_ge",
        0x2b => "DW_OP_gt",
        0x2c => "DW_OP_le",
        0x2d => "DW_OP_lt",
        0x2e => "DW_OP_ne",
        0x2f => "DW_OP_skip",
        0x30 => "DW_OP_lit0",
        0x31 => "DW_OP_lit1",
        0x32 => "DW_OP_lit2",
        0x33 => "DW_OP_lit3",
        0x34 => "DW_OP_lit4",
        0x35 => "DW_OP_lit5",
        0x36 => "DW_OP_lit6",
        0x37 => "DW_OP_lit7",
        0x38 => "DW_OP_lit8",
        0x39 => "DW_OP_lit9",
        0x3a => "DW_OP_lit10",
        0x3b => "DW_OP_lit11",
        0x3c => "DW_OP_lit12",
        0x3d => "DW_OP_lit13",
        0x3e => "DW_OP_lit14",
        0x3f => "DW_OP_lit15",
        0x40 => "DW_OP_lit16",
        0x41 => "DW_OP_lit17",
        0x42 => "DW_OP_lit18",
        0x43 => "DW_OP_lit19",
        0x44 => "DW_OP_lit20",
        0x45 => "DW_OP_lit21",
        0x46 => "DW_OP_lit22",
        0x47 => "DW_OP_lit23",
        0x48 => "DW_OP_lit24",
        0x49 => "DW_OP_lit25",
        0x4a => "DW_OP_lit26",
        0x4b => "DW_OP_lit27",
        0x4c => "DW_OP_lit28",
        0x4d => "DW_OP_lit29",
        0x4e => "DW_OP_lit30",
        0x4f => "DW_OP_lit31",
        0x50 => "DW_OP_reg0",
        0x51 => "DW_OP_reg1",
        0x52 => "DW_OP_reg2",
        0x53 => "DW_OP_reg3",
        0x54 => "DW_OP_reg4",
        0x55 => "DW_OP_reg5",
        0x56 => "DW_OP_reg6",
        0x57 => "DW_OP_reg7",
        0x58 => "DW_OP_reg8",
        0x59 => "DW_OP_reg9",
        0x5a => "DW_OP_reg10",
        0x5b => "DW_OP_reg11",
        0x5c => "DW_OP_reg12",
        0x5d => "DW_OP_reg13",
        0x5e => "DW_OP_reg14",
        0x5f => "DW_OP_reg15",
        0x60 => "DW_OP_reg16",
        0x61 => "DW_OP_reg17",
        0x62 => "DW_OP_reg18",
        0x63 => "DW_OP_reg19",
        0x64 => "DW_OP_reg20",
        0x65 => "DW_OP_reg21",
        0x66 => "DW_OP_reg22",
        0x67 => "DW_OP_reg23",
        0x68 => "DW_OP_reg24",
        0x69 => "DW_OP_reg25",
        0x6a => "DW_OP_reg26",
        0x6b => "DW_OP_reg27",
        0x6c => "DW_OP_reg28",
        0x6d => "DW_OP_reg29",
        0x6e => "DW_OP_reg30",
        0x6f => "DW_OP_reg31",
        0x70 => "DW_OP_breg0",
        0x71 => "DW_OP_breg1",
        0x72 => "DW_OP_breg2",
        0x73 => "DW_OP_breg3",
        0x74 => "DW_OP_breg4",
        0x75 => "DW_OP_breg5",
        0x76 => "DW_OP_breg6",
        0x77 => "DW_OP_breg7",
        0x78 => "DW_OP_breg8",
        0x79 => "DW_OP_breg9",
        0x7a => "DW_OP_breg10",
        0x7b => "DW_OP_breg11",
        0x7c => "DW_OP_breg12",
        0x7d => "DW_OP_breg13",
        0x7e => "DW_OP_breg14",
        0x7f => "DW_OP_breg15",
        0x80 => "DW_OP_breg16",
        0x81 => "DW_OP_breg17",
        0x82 => "DW_OP_breg18",
        0x83 => "DW_OP_breg19",
        0x84 => "DW_OP_breg20",
        0x85 => "DW_OP_breg21",
        0x86 => "DW_OP_breg22",
        0x87 => "DW_OP_breg23",
        0x88 => "DW_OP_breg24",
        0x89 => "DW_OP_breg25",
        0x8a => "DW_OP_breg26",
        0x8b => "DW_OP_breg27",
        0x8c => "DW_OP_breg28",
        0x8d => "DW_OP_breg29",
        0x8e => "DW_OP_breg30",
        0x8f => "DW_OP_breg31",
        0x90 => "DW_OP_regx",
        0x91 => "DW_OP_fbreg",
        0x92 => "DW_OP_bregx",
        0x93 => "DW_OP_piece",
        0x94 => "DW_OP_deref_size",
        0x95 => "DW_OP_xderef_size",
        0x96 => "DW_OP_nop",
        0x97 => "DW_OP_push_object_address",
        0x98 => "DW_OP_call2",
        0x99 => "DW_OP_call4",
        0x9a => "DW_OP_call_ref",
        0x9b => "DW_OP_form_tls_address",
        0x9c => "DW_OP_call_frame_cfa",
        0x9d => "DW_OP_bit_piece",
        0x9e => "DW_OP_implicit_value",
        0x9f => "DW_OP_stack_value",
        0xa0 => "DW_OP_implicit_pointer",
        0xa1 => "DW_OP_addrx",
        0xa2 => "DW_OP_constx",
        0xa3 => "DW_OP_entry_value",
        0xa4 => "DW_OP_const_type",
        0xa5 => "DW_OP_regval_type",
        0xa6 => "DW_OP_deref_type",
        0xa7 => "DW_OP_xderef_type",
        0xa8 => "DW_OP_convert",
        0xa9 => "DW_OP_reinterpret",
        0xe0 => "DW_OP_GNU_push_tls_address",
        0xe1 => "DW_OP_HP_is_value",
        0xe2 => "DW_OP_HP_fltconst4",
        0xe3 => "DW_OP_HP_fltconst8",
        0xe4 => "DW_OP_HP_mod_range",
        0xe5 => "DW_OP_HP_unmod_range",
        0xe6 => "DW_OP_HP_tls",
        0xe8 => "DW_OP_INTEL_bit_piece",
        0xe9 => "DW_OP_LLVM_user",
        0xed => "DW_OP_WASM_location",
        0xee => "DW_OP_WASM_location_int",
        0xf0 => "DW_OP_APPLE_uninit",
        0xf2 => "DW_OP_GNU_implicit_pointer",
        0xf3 => "DW_OP_GNU_entry_value",
        0xf8 => "DW_OP_PGI_omp_thread_num",
        0xfb => "DW_OP_GNU_addr_index",
        0xfc => "DW_OP_GNU_const_index",
        0x1000 => "DW_OP_LLVM_fragment",
        0x1001 => "DW_OP_LLVM_convert",
        0x1002 => "DW_OP_LLVM_tag_offset",
        0x1003 => "DW_OP_LLVM_entry_value",
        0x1004 => "DW_OP_LLVM_implicit_pointer",
        0x1005 => "DW_OP_LLVM_arg",
        0x1006 => "DW_OP_LLVM_extract_bits_sext",
        0x1007 => "DW_OP_LLVM_extract_bits_zext",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn di_flags_match_llvm_bit_assignments() {
        assert_eq!(parse_di_flag("DIFlagEnumClass"), Some(1 << 24));
        assert_eq!(parse_di_flag("DIFlagThunk"), Some(1 << 25));
        assert_eq!(parse_di_flag("DIFlagNonTrivial"), Some(1 << 26));
        assert_eq!(parse_di_flag("DIFlagBigEndian"), Some(1 << 27));
        assert_eq!(parse_di_flag("DIFlagLittleEndian"), Some(1 << 28));
        assert_eq!(parse_di_flag("DIFlagAllCallsDescribed"), Some(1 << 29));
        assert_eq!(parse_di_flag("DIFlagNameIsSimplified"), Some(1 << 30));
        assert_eq!(parse_di_flag("DIFlagFixedEnum"), None);
        assert_eq!(di_flag_name(1 << 25), Some("DIFlagThunk"));
        assert_eq!(di_flag_name(1 << 30), Some("DIFlagNameIsSimplified"));
    }

    #[test]
    fn llvm_expression_opcodes_match_llvm() {
        assert_eq!(parse_expression_op("DW_OP_LLVM_fragment"), Some(0x1000));
        assert_eq!(parse_expression_op("DW_OP_LLVM_convert"), Some(0x1001));
        assert_eq!(parse_expression_op("DW_OP_LLVM_tag_offset"), Some(0x1002));
        assert_eq!(parse_expression_op("DW_OP_LLVM_entry_value"), Some(0x1003));
        assert_eq!(
            parse_expression_op("DW_OP_LLVM_implicit_pointer"),
            Some(0x1004)
        );
        assert_eq!(parse_expression_op("DW_OP_LLVM_arg"), Some(0x1005));
        assert_eq!(
            parse_expression_op("DW_OP_LLVM_extract_bits_sext"),
            Some(0x1006)
        );
        assert_eq!(
            parse_expression_op("DW_OP_LLVM_extract_bits_zext"),
            Some(0x1007)
        );
    }

    #[test]
    fn location_fields_are_clamped_like_llvm() {
        assert_eq!(location_column(0xffff), 0xffff);
        assert_eq!(location_column(0x1_0000), 0);
        assert_eq!(location_column(u32::MAX), 0);
        assert_eq!(location_atom_group((1 << 60) - 1), (1 << 60) - 1);
        assert_eq!(location_atom_group(1 << 60), 0);
        assert_eq!(location_atom_group(u64::MAX), 0);
    }

    #[test]
    fn language_names_cover_current_dwarf_tables() {
        for (name, value) in [
            ("DW_LANG_Fortran18", 0x002d),
            ("DW_LANG_HIP", 0x0030),
            ("DW_LANG_Metal", 0x003d),
            ("DW_LANG_Hylo", 0x0042),
        ] {
            assert_eq!(parse_language(name), Some(value));
            assert_eq!(language_name(value), Some(name));
        }
        for (name, value) in [
            ("DW_LNAME_Move", 0x0027),
            ("DW_LNAME_Hylo", 0x0028),
            ("DW_LNAME_HIP", 0x0029),
            ("DW_LNAME_Metal", 0x002c),
        ] {
            assert_eq!(parse_language_name(name), Some(value));
            assert_eq!(language_name_name(value), Some(name));
        }
    }
}
