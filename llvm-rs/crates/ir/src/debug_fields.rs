//! The fields of each specialized metadata node and the values each takes:
//! `VISIT_MD_FIELDS` of every `LLParser::parseDI*`
//! (llvm/lib/AsmParser/LLParser.cpp). The parser checks a field's name and
//! value as it reads them, so an error is the first one in the source, as
//! in C++. The order of a table is C++'s: a missing required field is
//! reported in it.

use crate::debug;

/// The value a field takes: C++'s `MD*Field` and `Dwarf*Field` types.
#[derive(Clone, Copy)]
pub(crate) enum FieldType {
    /// `MDUnsignedField`: an unsigned integer up to a limit.
    Unsigned(u64),
    /// `MDSignedField`: an integer between two limits.
    Signed(i64, i64),
    /// `MDAPSIntField`: an integer of any width.
    Integer,
    /// `MDBoolField`.
    Bool,
    /// `MDStringField`.
    String,
    /// `MDStringField` with `EmptyIs::Error`.
    NonEmptyString,
    /// `MDField`.
    Node,
    /// `MDField` without `AllowNull`.
    NonNullNode,
    /// `MDFieldList`.
    NodeList,
    /// `MDSignedOrMDField`.
    SignedOrNode,
    /// `DISubrange`'s `count`: an integer from -1, or a node but not null.
    Count,
    /// `MDUnsignedOrMDField`.
    UnsignedOrNode,
    /// A name from one family, or its number.
    Named(&'static NamedField),
    /// `DIFlagField`.
    Flags,
    /// `DISPFlagField`.
    SubprogramFlags,
    /// `ChecksumKindField`.
    ChecksumKind,
}

/// A `Dwarf*Field` or `*KindField`: the names the lexer gives the field's
/// token kind, and what each stands for.
pub(crate) struct NamedField {
    /// "expected <what>" for another token, "invalid <what> '<name>'" for
    /// a name of the family that stands for nothing.
    pub what: &'static str,
    pub in_family: fn(&str) -> bool,
    pub parse: fn(&str) -> Option<u64>,
    pub limit: u64,
    /// Whether 0 may be written as a number (not for a dialect).
    pub zero: bool,
}

const fn named(
    what: &'static str,
    in_family: fn(&str) -> bool,
    parse: fn(&str) -> Option<u64>,
    limit: u64,
) -> NamedField {
    NamedField {
        what,
        in_family,
        parse,
        limit,
        zero: true,
    }
}

static TAG: NamedField = named(
    "DWARF tag",
    |name| name.starts_with("DW_TAG_"),
    debug::parse_tag,
    0xffff,
);
static MACINFO: NamedField = named(
    "DWARF macinfo type",
    |name| name.starts_with("DW_MACINFO_"),
    debug::parse_macinfo,
    0xff,
);
static VIRTUALITY: NamedField = named(
    "DWARF virtuality code",
    |name| name.starts_with("DW_VIRTUALITY_"),
    debug::parse_virtuality,
    2,
);
static ENUM_KIND: NamedField = named(
    "DWARF enum kind code",
    |name| name.starts_with("DW_APPLE_ENUM_KIND_"),
    debug::parse_enum_kind,
    1,
);
static LANGUAGE: NamedField = named(
    "DWARF language",
    |name| name.starts_with("DW_LANG_"),
    debug::parse_language,
    0xffff,
);
static LANGUAGE_NAME: NamedField = named(
    "DWARF source language name",
    |name| name.starts_with("DW_LNAME_"),
    debug::parse_language_name,
    u32::MAX as u64,
);
static DIALECT: NamedField = NamedField {
    what: "DWARF language dialect",
    in_family: |name| name.starts_with("DW_LLVM_LANG_DIALECT_"),
    parse: debug::parse_language_dialect,
    limit: 2,
    zero: false,
};
static CALLING_CONVENTION: NamedField = named(
    "DWARF calling convention",
    |name| name.starts_with("DW_CC_"),
    debug::parse_calling_convention,
    0xff,
);
static ENCODING: NamedField = named(
    "DWARF type attribute encoding",
    |name| name.starts_with("DW_ATE_"),
    debug::parse_attribute_encoding,
    0xff,
);
static EMISSION_KIND: NamedField = named(
    "emission kind",
    |name| {
        matches!(
            name,
            "NoDebug" | "FullDebug" | "LineTablesOnly" | "DebugDirectivesOnly"
        )
    },
    debug::parse_emission_kind,
    3,
);
static NAME_TABLE_KIND: NamedField = named(
    "nameTable kind",
    |name| matches!(name, "GNU" | "Apple" | "None" | "Default"),
    debug::parse_name_table_kind,
    3,
);
static FIXED_POINT_KIND: NamedField = named(
    "fixed-point kind",
    |name| matches!(name, "Binary" | "Decimal" | "Rational"),
    debug::parse_fixed_point_kind,
    2,
);

/// One field of a node.
pub(crate) struct Field {
    pub name: &'static str,
    pub ty: FieldType,
    pub required: bool,
}

const fn optional(name: &'static str, ty: FieldType) -> Field {
    Field {
        name,
        ty,
        required: false,
    }
}

const fn required(name: &'static str, ty: FieldType) -> Field {
    Field {
        name,
        ty,
        required: true,
    }
}

/// `LineField`, and every other `MDUnsignedField` up to `UINT32_MAX`.
const U32: FieldType = FieldType::Unsigned(u32::MAX as u64);
/// `ColumnField`, and `DILocalVariable`'s `arg`.
const U16: FieldType = FieldType::Unsigned(u16::MAX as u64);
const U64: FieldType = FieldType::Unsigned(u64::MAX);

use FieldType::{
    Bool, Flags, Named, Node, NonNullNode, SignedOrNode, String as Text, UnsignedOrNode,
};

static LOCATION: [Field; 8] = [
    optional("line", U32),
    optional("column", U16),
    required("scope", NonNullNode),
    optional("inlinedAt", Node),
    optional("isImplicitCode", Bool),
    optional("atomGroup", U64),
    optional("atomRank", FieldType::Unsigned(u8::MAX as u64)),
    optional("irlayers", Node),
];
static GENERIC: [Field; 3] = [
    required("tag", Named(&TAG)),
    optional("header", Text),
    optional("operands", FieldType::NodeList),
];
static SUBRANGE_TYPE: [Field; 12] = [
    optional("name", Text),
    optional("file", Node),
    optional("line", U32),
    optional("scope", Node),
    optional("baseType", Node),
    optional("size", UnsignedOrNode),
    optional("align", U32),
    optional("flags", Flags),
    optional("lowerBound", SignedOrNode),
    optional("upperBound", SignedOrNode),
    optional("stride", SignedOrNode),
    optional("bias", SignedOrNode),
];
static SUBRANGE: [Field; 4] = [
    optional("count", FieldType::Count),
    optional("lowerBound", SignedOrNode),
    optional("upperBound", SignedOrNode),
    optional("stride", SignedOrNode),
];
static GENERIC_SUBRANGE: [Field; 4] = [
    optional("count", SignedOrNode),
    optional("lowerBound", SignedOrNode),
    optional("upperBound", SignedOrNode),
    optional("stride", SignedOrNode),
];
static ENUMERATOR: [Field; 3] = [
    required("name", Text),
    required("value", FieldType::Integer),
    optional("isUnsigned", Bool),
];
static BASIC_TYPE: [Field; 11] = [
    optional("tag", Named(&TAG)),
    optional("name", Text),
    optional("file", Node),
    optional("line", U32),
    optional("scope", Node),
    optional("size", UnsignedOrNode),
    optional("align", U32),
    optional("dataSize", U32),
    optional("encoding", Named(&ENCODING)),
    optional("num_extra_inhabitants", U32),
    optional("flags", Flags),
];
static FIXED_POINT_TYPE: [Field; 13] = [
    optional("tag", Named(&TAG)),
    optional("name", Text),
    optional("file", Node),
    optional("line", U32),
    optional("scope", Node),
    optional("size", UnsignedOrNode),
    optional("align", U32),
    optional("encoding", Named(&ENCODING)),
    optional("flags", Flags),
    optional("kind", Named(&FIXED_POINT_KIND)),
    optional("factor", FieldType::Signed(i64::MIN, i64::MAX)),
    optional("numerator", FieldType::Integer),
    optional("denominator", FieldType::Integer),
];
static STRING_TYPE: [Field; 9] = [
    optional("tag", Named(&TAG)),
    optional("name", Text),
    optional("stringLength", Node),
    optional("stringLengthExpression", Node),
    optional("stringLocationExpression", Node),
    optional("size", UnsignedOrNode),
    optional("align", U32),
    optional("encoding", Named(&ENCODING)),
    optional("charType", Node),
];
static DERIVED_TYPE: [Field; 18] = [
    required("tag", Named(&TAG)),
    optional("name", Text),
    optional("file", Node),
    optional("line", U32),
    optional("scope", Node),
    required("baseType", Node),
    optional("size", UnsignedOrNode),
    optional("align", U32),
    optional("offset", UnsignedOrNode),
    optional("flags", Flags),
    optional("extraData", Node),
    optional("dwarfAddressSpace", U32),
    optional("annotations", Node),
    optional("ptrAuthKey", FieldType::Unsigned(7)),
    optional("ptrAuthIsAddressDiscriminated", Bool),
    optional("ptrAuthExtraDiscriminator", U16),
    optional("ptrAuthIsaPointer", Bool),
    optional("ptrAuthAuthenticatesNullValues", Bool),
];
static COMPOSITE_TYPE: [Field; 25] = [
    required("tag", Named(&TAG)),
    optional("name", Text),
    optional("file", Node),
    optional("line", U32),
    optional("scope", Node),
    optional("baseType", Node),
    optional("size", UnsignedOrNode),
    optional("align", U32),
    optional("offset", UnsignedOrNode),
    optional("flags", Flags),
    optional("elements", Node),
    optional("runtimeLang", Named(&LANGUAGE)),
    optional("enumKind", Named(&ENUM_KIND)),
    optional("vtableHolder", Node),
    optional("templateParams", Node),
    optional("identifier", Text),
    optional("discriminator", Node),
    optional("dataLocation", Node),
    optional("associated", Node),
    optional("allocated", Node),
    optional("rank", SignedOrNode),
    optional("annotations", Node),
    optional("num_extra_inhabitants", U32),
    optional("specification", Node),
    optional("bitStride", Node),
];
static SUBROUTINE_TYPE: [Field; 3] = [
    optional("flags", Flags),
    optional("cc", Named(&CALLING_CONVENTION)),
    required("types", Node),
];
static FILE: [Field; 5] = [
    required("filename", Text),
    required("directory", Text),
    optional("checksumkind", FieldType::ChecksumKind),
    optional("checksum", Text),
    optional("source", Text),
];
static COMPILE_UNIT: [Field; 23] = [
    required("file", NonNullNode),
    optional("language", Named(&LANGUAGE)),
    optional("sourceLanguageName", Named(&LANGUAGE_NAME)),
    optional("sourceLanguageVersion", U32),
    optional("producer", Text),
    optional("isOptimized", Bool),
    optional("flags", Text),
    optional("runtimeVersion", U32),
    optional("splitDebugFilename", Text),
    optional("emissionKind", Named(&EMISSION_KIND)),
    optional("enums", Node),
    optional("retainedTypes", Node),
    optional("globals", Node),
    optional("imports", Node),
    optional("macros", Node),
    optional("dwoId", U64),
    optional("splitDebugInlining", Bool),
    optional("debugInfoForProfiling", Bool),
    optional("nameTableKind", Named(&NAME_TABLE_KIND)),
    optional("rangesBaseAddress", Bool),
    optional("sysroot", Text),
    optional("sdk", Text),
    optional("dialect", Named(&DIALECT)),
];
static SUBPROGRAM: [Field; 24] = [
    optional("scope", Node),
    optional("name", Text),
    optional("linkageName", Text),
    optional("file", Node),
    optional("line", U32),
    required("type", NonNullNode),
    optional("isLocal", Bool),
    optional("isDefinition", Bool),
    optional("scopeLine", U32),
    optional("containingType", Node),
    optional("virtuality", Named(&VIRTUALITY)),
    optional("virtualIndex", U32),
    optional(
        "thisAdjustment",
        FieldType::Signed(i32::MIN as i64, i32::MAX as i64),
    ),
    optional("flags", Flags),
    optional("spFlags", FieldType::SubprogramFlags),
    optional("isOptimized", Bool),
    optional("unit", Node),
    optional("templateParams", Node),
    optional("declaration", Node),
    optional("retainedNodes", Node),
    optional("thrownTypes", Node),
    optional("annotations", Node),
    optional("targetFuncName", Text),
    optional("keyInstructions", Bool),
];
static LEXICAL_BLOCK: [Field; 4] = [
    required("scope", NonNullNode),
    optional("file", Node),
    optional("line", U32),
    optional("column", U16),
];
static LEXICAL_BLOCK_FILE: [Field; 3] = [
    required("scope", NonNullNode),
    optional("file", Node),
    required("discriminator", U32),
];
static COMMON_BLOCK: [Field; 5] = [
    required("scope", Node),
    optional("declaration", Node),
    optional("name", Text),
    optional("file", Node),
    optional("line", U32),
];
static NAMESPACE: [Field; 3] = [
    required("scope", Node),
    optional("name", Text),
    optional("exportSymbols", Bool),
];
static MACRO: [Field; 4] = [
    required("type", Named(&MACINFO)),
    optional("line", U32),
    required("name", Text),
    optional("value", Text),
];
static MACRO_FILE: [Field; 4] = [
    optional("type", Named(&MACINFO)),
    optional("line", U32),
    required("file", Node),
    optional("nodes", Node),
];
static MODULE: [Field; 8] = [
    required("scope", Node),
    required("name", Text),
    optional("configMacros", Text),
    optional("includePath", Text),
    optional("apinotes", Text),
    optional("file", Node),
    optional("line", U32),
    optional("isDecl", Bool),
];
static TEMPLATE_TYPE_PARAMETER: [Field; 3] = [
    optional("name", Text),
    required("type", Node),
    optional("defaulted", Bool),
];
static TEMPLATE_VALUE_PARAMETER: [Field; 5] = [
    optional("tag", Named(&TAG)),
    optional("name", Text),
    optional("type", Node),
    optional("defaulted", Bool),
    required("value", Node),
];
static GLOBAL_VARIABLE: [Field; 12] = [
    optional("name", FieldType::NonEmptyString),
    optional("scope", Node),
    optional("linkageName", Text),
    optional("file", Node),
    optional("line", U32),
    optional("type", Node),
    optional("isLocal", Bool),
    optional("isDefinition", Bool),
    optional("templateParams", Node),
    optional("declaration", Node),
    optional("align", U32),
    optional("annotations", Node),
];
static LOCAL_VARIABLE: [Field; 9] = [
    required("scope", NonNullNode),
    optional("name", Text),
    optional("arg", U16),
    optional("file", Node),
    optional("line", U32),
    optional("type", Node),
    optional("flags", Flags),
    optional("align", U32),
    optional("annotations", Node),
];
static LABEL: [Field; 7] = [
    required("scope", NonNullNode),
    required("name", Text),
    required("file", Node),
    required("line", U32),
    optional("column", U16),
    optional("isArtificial", Bool),
    optional("coroSuspendIdx", U64),
];
static GLOBAL_VARIABLE_EXPRESSION: [Field; 2] = [required("var", Node), required("expr", Node)];
static OBJC_PROPERTY: [Field; 7] = [
    optional("name", Text),
    optional("file", Node),
    optional("line", U32),
    optional("setter", Text),
    optional("getter", Text),
    optional("attributes", U32),
    optional("type", Node),
];
static IMPORTED_ENTITY: [Field; 7] = [
    required("tag", Named(&TAG)),
    required("scope", Node),
    optional("entity", Node),
    optional("file", Node),
    optional("line", U32),
    optional("name", Text),
    optional("elements", Node),
];

/// The fields of the node spelled `!<tag>(...)`, at most 32; none for a
/// node without fields.
pub(crate) fn fields(tag: &str) -> &'static [Field] {
    match tag {
        "DILocation" => &LOCATION,
        "DIDerivedType" => &DERIVED_TYPE,
        "DICompositeType" => &COMPOSITE_TYPE,
        "DISubprogram" => &SUBPROGRAM,
        "DILocalVariable" => &LOCAL_VARIABLE,
        "DILexicalBlock" => &LEXICAL_BLOCK,
        "DILexicalBlockFile" => &LEXICAL_BLOCK_FILE,
        "DITemplateTypeParameter" => &TEMPLATE_TYPE_PARAMETER,
        "DITemplateValueParameter" => &TEMPLATE_VALUE_PARAMETER,
        "DISubroutineType" => &SUBROUTINE_TYPE,
        "DINamespace" => &NAMESPACE,
        "DIImportedEntity" => &IMPORTED_ENTITY,
        "DIEnumerator" => &ENUMERATOR,
        "DIBasicType" => &BASIC_TYPE,
        "DIStringType" => &STRING_TYPE,
        "DIFixedPointType" => &FIXED_POINT_TYPE,
        "DISubrangeType" => &SUBRANGE_TYPE,
        "DISubrange" => &SUBRANGE,
        "DIGenericSubrange" => &GENERIC_SUBRANGE,
        "DIFile" => &FILE,
        "DICompileUnit" => &COMPILE_UNIT,
        "DIGlobalVariable" => &GLOBAL_VARIABLE,
        "DIGlobalVariableExpression" => &GLOBAL_VARIABLE_EXPRESSION,
        "DILabel" => &LABEL,
        "DIMacro" => &MACRO,
        "DIMacroFile" => &MACRO_FILE,
        "DICommonBlock" => &COMMON_BLOCK,
        "DIModule" => &MODULE,
        "DIObjCProperty" => &OBJC_PROPERTY,
        "GenericDINode" => &GENERIC,
        _ => &[],
    }
}
