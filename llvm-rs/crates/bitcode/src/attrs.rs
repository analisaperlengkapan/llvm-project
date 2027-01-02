//! Attribute-list encoding for the LLVM bitcode subset.
//!
//! The IR keeps attributes as their textual spelling.  This module translates
//! the spellings we support to and from the PARAMATTR records used by LLVM.

use std::sync::Arc;

use llvm_rust_ir::attrs::{captures_text, fp_class_mask, fp_class_names};
use llvm_rust_ir::names::{unescape_bytes, write_quoted_bytes};
use llvm_rust_ir::ty::{write_attribute_type, write_i128, write_u64};
use llvm_rust_ir::{Attribute, Module, TypeId, TypeTable};
use llvm_rust_support::{Error, FastHashMap, Result};

use crate::bitstream::Record;

pub(crate) const PARAMATTR_CODE_ENTRY: u64 = 2;
pub(crate) const PARAMATTR_GRP_CODE_ENTRY: u64 = 3;

const FUNCTION_INDEX: u32 = u32::MAX;

/// `IntegerType::MAX_INT_BITS`.
const MAX_INT_BITS: u64 = 1 << 23;

/// Expands `#N` references and returns the concrete attributes in `attrs`.
///
/// LLVM applies numbered groups after inline attributes, so a group wins over
/// an earlier inline value for the same string key.
pub(crate) fn expand_attributes(
    module: &Module,
    attrs: &Arc<Vec<Attribute>>,
) -> Result<Arc<Vec<Attribute>>> {
    if attrs.is_empty()
        || attrs
            .iter()
            .all(|attr| !attr.0.trim_start().starts_with('#') && attr.0.trim() == attr.0)
    {
        return Ok(Arc::clone(attrs));
    }
    let mut expanded = Vec::with_capacity(attrs.len());
    let mut groups = Vec::new();
    for attr in attrs.iter() {
        if attr.0.trim_start().starts_with('#') {
            groups.push(attr);
        } else {
            expanded.push(Attribute(attr.0.trim().to_string()));
        }
    }
    for attr in groups {
        expand_attribute(module, attr, 0, &mut expanded)?;
    }
    Ok(Arc::new(expanded))
}

fn expand_attribute(
    module: &Module,
    attr: &Attribute,
    depth: usize,
    out: &mut Vec<Attribute>,
) -> Result<()> {
    expand_attribute_text(module, &attr.0, depth, out)
}

fn expand_attribute_text(
    module: &Module,
    text: &str,
    depth: usize,
    out: &mut Vec<Attribute>,
) -> Result<()> {
    let text = text.trim();
    let Some(number) = text.strip_prefix('#') else {
        out.push(Attribute(text.to_string()));
        return Ok(());
    };
    if depth > 8 {
        return Err(Error::bitcode("attribute group reference cycle"));
    }
    let number = number
        .parse::<u32>()
        .map_err(|_| Error::bitcode(format!("invalid attribute group `{text}`")))?;
    // Split once per module: splitting the text for each reference made
    // writing quadratic in the size of the module.
    let parts = match module.attr_group_parts(number) {
        None => return Ok(()),
        Some(Err(error)) => return Err(Error::bitcode(error)),
        Some(Ok(parts)) => parts,
    };
    out.reserve(parts.len());
    for part in parts {
        expand_attribute_text(module, part, depth + 1, out)?;
    }
    Ok(())
}

/// Identity used when LLVM merges two attribute groups for the same slot.
///
/// Two attributes share a key exactly when they encode to the same kind, so a
/// merged list holds each kind once and its order does not change what it
/// means (the writer shares one group between such lists). Every
/// parameterised kind needs a key here, or its values would all survive a
/// merge; `keys_follow_the_encoded_kind` checks each one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AttributeKey {
    Enum(u64),
    Int(u64),
    Type(u64),
    String(Vec<u8>),
    Memory,
    Range,
    RangeList,
    Raw(String),
}

fn attribute_key(attr: &Attribute) -> AttributeKey {
    let text = attr.0.trim();
    if text.starts_with('"') {
        if let Some(kind) = string_attribute_kind(text) {
            return AttributeKey::String(kind);
        }
        return AttributeKey::Raw(text.to_string());
    }
    if text.starts_with("memory(") {
        return AttributeKey::Memory;
    }
    if text.starts_with("range(") {
        return AttributeKey::Range;
    }
    if text.starts_with("initializes(") {
        return AttributeKey::RangeList;
    }
    if let Some(code) = int_attribute_code(text) {
        return AttributeKey::Int(code);
    }
    if let Some(code) = type_attribute_code(text) {
        return AttributeKey::Type(code);
    }
    if let Some(code) = enum_attribute_code(text) {
        return AttributeKey::Enum(code);
    }
    AttributeKey::Raw(text.to_string())
}

fn insert_memory_attribute(attrs: &mut Vec<Attribute>, attr: Attribute) {
    let position = attrs
        .iter()
        .position(|existing| !matches!(attribute_key(existing), AttributeKey::Enum(_)))
        .unwrap_or(attrs.len());
    attrs.insert(position, attr);
}

fn int_attribute_code(text: &str) -> Option<u64> {
    if text.starts_with("align ") || text.starts_with("align(") || text.starts_with("align=") {
        Some(1)
    } else if text.starts_with("alignstack ")
        || text.starts_with("alignstack(")
        || text.starts_with("alignstack=")
    {
        Some(25)
    } else if text.starts_with("allocsize(") {
        Some(51)
    } else if text.starts_with("vscale_range(") {
        Some(74)
    } else if text.starts_with("dereferenceable(") {
        Some(41)
    } else if text.starts_with("dereferenceable_or_null(") {
        Some(42)
    } else if text == "uwtable" || text.starts_with("uwtable(") {
        Some(33)
    } else if text.starts_with("nofpclass(") {
        Some(87)
    } else if text.starts_with("allockind(") {
        Some(82)
    } else if text == "dead_on_return" || text.starts_with("dead_on_return(") {
        Some(103)
    } else if text.starts_with("captures(") {
        Some(102)
    } else if text.starts_with("denormal_fpenv(") {
        Some(106)
    } else {
        None
    }
}

fn type_attribute_code(text: &str) -> Option<u64> {
    for (name, code) in [
        ("byval", 3),
        ("sret", 29),
        ("inalloca", 38),
        ("preallocated", 65),
        ("byref", 69),
        ("elementtype", 77),
    ] {
        if text == name
            || text
                .strip_prefix(name)
                .is_some_and(|rest| rest.starts_with('('))
        {
            return Some(code);
        }
    }
    None
}

/// Merges `incoming` into `existing` with LLVM's last-writer-wins rule for
/// attributes of the same kind or string key.
#[cfg(test)]
pub(crate) fn merge_attributes(existing: &mut Vec<Attribute>, incoming: &[Attribute]) {
    deduplicate_attributes(existing);
    let mut positions: FastHashMap<AttributeKey, usize> = existing
        .iter()
        .enumerate()
        .map(|(index, attr)| (attribute_key(attr), index))
        .collect();
    merge_attributes_at(existing, &mut positions, incoming);
}

/// Merges many attribute lists in turn with one positions map, so repeated
/// groups in one bitcode list cost their total length, not the growing
/// length of `existing` once per group.
pub(crate) fn merge_attribute_slices(existing: &mut Vec<Attribute>, incoming: &[&[Attribute]]) {
    deduplicate_attributes(existing);
    let mut positions: FastHashMap<AttributeKey, usize> = existing
        .iter()
        .enumerate()
        .map(|(index, attr)| (attribute_key(attr), index))
        .collect();
    for attrs in incoming {
        merge_attributes_at(existing, &mut positions, attrs);
    }
}

/// `merge_attributes` with the caller keeping the positions of the keys
/// in `existing`: merging many lists in turn then costs their total length,
/// not the length of `existing` once per list.
fn merge_attributes_at(
    existing: &mut Vec<Attribute>,
    positions: &mut FastHashMap<AttributeKey, usize>,
    incoming: &[Attribute],
) {
    for attr in incoming {
        if is_absent_attribute(attr) {
            continue;
        }
        let key = attribute_key(attr);
        if let Some(&position) = positions.get(&key) {
            existing[position] = attr.clone();
        } else {
            positions.insert(key, existing.len());
            existing.push(attr.clone());
        }
    }
}

fn is_absent_attribute(attr: &Attribute) -> bool {
    llvm_rust_ir::is_absent_vscale_range(&attr.0)
}

fn string_kind_without_escape(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('"')?;
    let end = rest.find('"')?;
    let kind = &rest[..end];
    (!kind.contains('\\')).then_some(kind)
}

fn attribute_kind_name(text: &str) -> &str {
    string_kind_without_escape(text)
        .unwrap_or_else(|| text.split([' ', '(', '=']).next().unwrap_or(text))
}

fn same_attribute_kind(left: &Attribute, right: &Attribute) -> bool {
    let left_text = left.0.trim();
    let right_text = right.0.trim();
    if left_text == right_text {
        return true;
    }
    if attribute_kind_name(left_text) != attribute_kind_name(right_text) {
        return false;
    }
    if let (Some(left_kind), Some(right_kind)) = (
        string_kind_without_escape(left_text),
        string_kind_without_escape(right_text),
    ) {
        return left_kind == right_kind;
    }
    attribute_key(left) == attribute_key(right)
}

/// Collapses duplicate attributes in one decoded group, keeping the last value
/// for each kind or string key.
pub(crate) fn deduplicate_attributes(attrs: &mut Vec<Attribute>) {
    // Most groups hold a handful of attributes. A linear scan avoids building
    // and hashing a map, and string kinds are compared as slices, for every
    // group in a module that has one group per function.
    if attrs.len() <= 8 {
        let mut write = 0;
        for read in 0..attrs.len() {
            if is_absent_attribute(&attrs[read]) {
                continue;
            }
            let duplicate =
                (0..write).find(|&position| same_attribute_kind(&attrs[position], &attrs[read]));
            if let Some(position) = duplicate {
                attrs[position] = attrs[read].clone();
            } else {
                if write != read {
                    attrs.swap(write, read);
                }
                write += 1;
            }
        }
        attrs.truncate(write);
        return;
    }
    let mut positions: FastHashMap<AttributeKey, usize> = FastHashMap::default();
    let mut write = 0;
    for read in 0..attrs.len() {
        if is_absent_attribute(&attrs[read]) {
            continue;
        }
        let key = attribute_key(&attrs[read]);
        if let Some(&position) = positions.get(&key) {
            attrs[position] = attrs[read].clone();
        } else {
            positions.insert(key, write);
            if write != read {
                attrs.swap(write, read);
            }
            write += 1;
        }
    }
    attrs.truncate(write);
}

/// Encodes one attribute as the operands of a PARAMATTR group entry.
#[cfg(test)]
pub(crate) fn encode_attribute(attr: &Attribute) -> Result<Vec<u64>> {
    let mut operands = Vec::with_capacity(8);
    encode_attribute_into(attr, &mut operands)?;
    Ok(operands)
}

/// How the error for a string attribute that bitcode cannot hold starts.
pub const NUL_IN_ATTRIBUTE: &str = "a string attribute with a NUL character has no bitcode form";

/// Appends one encoded attribute to `operands`.
pub(crate) fn encode_attribute_into(attr: &Attribute, operands: &mut Vec<u64>) -> Result<()> {
    let text = attr.0.trim();
    if let Some((kind, value)) = parse_string_attribute(text)? {
        // A NUL ends the string in the record. C++ writes one inside it, and
        // cannot read the file back (divergence D-0030).
        if kind.contains(&0) || value.as_ref().is_some_and(|value| value.contains(&0)) {
            return Err(Error::bitcode(format!("{NUL_IN_ATTRIBUTE}: {text}")));
        }
        operands.push(if value.is_some() { 4 } else { 3 });
        operands.extend(kind.into_iter().map(u64::from));
        operands.push(0);
        if let Some(value) = value {
            operands.extend(value.into_iter().map(u64::from));
            operands.push(0);
        }
        return Ok(());
    }
    if let Some(value) = text
        .strip_prefix("align ")
        .or_else(|| {
            text.strip_prefix("align(")
                .and_then(|value| value.strip_suffix(')'))
        })
        .or_else(|| text.strip_prefix("align="))
    {
        operands.extend_from_slice(&[1, 1, parse_u64(value.trim(), "align")?]);
        return Ok(());
    }
    if let Some(value) = text
        .strip_prefix("alignstack ")
        .or_else(|| {
            text.strip_prefix("alignstack(")
                .and_then(|value| value.strip_suffix(')'))
        })
        .or_else(|| text.strip_prefix("alignstack="))
    {
        operands.extend_from_slice(&[1, 25, parse_u64(value.trim(), "alignstack")?]);
        return Ok(());
    }
    if let Some((first, second)) = parse_u32_pair(text, "allocsize") {
        let second = second.filter(|value| *value != u32::MAX);
        if second == Some(first) {
            return Err(Error::bitcode(
                "'allocsize' indices can't refer to the same parameter",
            ));
        }
        operands.extend_from_slice(&[
            1,
            51,
            (u64::from(first) << 32) | u64::from(second.unwrap_or(u32::MAX)),
        ]);
        return Ok(());
    }
    if let Some((first, second)) = parse_u32_pair(text, "vscale_range") {
        operands.extend_from_slice(&[
            1,
            74,
            (u64::from(first) << 32) | u64::from(second.unwrap_or(first)),
        ]);
        return Ok(());
    }
    if let Some(value) = text
        .strip_prefix("dereferenceable(")
        .and_then(|value| value.strip_suffix(')'))
    {
        operands.extend_from_slice(&[1, 41, parse_u64(value, "dereferenceable")?]);
        return Ok(());
    }
    if let Some(value) = text
        .strip_prefix("dereferenceable_or_null(")
        .and_then(|value| value.strip_suffix(')'))
    {
        operands.extend_from_slice(&[1, 42, parse_u64(value, "dereferenceable_or_null")?]);
        return Ok(());
    }
    if text == "uwtable" {
        operands.extend_from_slice(&[1, 33, 2]);
        return Ok(());
    }
    if text == "uwtable(sync)" {
        operands.extend_from_slice(&[1, 33, 1]);
        return Ok(());
    }
    if text == "uwtable(async)" {
        operands.extend_from_slice(&[1, 33, 2]);
        return Ok(());
    }
    if let Some(value) = text
        .strip_prefix("nofpclass(")
        .and_then(|value| value.strip_suffix(')'))
    {
        operands.extend_from_slice(&[1, 87, parse_fpclass(value)?]);
        return Ok(());
    }
    if text.starts_with("allockind(") {
        let mask = llvm_rust_ir::parse_allockind(text)
            .ok_or_else(|| Error::bitcode(format!("invalid allockind attribute `{text}`")))?;
        operands.extend_from_slice(&[1, 82, mask]);
        return Ok(());
    }
    if let Some((bitwidth, lower, upper)) = parse_range_attribute(text)? {
        if bitwidth <= 64 {
            operands.extend_from_slice(&[
                7,
                92,
                u64::from(bitwidth),
                encode_signed(lower as i64),
                encode_signed(upper as i64),
            ]);
        } else {
            let lower = wide_range_words(lower, bitwidth);
            let upper = wide_range_words(upper, bitwidth);
            operands.extend_from_slice(&[
                7,
                92,
                u64::from(bitwidth),
                lower.len() as u64 | ((upper.len() as u64) << 32),
            ]);
            operands.extend(
                lower
                    .iter()
                    .chain(&upper)
                    .map(|&word| encode_signed(word as i64)),
            );
        }
        return Ok(());
    }
    if let Some(ranges) = parse_initializes_attribute(text)? {
        operands.extend_from_slice(&[8, 94, ranges.len() as u64, 64]);
        for (lower, upper) in ranges {
            operands.push(encode_signed(lower));
            operands.push(encode_signed(upper));
        }
        return Ok(());
    }
    if text.starts_with("memory(") {
        let parsed = parse_memory_attribute_parts(text)
            .ok_or_else(|| Error::bitcode(format!("unsupported memory attribute `{text}`")))?;
        let other = parsed.effects.get(MEM_OTHER);
        let errno = parsed.errno.unwrap_or(other);
        // Version 2 stores errno in bits 4-5, other memory in bits 6-7, and
        // target memory in bits 8-11. Always emit it so target memory defaults
        // to the other-memory effect instead of the legacy upgrade's none.
        let payload = u64::from(parsed.effects.get(MEM_ARG))
            | (u64::from(parsed.effects.get(MEM_INACCESSIBLE)) << 2)
            | (u64::from(errno) << 4)
            | (u64::from(other) << 6)
            | (u64::from(parsed.target0) << 8)
            | (u64::from(parsed.target1) << 10);
        let value = (2u64 << 56) | payload;
        operands.extend_from_slice(&[1, 86, value]);
        return Ok(());
    }
    if let Some(value) = parse_captures(text)? {
        operands.extend_from_slice(&[1, 102, value]);
        return Ok(());
    }
    if let Some(value) = parse_denormal_fpenv(text)? {
        operands.extend_from_slice(&[1, 106, value]);
        return Ok(());
    }
    if text == "dead_on_return" {
        operands.extend_from_slice(&[1, 103, u64::MAX]);
        return Ok(());
    }
    if let Some(value) = text
        .strip_prefix("dead_on_return(")
        .and_then(|value| value.strip_suffix(')'))
    {
        operands.extend_from_slice(&[1, 103, parse_u64(value, "dead_on_return")?]);
        return Ok(());
    }
    if let Some(code) = enum_attribute_code(text) {
        operands.extend_from_slice(&[0, code]);
        return Ok(());
    }
    Err(Error::bitcode(format!(
        "unsupported attribute in bitcode writer: `{text}`"
    )))
}

fn parse_captures(text: &str) -> Result<Option<u64>> {
    if !text.starts_with("captures(") {
        return Ok(None);
    }
    let (other, ret) = llvm_rust_ir::attrs::parse_captures(text)
        .ok_or_else(|| Error::bitcode(format!("invalid captures attribute `{text}`")))?;
    Ok(Some((u64::from(other) << 4) | u64::from(ret)))
}

fn format_captures(value: u64) -> String {
    captures_text(((value >> 4) & 0xf) as u8, (value & 0xf) as u8)
}

fn parse_denormal_fpenv(text: &str) -> Result<Option<u64>> {
    let Some(inner) = text
        .strip_prefix("denormal_fpenv(")
        .and_then(|value| value.strip_suffix(')'))
    else {
        return Ok(None);
    };
    let mut default = None;
    let mut f32 = None;
    for part in inner.split(',') {
        let part = part.trim();
        if let Some(mode) = part.strip_prefix("float:") {
            f32 = Some(parse_denormal_mode(mode.trim())?);
        } else {
            default = Some(parse_denormal_mode(part)?);
        }
    }
    let default = default.unwrap_or(0);
    let f32 = f32.unwrap_or(default);
    Ok(Some(u64::from(default) | (u64::from(f32) << 4)))
}

fn parse_denormal_mode(text: &str) -> Result<u8> {
    let mut modes = text.split('|');
    let output = denormal_mode_value(modes.next().unwrap_or("").trim())?;
    let input = match modes.next() {
        Some(input) => denormal_mode_value(input.trim())?,
        None => output,
    };
    if modes.next().is_some() {
        return Err(Error::bitcode(format!("invalid denormal mode `{text}`")));
    }
    Ok((input << 2) | output)
}

fn denormal_mode_value(text: &str) -> Result<u8> {
    match text {
        "ieee" => Ok(0),
        "preservesign" => Ok(1),
        "positivezero" => Ok(2),
        "dynamic" => Ok(3),
        _ => Err(Error::bitcode(format!("invalid denormal mode `{text}`"))),
    }
}

fn denormal_mode_name(value: u8) -> &'static str {
    match value {
        0 => "ieee",
        1 => "preservesign",
        2 => "positivezero",
        3 => "dynamic",
        _ => "invalid",
    }
}

fn format_denormal_mode(value: u8) -> String {
    let output = value & 3;
    let input = (value >> 2) & 3;
    let mut text = String::from(denormal_mode_name(output));
    if input != output {
        text.push('|');
        text.push_str(denormal_mode_name(input));
    }
    text
}

fn format_denormal_fpenv(value: u64) -> Result<String> {
    if value & !0xff != 0 {
        return Err(Error::bitcode(format!(
            "unsupported denormal_fpenv value {value}"
        )));
    }
    let default = (value & 0xf) as u8;
    let f32 = ((value >> 4) & 0xf) as u8;
    let mut text = String::from("denormal_fpenv(");
    if default == f32 {
        text.push_str(&format_denormal_mode(default));
    } else if default == 0 {
        text.push_str("float: ");
        text.push_str(&format_denormal_mode(f32));
    } else {
        text.push_str(&format_denormal_mode(default));
        text.push_str(", float: ");
        text.push_str(&format_denormal_mode(f32));
    }
    text.push(')');
    Ok(text)
}

fn parse_range_attribute(text: &str) -> Result<Option<(u32, i128, i128)>> {
    let Some(inner) = text
        .strip_prefix("range(")
        .and_then(|value| value.strip_suffix(')'))
    else {
        return Ok(None);
    };
    let mut parts = inner.splitn(2, char::is_whitespace);
    let ty = parts
        .next()
        .ok_or_else(|| Error::bitcode("range attribute is missing its integer type"))?
        .trim();
    let bounds = parts
        .next()
        .ok_or_else(|| Error::bitcode("range attribute is missing its bounds"))?
        .trim();
    let bitwidth = ty
        .strip_prefix('i')
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value != 0)
        .ok_or_else(|| Error::bitcode(format!("invalid range attribute `{text}`")))?;
    let (lower, upper) = bounds
        .split_once(',')
        .ok_or_else(|| Error::bitcode(format!("invalid range attribute `{text}`")))?;
    let lower = parse_signed_i128(lower.trim())
        .ok_or_else(|| Error::bitcode(format!("invalid range lower bound in `{text}`")))?;
    let upper = parse_signed_i128(upper.trim())
        .ok_or_else(|| Error::bitcode(format!("invalid range upper bound in `{text}`")))?;
    let lower = canonical_range_bound(bitwidth, lower, text)?;
    let upper = canonical_range_bound(bitwidth, upper, text)?;
    if lower == upper && lower != 0 {
        return Err(Error::bitcode(
            "the range should not represent the full or empty set!",
        ));
    }
    Ok(Some((bitwidth, lower, upper)))
}

fn parse_signed_i128(text: &str) -> Option<i128> {
    if let Some(rest) = text.strip_prefix('-') {
        let value = rest.parse::<u128>().ok()?;
        if value > i128::MAX as u128 + 1 {
            return None;
        }
        Some(value.wrapping_neg() as i128)
    } else {
        let value = text.parse::<u128>().ok()?;
        if value > i128::MAX as u128 {
            return None;
        }
        Some(value as i128)
    }
}

fn canonical_range_bound(bitwidth: u32, value: i128, text: &str) -> Result<i128> {
    if bitwidth == 0 {
        return Err(Error::bitcode(format!(
            "invalid zero-width range attribute in `{text}`"
        )));
    }
    if bitwidth >= 128 {
        return Ok(value);
    }
    let unused = 128 - bitwidth;
    // The value as a signed or as an unsigned number of `bitwidth` bits.
    let signed = value << unused >> unused;
    let unsigned = ((value as u128) << unused >> unused) as i128;
    if value != signed && value != unsigned {
        return Err(Error::bitcode(format!(
            "integer is too large for the bit width of specified type in `{text}`"
        )));
    }
    Ok(signed)
}

/// The high word of a negative number of `bitwidth` bits.
fn high_word_mask(bitwidth: u32) -> u64 {
    u64::MAX >> ((64 - bitwidth % 64) % 64)
}

/// The words of `value` as a number of `bitwidth` bits, without the high
/// ones that are zero (`APInt::getActiveWords`; there is always one).
///
/// requires: bitwidth > 0
fn wide_range_words(value: i128, bitwidth: u32) -> Vec<u64> {
    let total = bitwidth.div_ceil(64) as usize;
    let mut words = vec![value as u64, (value >> 64) as u64];
    if value < 0 {
        words.resize(total, u64::MAX);
        words[total - 1] &= high_word_mask(bitwidth);
    }
    while words.len() > 1 && words.last() == Some(&0) {
        words.pop();
    }
    words
}

/// Reads what `wide_range_words` writes, as a signed number.
fn read_wide_range(
    operands: &[u64],
    cursor: &mut usize,
    words: u32,
    bitwidth: u32,
) -> Result<i128> {
    let total = bitwidth.div_ceil(64) as usize;
    let count = words as usize;
    if count == 0 || count > total {
        return Err(Error::bitcode("invalid range word count"));
    }
    let end = cursor
        .checked_add(count)
        .filter(|end| *end <= operands.len())
        .ok_or_else(|| Error::bitcode("truncated range attribute"))?;
    let words = &operands[*cursor..end];
    *cursor = end;
    let word = |index: usize| {
        words
            .get(index)
            .map_or(0, |&word| decode_signed(word) as u64)
    };
    // Omitted high words are zero, even when the low word has bit 63 set.
    let value = (u128::from(word(0)) | u128::from(word(1)) << 64) as i128;
    if bitwidth <= 128 {
        let unused = 128 - bitwidth;
        return Ok(value << unused >> unused);
    }
    // The text form has bounds of 128 bits: the words above must extend them.
    let extends = if value < 0 {
        count == total
            && (2..total - 1).all(|index| word(index) == u64::MAX)
            && word(total - 1) == high_word_mask(bitwidth)
    } else {
        (2..count).all(|index| word(index) == 0)
    };
    if !extends {
        return Err(Error::bitcode(
            "bounds of a constant range wider than 128 bits are not supported",
        ));
    }
    Ok(value)
}

fn parse_initializes_attribute(text: &str) -> Result<Option<Vec<(i64, i64)>>> {
    let Some(inner) = text
        .strip_prefix("initializes(")
        .and_then(|value| value.strip_suffix(')'))
    else {
        return Ok(None);
    };
    let mut rest = inner.trim();
    let mut ranges = Vec::with_capacity(2);
    while !rest.is_empty() {
        let Some(after_open) = rest.strip_prefix('(') else {
            return Err(Error::bitcode(format!(
                "invalid initializes attribute `{text}`"
            )));
        };
        let Some(close) = after_open.find(')') else {
            return Err(Error::bitcode(format!(
                "invalid initializes attribute `{text}`"
            )));
        };
        let bounds = &after_open[..close];
        rest = after_open[close + 1..].trim_start();
        if let Some(after_comma) = rest.strip_prefix(',') {
            rest = after_comma.trim_start();
        } else if !rest.is_empty() {
            return Err(Error::bitcode(format!(
                "invalid initializes attribute `{text}`"
            )));
        }
        let (lower, upper) = bounds
            .split_once(',')
            .ok_or_else(|| Error::bitcode(format!("invalid initializes range `{bounds}`")))?;
        let lower = lower
            .trim()
            .parse::<i64>()
            .map_err(|_| Error::bitcode(format!("invalid initializes lower bound `{lower}`")))?;
        let upper = upper
            .trim()
            .parse::<i64>()
            .map_err(|_| Error::bitcode(format!("invalid initializes upper bound `{upper}`")))?;
        ranges.push((lower, upper));
    }
    if ranges.is_empty() {
        return Err(Error::bitcode("initializes requires at least one range"));
    }
    validate_ordered_ranges(&ranges)?;
    Ok(Some(ranges))
}

fn validate_ordered_ranges(ranges: &[(i64, i64)]) -> Result<()> {
    let mut previous_upper = None;
    for &(lower, upper) in ranges {
        if lower >= upper {
            return Err(Error::bitcode(
                "initializes ranges must be non-empty and ordered",
            ));
        }
        if let Some(previous) = previous_upper
            && lower <= previous
        {
            return Err(Error::bitcode(
                "initializes ranges must be ordered, non-overlapping, and non-adjacent",
            ));
        }
        previous_upper = Some(upper);
    }
    Ok(())
}

fn encode_signed(value: i64) -> u64 {
    if value >= 0 {
        (value as u64) << 1
    } else {
        (((-(value as i128)) as u64) << 1) | 1
    }
}

fn decode_signed(value: u64) -> i64 {
    if value & 1 == 0 {
        (value >> 1) as i64
    } else if value == 1 {
        i64::MIN
    } else {
        -((value >> 1) as i64)
    }
}

fn parse_u32_pair(text: &str, name: &str) -> Option<(u32, Option<u32>)> {
    let inner = text
        .strip_prefix(name)?
        .strip_prefix('(')?
        .strip_suffix(')')?;
    let mut parts = inner.split(',');
    let first = parts.next()?.trim().parse().ok()?;
    let second = parts
        .next()
        .map(|value| value.trim().parse())
        .transpose()
        .ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((first, second))
}

fn parse_fpclass(text: &str) -> Result<u64> {
    if let Ok(value) = text.trim().parse::<u64>() {
        return Ok(value);
    }
    let mut mask = 0u64;
    for name in text.split_whitespace().filter(|name| *name != "none") {
        mask |= fp_class_mask(name)
            .ok_or_else(|| Error::bitcode(format!("unknown fpclass name `{name}`")))?;
    }
    Ok(mask)
}

type ParsedStringAttribute = Option<(Vec<u8>, Option<Vec<u8>>)>;

/// The kind of a string attribute that `parse_string_attribute` accepts.
/// The value is checked but not unescaped: keying an attribute must not
/// copy a long value.
fn string_attribute_kind(text: &str) -> Option<Vec<u8>> {
    let end = text.get(1..)?.find('"')? + 1;
    let kind = unescape_bytes(&text[1..end])?;
    let rest = text[end + 1..].trim();
    if rest.is_empty() {
        return Some(kind);
    }
    let rest = rest.strip_prefix('=')?.trim();
    if !rest.starts_with('"') || !rest.ends_with('"') || rest.len() < 2 {
        return None;
    }
    escapes_are_valid(&rest.as_bytes()[1..rest.len() - 1]).then_some(kind)
}

/// Whether `unescape_bytes` accepts `bytes`: a second `\` or two hex digits
/// follow every `\`.
fn escapes_are_valid(bytes: &[u8]) -> bool {
    let mut index = 0;
    while let Some(offset) = bytes[index..].iter().position(|&byte| byte == b'\\') {
        let at = index + offset;
        match bytes.get(at + 1..).unwrap_or_default() {
            [b'\\', ..] => index = at + 2,
            [high, low, ..] if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() => {
                index = at + 3;
            }
            _ => return false,
        }
    }
    true
}

fn parse_string_attribute(text: &str) -> Result<ParsedStringAttribute> {
    if !text.starts_with('"') {
        return Ok(None);
    }
    let end = text[1..]
        .find('"')
        .map(|offset| offset + 1)
        .ok_or_else(|| Error::bitcode("unterminated string attribute"))?;
    let kind = unescape_bytes(&text[1..end])
        .ok_or_else(|| Error::bitcode("invalid string attribute key escape"))?;
    let rest = text[end + 1..].trim();
    if rest.is_empty() {
        return Ok(Some((kind, None)));
    }
    let rest = rest
        .strip_prefix('=')
        .ok_or_else(|| Error::bitcode("malformed string attribute"))?
        .trim();
    if !rest.starts_with('"') || !rest.ends_with('"') || rest.len() < 2 {
        return Err(Error::bitcode("malformed string attribute value"));
    }
    let value = unescape_bytes(&rest[1..rest.len() - 1])
        .ok_or_else(|| Error::bitcode("invalid string attribute value escape"))?;
    Ok(Some((kind, Some(value))))
}

fn parse_u64(text: &str, name: &str) -> Result<u64> {
    text.parse::<u64>()
        .map_err(|_| Error::bitcode(format!("invalid `{name}` value `{text}`")))
}

const ENUM_ATTRIBUTES: &[(&str, u64)] = &[
    ("alwaysinline", 2),
    ("inlinehint", 4),
    ("inreg", 5),
    ("minsize", 6),
    ("naked", 7),
    ("nest", 8),
    ("noalias", 9),
    ("nobuiltin", 10),
    ("nocapture", 11),
    ("noduplicate", 12),
    ("noimplicitfloat", 13),
    ("noinline", 14),
    ("nonlazybind", 15),
    ("noredzone", 16),
    ("noreturn", 17),
    ("nounwind", 18),
    ("optsize", 19),
    ("memory(none)", 20),
    ("memory(read)", 21),
    ("returned", 22),
    ("returns_twice", 23),
    ("signext", 24),
    ("ssp", 26),
    ("sspreq", 27),
    ("sspstrong", 28),
    ("sanitize_address", 30),
    ("sanitize_thread", 31),
    ("sanitize_memory", 32),
    ("uwtable", 33),
    ("zeroext", 34),
    ("builtin", 35),
    ("cold", 36),
    ("optnone", 37),
    ("inalloca", 38),
    ("nonnull", 39),
    ("jumptable", 40),
    ("convergent", 43),
    ("safestack", 44),
    ("argmemonly", 45),
    ("swiftself", 46),
    ("swifterror", 47),
    ("norecurse", 48),
    ("inaccessiblememonly", 49),
    ("inaccessiblemem_or_argmemonly", 50),
    ("memory(write)", 52),
    ("speculatable", 53),
    ("strictfp", 54),
    ("sanitize_hwaddress", 55),
    ("nocf_check", 56),
    ("optforfuzzing", 57),
    ("shadowcallstack", 58),
    ("speculative_load_hardening", 59),
    ("immarg", 60),
    ("willreturn", 61),
    ("nofree", 62),
    ("nosync", 63),
    ("sanitize_memtag", 64),
    ("nomerge", 66),
    ("null_pointer_is_valid", 67),
    ("noundef", 68),
    ("mustprogress", 70),
    ("nocallback", 71),
    ("hot", 72),
    ("noprofile", 73),
    ("swiftasync", 75),
    ("nosanitize_coverage", 76),
    ("disable_sanitizer_instrumentation", 78),
    ("nosanitize_bounds", 79),
    ("allocalign", 80),
    ("allocptr", 81),
    ("presplitcoroutine", 83),
    ("fn_ret_thunk_extern", 84),
    ("skipprofile", 85),
    ("optdebug", 88),
    ("writable", 89),
    ("coro_only_destroy_when_complete", 90),
    ("dead_on_unwind", 91),
    ("sanitize_numerical_stability", 93),
    ("hybrid_patchable", 95),
    ("sanitize_realtime", 96),
    ("sanitize_realtime_blocking", 97),
    ("coro_elide_safe", 98),
    ("noext", 99),
    ("nodivergencesource", 100),
    ("sanitize_type", 101),
    ("dead_on_return", 103),
    ("sanitize_alloc_token", 104),
    ("nocreateundeforpoison", 105),
    ("denormal_fpenv", 106),
    ("nooutline", 107),
    ("flatten", 108),
    ("noipa", 109),
    ("nofreeobj", 110),
    ("sanitize_concurrency", 111),
    ("likely_module_local", 112),
    ("alwaysuniform", 113),
];

fn enum_attribute_code(text: &str) -> Option<u64> {
    match text {
        "readnone" => return Some(20),
        "readonly" => return Some(21),
        "writeonly" => return Some(52),
        _ => {}
    }
    ENUM_ATTRIBUTES
        .iter()
        .find_map(|(name, code)| (*name == text).then_some(*code))
}

/// Memory effects as a 2-bit mod/ref mask for each location, plus optional
/// AArch64 target-memory effects from the version-2 encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MemoryEffects {
    mask: u8,
    errno: u8,
    target0: u8,
    target1: u8,
}

const MEM_ARG: u8 = 0;
const MEM_INACCESSIBLE: u8 = 2;
const MEM_OTHER: u8 = 4;

impl MemoryEffects {
    const fn none() -> Self {
        Self {
            mask: 0,
            errno: 0,
            target0: 0,
            target1: 0,
        }
    }

    const fn unknown() -> Self {
        Self {
            mask: 0x3F,
            errno: 3,
            target0: 3,
            target1: 3,
        }
    }

    fn all(modref: u8) -> Self {
        let mut effects = Self::none();
        for location in [MEM_ARG, MEM_INACCESSIBLE, MEM_OTHER] {
            effects.set(location, modref);
        }
        effects.errno = modref & 3;
        effects.target0 = modref & 3;
        effects.target1 = modref & 3;
        effects
    }

    /// requires: location < 8
    fn only(location: u8) -> Self {
        let mut effects = Self::none();
        effects.set(location, 3);
        effects
    }

    /// requires: location < 8
    fn get(self, location: u8) -> u8 {
        (self.mask >> location) & 3
    }

    /// requires: location < 8
    fn set(&mut self, location: u8, modref: u8) {
        self.mask = (self.mask & !(3 << location)) | ((modref & 3) << location);
    }

    fn intersect(self, other: Self) -> Self {
        Self {
            mask: self.mask & other.mask,
            errno: self.errno & other.errno,
            target0: self.target0 & other.target0,
            target1: self.target1 & other.target1,
        }
    }

    fn union_modref(self) -> u8 {
        [MEM_ARG, MEM_INACCESSIBLE, MEM_OTHER]
            .into_iter()
            .fold(0, |acc, location| acc | self.get(location))
            | self.errno
            | self.target0
            | self.target1
    }

    fn from_int(value: u64, is_aarch64: bool) -> Result<Self> {
        let version = value >> 56;
        let payload = value & 0x00FF_FFFF_FFFF_FFFF;
        match version {
            0 => {
                if payload & !0x3F != 0 {
                    return Err(Error::bitcode(
                        "unsupported unversioned memory attribute layout",
                    ));
                }
                let mut effects = Self::none();
                effects.mask = payload as u8;
                effects.errno = effects.get(MEM_OTHER);
                if is_aarch64 {
                    let inaccessible = effects.get(MEM_INACCESSIBLE);
                    effects.target0 = inaccessible;
                    effects.target1 = inaccessible;
                }
                Ok(effects)
            }
            1 | 2 => {
                if payload & !0xFFF != 0 {
                    return Err(Error::bitcode(format!(
                        "unsupported version {version} memory layout"
                    )));
                }
                let mut effects = Self::none();
                effects.set(MEM_ARG, (payload & 3) as u8);
                effects.set(MEM_INACCESSIBLE, ((payload >> 2) & 3) as u8);
                effects.set(MEM_OTHER, ((payload >> 6) & 3) as u8);
                effects.errno = ((payload >> 4) & 3) as u8;
                effects.target0 = ((payload >> 8) & 3) as u8;
                effects.target1 = ((payload >> 10) & 3) as u8;
                if version == 1 && is_aarch64 {
                    let inaccessible = effects.get(MEM_INACCESSIBLE);
                    effects.target0 = inaccessible;
                    effects.target1 = inaccessible;
                }
                Ok(effects)
            }
            _ => Err(Error::bitcode(format!(
                "unsupported memory attribute version {version}"
            ))),
        }
    }

    fn text(self) -> String {
        self.format(true)
    }

    fn text_for_aarch64(self) -> String {
        self.format(true)
    }

    fn text_for_encoding(self) -> String {
        self.format(true)
    }

    fn format(self, show_target: bool) -> String {
        let other = self.get(MEM_OTHER);
        let union = self.union_modref();
        let mut parts = Vec::new();
        if other != 0 || union == other {
            parts.push(modref_name(other).to_string());
        }
        for (location, name) in [(MEM_ARG, "argmem"), (MEM_INACCESSIBLE, "inaccessiblemem")] {
            let modref = self.get(location);
            if modref != other {
                parts.push(format!("{name}: {}", modref_name(modref)));
            }
        }
        if self.errno != other {
            parts.push(format!("errnomem: {}", modref_name(self.errno)));
        }
        if show_target {
            if self.target0 == self.target1 {
                if self.target0 != other {
                    parts.push(format!("target_mem: {}", modref_name(self.target0)));
                }
            } else {
                if self.target0 != other {
                    parts.push(format!("target_mem0: {}", modref_name(self.target0)));
                }
                if self.target1 != other {
                    parts.push(format!("target_mem1: {}", modref_name(self.target1)));
                }
            }
        }
        format!("memory({})", parts.join(", "))
    }
}

fn modref_name(modref: u8) -> &'static str {
    match modref {
        0 => "none",
        1 => "read",
        2 => "write",
        _ => "readwrite",
    }
}

fn legacy_memory_effect(code: u64) -> Option<MemoryEffects> {
    match code {
        20 => Some(MemoryEffects::none()),
        21 => Some(MemoryEffects::all(1)),
        52 => Some(MemoryEffects::all(2)),
        45 => Some(MemoryEffects::only(MEM_ARG)),
        49 => Some(MemoryEffects::only(MEM_INACCESSIBLE)),
        50 => {
            let mut effects = MemoryEffects::only(MEM_ARG);
            effects.set(MEM_INACCESSIBLE, 3);
            Some(effects)
        }
        _ => None,
    }
}

fn legacy_memory_effect_name(text: &str) -> Option<MemoryEffects> {
    let code = match text {
        "readnone" => 20,
        "readonly" => 21,
        "writeonly" => 52,
        "argmemonly" => 45,
        "inaccessiblememonly" => 49,
        "inaccessiblemem_or_argmemonly" => 50,
        _ => return None,
    };
    legacy_memory_effect(code)
}

struct ParsedMemory {
    effects: MemoryEffects,
    errno: Option<u8>,
    target0: u8,
    target1: u8,
}

fn parse_memory_attribute_parts(text: &str) -> Option<ParsedMemory> {
    let parsed = llvm_rust_ir::parse_memory_attribute_parts(text)?;
    Some(ParsedMemory {
        effects: MemoryEffects {
            mask: parsed.effects,
            errno: parsed.errno.unwrap_or((parsed.effects >> MEM_OTHER) & 3),
            target0: parsed.target0,
            target1: parsed.target1,
        },
        errno: parsed.errno,
        target0: parsed.target0,
        target1: parsed.target1,
    })
}

#[cfg(test)]
fn parse_memory_attribute(text: &str) -> Option<MemoryEffects> {
    parse_memory_attribute_parts(text).map(|parsed| parsed.effects)
}

fn is_aarch64_triple(triple: Option<&str>) -> bool {
    triple.is_some_and(|triple| {
        triple
            .split('-')
            .next()
            .is_some_and(|arch| arch.starts_with("aarch64") || arch.starts_with("arm64"))
    })
}

fn resolve_function_attributes(
    attrs: Vec<Attribute>,
    target_triple: Option<&str>,
) -> Result<Vec<Attribute>> {
    let is_aarch64 = is_aarch64_triple(target_triple);
    let mut resolved = Vec::new();
    let mut legacy_memory = MemoryEffects::unknown();
    let mut legacy_memory_seen = false;
    let mut modern_memory = None;
    for mut attr in attrs {
        let text = attr.0.trim();
        if text.starts_with("memory(") {
            let parsed = parse_memory_attribute_parts(text)
                .ok_or_else(|| Error::bitcode(format!("unsupported memory attribute `{text}`")))?;
            modern_memory = Some(parsed.effects);
        } else if let Some(effect) = legacy_memory_effect_name(text) {
            legacy_memory = legacy_memory.intersect(effect);
            legacy_memory_seen = true;
        } else {
            if text.len() != attr.0.len() {
                attr.0 = text.to_string();
            }
            resolved.push(attr);
        }
    }
    if legacy_memory_seen {
        let mut effects = legacy_memory;
        let target = if is_aarch64 {
            effects.get(MEM_INACCESSIBLE)
        } else {
            effects.get(MEM_OTHER)
        };
        effects.target0 = target;
        effects.target1 = target;
        modern_memory = Some(effects);
    }
    if let Some(effects) = modern_memory {
        insert_memory_attribute(&mut resolved, Attribute(effects.text_for_encoding()));
    }
    Ok(resolved)
}

/// Expands function or call-site attributes while keeping inline and numbered
/// groups as separate memory-effect sources. Numbered groups apply after inline
/// attributes, and the last resolved memory attribute wins.
pub(crate) fn expand_function_attributes(
    module: &Module,
    attrs: &[Attribute],
) -> Result<Vec<Attribute>> {
    // A single group reference has no inline list to merge: resolving the
    // group is the whole expansion.
    if let [attr] = attrs
        && attr.0.trim_start().starts_with('#')
    {
        let mut group_attrs = Vec::new();
        expand_attribute(module, attr, 0, &mut group_attrs)?;
        return resolve_function_attributes(group_attrs, module.target_triple.as_deref());
    }
    let mut expanded = Vec::new();
    let mut positions = FastHashMap::default();
    let inline: Vec<Attribute> = attrs
        .iter()
        .filter(|attr| !attr.0.trim_start().starts_with('#'))
        .map(|attr| Attribute(attr.0.trim().to_string()))
        .collect();
    if !inline.is_empty() {
        let resolved = resolve_function_attributes(inline, module.target_triple.as_deref())?;
        merge_attributes_at(&mut expanded, &mut positions, &resolved);
    }
    for attr in attrs {
        if !attr.0.trim_start().starts_with('#') {
            continue;
        }
        let mut group_attrs = Vec::new();
        expand_attribute(module, attr, 0, &mut group_attrs)?;
        let resolved = resolve_function_attributes(group_attrs, module.target_triple.as_deref())?;
        merge_attributes_at(&mut expanded, &mut positions, &resolved);
    }
    Ok(expanded)
}

/// Decodes one PARAMATTR group entry.
pub(crate) fn decode_attribute_group(
    record: &Record,
    types: &TypeTable,
    type_ids: &[TypeId],
    target_triple: Option<&str>,
    named_types: &mut Vec<(String, TypeId)>,
) -> Result<(u64, u32, Vec<Attribute>)> {
    if record.operands.len() < 3 {
        return Err(Error::bitcode("invalid parameter attribute group"));
    }
    let group_id = record.operands[0];
    let index = u32::try_from(record.operands[1])
        .map_err(|_| Error::bitcode("parameter attribute index overflow"))?;
    let is_aarch64 = is_aarch64_triple(target_triple);
    let mut attrs = Vec::with_capacity((record.operands.len() - 2) / 2);
    let mut legacy_memory = MemoryEffects::unknown();
    let mut legacy_memory_seen = false;
    let mut modern_memory = None;
    // Whether the old `no-frame-pointer-elim` is "true", if it is there, and
    // whether `no-frame-pointer-elim-non-leaf` is.
    let mut frame_pointer_elim: Option<bool> = None;
    let mut frame_pointer_non_leaf = false;
    let mut cursor = 2;
    while cursor < record.operands.len() {
        match record.operands[cursor] {
            0 => {
                let code = *record
                    .operands
                    .get(cursor + 1)
                    .ok_or_else(|| Error::bitcode("truncated enum attribute"))?;
                if index == FUNCTION_INDEX
                    && let Some(effect) = legacy_memory_effect(code)
                {
                    legacy_memory = legacy_memory.intersect(effect);
                    legacy_memory_seen = true;
                    cursor += 2;
                    continue;
                }
                attrs.push(Attribute(decode_enum_attribute(code, index)?.to_string()));
                cursor += 2;
            }
            1 => {
                let code = *record
                    .operands
                    .get(cursor + 1)
                    .ok_or_else(|| Error::bitcode("truncated integer attribute"))?;
                let value = *record
                    .operands
                    .get(cursor + 2)
                    .ok_or_else(|| Error::bitcode("truncated integer attribute"))?;
                if code == 86 {
                    let effects = MemoryEffects::from_int(value, is_aarch64)?;
                    if index == FUNCTION_INDEX {
                        modern_memory = Some(effects);
                    } else {
                        attrs.push(Attribute(effects.text()));
                    }
                    cursor += 3;
                    continue;
                }
                attrs.push(decode_int_attribute(code, value)?);
                cursor += 3;
            }
            3 | 4 => {
                let has_value = record.operands[cursor] == 4;
                cursor += 1;
                let kind = read_c_string(&record.operands, &mut cursor)?;
                let value = if has_value {
                    Some(read_c_string(&record.operands, &mut cursor)?)
                } else {
                    None
                };
                match (kind.as_slice(), value.as_deref()) {
                    (b"nooutline", None) => attrs.push(Attribute("nooutline".to_string())),
                    (b"null-pointer-is-valid", Some(b"true")) => {
                        attrs.push(Attribute("null_pointer_is_valid".to_string()));
                    }
                    (b"null-pointer-is-valid", Some(_)) => {}
                    (b"no-frame-pointer-elim", value) => {
                        frame_pointer_elim = Some(value == Some(b"true"));
                    }
                    (b"no-frame-pointer-elim-non-leaf", _) => frame_pointer_non_leaf = true,
                    (b"uniform-work-group-size", Some(b"true")) => {
                        attrs.push(Attribute("\"uniform-work-group-size\"".to_string()));
                    }
                    (b"uniform-work-group-size", Some(_)) => {}
                    _ => {
                        let mut text = String::with_capacity(
                            kind.len() + value.as_ref().map_or(2, Vec::len) + 4,
                        );
                        write_quoted_bytes(&mut text, &kind);
                        if let Some(value) = value {
                            text.push('=');
                            write_quoted_bytes(&mut text, &value);
                        }
                        attrs.push(Attribute(text));
                    }
                }
            }
            7 => {
                let code = *record
                    .operands
                    .get(cursor + 1)
                    .ok_or_else(|| Error::bitcode("truncated range attribute"))?;
                if code != 92 {
                    return Err(Error::bitcode(format!(
                        "unsupported constant range attribute code {code}"
                    )));
                }
                let bitwidth = *record
                    .operands
                    .get(cursor + 2)
                    .ok_or_else(|| Error::bitcode("truncated range attribute"))?;
                if bitwidth == 0 || bitwidth > MAX_INT_BITS {
                    return Err(Error::bitcode("invalid range bit width"));
                }
                let bitwidth = u32::try_from(bitwidth)
                    .map_err(|_| Error::bitcode("range bit width overflow"))?;
                let (lower, upper) = if bitwidth <= 64 {
                    let lower = decode_signed(
                        *record
                            .operands
                            .get(cursor + 3)
                            .ok_or_else(|| Error::bitcode("truncated range attribute"))?,
                    ) as i128;
                    let upper = decode_signed(
                        *record
                            .operands
                            .get(cursor + 4)
                            .ok_or_else(|| Error::bitcode("truncated range attribute"))?,
                    ) as i128;
                    cursor += 5;
                    (lower, upper)
                } else {
                    let packed = *record
                        .operands
                        .get(cursor + 3)
                        .ok_or_else(|| Error::bitcode("truncated range attribute"))?;
                    let lower_words = u32::try_from(packed & 0xffff_ffff)
                        .map_err(|_| Error::bitcode("range word count overflow"))?;
                    let upper_words = u32::try_from(packed >> 32)
                        .map_err(|_| Error::bitcode("range word count overflow"))?;
                    cursor += 4;
                    let lower =
                        read_wide_range(&record.operands, &mut cursor, lower_words, bitwidth)?;
                    let upper =
                        read_wide_range(&record.operands, &mut cursor, upper_words, bitwidth)?;
                    (lower, upper)
                };
                let lower = canonical_range_bound(bitwidth, lower, "range attribute")?;
                let upper = canonical_range_bound(bitwidth, upper, "range attribute")?;
                if lower == upper && lower != 0 {
                    return Err(Error::bitcode(
                        "the range should not represent the full or empty set!",
                    ));
                }
                let mut text = String::with_capacity(32);
                text.push_str("range(i");
                write_u64(&mut text, u64::from(bitwidth));
                text.push(' ');
                write_i128(&mut text, lower);
                text.push_str(", ");
                write_i128(&mut text, upper);
                text.push(')');
                attrs.push(Attribute(text));
            }
            8 => {
                let code = *record
                    .operands
                    .get(cursor + 1)
                    .ok_or_else(|| Error::bitcode("truncated range list attribute"))?;
                if code != 94 {
                    return Err(Error::bitcode(format!(
                        "unsupported constant range list attribute code {code}"
                    )));
                }
                let count = *record
                    .operands
                    .get(cursor + 2)
                    .ok_or_else(|| Error::bitcode("truncated range list attribute"))?;
                let bitwidth = *record
                    .operands
                    .get(cursor + 3)
                    .ok_or_else(|| Error::bitcode("truncated range list attribute"))?;
                if bitwidth == 0 || bitwidth > 64 {
                    return Err(Error::bitcode(
                        "constant range list attributes wider than 64 bits are not supported",
                    ));
                }
                cursor += 4;
                let count = usize::try_from(count)
                    .map_err(|_| Error::bitcode("range list length overflow"))?;
                if count == 0 || count > record.operands.len().saturating_sub(cursor) / 2 {
                    return Err(Error::bitcode("truncated range list attribute"));
                }
                let mut ranges = Vec::with_capacity(count);
                for _ in 0..count {
                    let lower = decode_signed(
                        *record
                            .operands
                            .get(cursor)
                            .ok_or_else(|| Error::bitcode("truncated range list attribute"))?,
                    );
                    let upper = decode_signed(
                        *record
                            .operands
                            .get(cursor + 1)
                            .ok_or_else(|| Error::bitcode("truncated range list attribute"))?,
                    );
                    ranges.push((lower, upper));
                    cursor += 2;
                }
                validate_ordered_ranges(&ranges)?;
                let mut text = String::with_capacity(ranges.len() * 12 + 16);
                text.push_str("initializes(");
                for (index, (lower, upper)) in ranges.iter().enumerate() {
                    if index != 0 {
                        text.push_str(", ");
                    }
                    text.push('(');
                    write_i128(&mut text, i128::from(*lower));
                    text.push_str(", ");
                    write_i128(&mut text, i128::from(*upper));
                    text.push(')');
                }
                text.push(')');
                attrs.push(Attribute(text));
            }
            5 | 6 => {
                let has_type = record.operands[cursor] == 6;
                let code = *record
                    .operands
                    .get(cursor + 1)
                    .ok_or_else(|| Error::bitcode("truncated type attribute"))?;
                cursor += 2;
                let name = type_attribute_name(code)?;
                if has_type {
                    let id = *record
                        .operands
                        .get(cursor)
                        .ok_or_else(|| Error::bitcode("truncated type attribute"))?;
                    cursor += 1;
                    let ty = *type_ids.get(id as usize).ok_or_else(|| {
                        Error::bitcode("type attribute references an unknown type")
                    })?;
                    let mut text = String::with_capacity(name.len() + 16);
                    text.push_str(name);
                    text.push('(');
                    write_attribute_type(&mut text, types, ty);
                    named_types.push((text[name.len() + 1..].to_string(), ty));
                    text.push(')');
                    attrs.push(Attribute(text));
                } else {
                    attrs.push(Attribute(name.to_string()));
                }
            }
            other => {
                return Err(Error::bitcode(format!(
                    "unsupported parameter attribute encoding {other}"
                )));
            }
        }
    }
    // `UpgradeAttributes`: "all" goes before "non-leaf", which goes before
    // "none", and the result before a `frame-pointer` of the group.
    let frame_pointer = match (frame_pointer_elim, frame_pointer_non_leaf) {
        (Some(true), _) => Some("all"),
        (_, true) => Some("non-leaf"),
        (Some(false), false) => Some("none"),
        (None, false) => None,
    };
    if let Some(value) = frame_pointer {
        attrs.push(Attribute(format!("\"frame-pointer\"=\"{value}\"")));
    }
    if legacy_memory_seen {
        if is_aarch64 && index == FUNCTION_INDEX {
            let target = legacy_memory.get(MEM_INACCESSIBLE);
            legacy_memory.target0 = target;
            legacy_memory.target1 = target;
        }
        modern_memory = Some(legacy_memory);
    }
    if let Some(effects) = modern_memory {
        let text = if is_aarch64 && index == FUNCTION_INDEX {
            effects.text_for_aarch64()
        } else {
            effects.text()
        };
        insert_memory_attribute(&mut attrs, Attribute(text));
    }
    Ok((group_id, index, attrs))
}

fn read_c_string(operands: &[u64], cursor: &mut usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(value) = operands.get(*cursor) {
        *cursor += 1;
        if *value == 0 {
            return Ok(bytes);
        }
        bytes.push(*value as u8);
    }
    Err(Error::bitcode("unterminated attribute string"))
}

fn decode_enum_attribute(code: u64, index: u32) -> Result<&'static str> {
    if index != FUNCTION_INDEX {
        match code {
            11 => return Ok("captures(none)"),
            20 => return Ok("readnone"),
            21 => return Ok("readonly"),
            29 => return Ok("sret"),
            52 => return Ok("writeonly"),
            _ => {}
        }
    } else {
        match code {
            20 => return Ok("memory(none)"),
            21 => return Ok("memory(read)"),
            52 => return Ok("memory(write)"),
            _ => {}
        }
    }
    const LEGACY_ENUM_ATTRIBUTES: &[(&str, u64)] =
        &[("byval", 3), ("alignstack", 25), ("sanitize_thread", 29)];
    ENUM_ATTRIBUTES
        .iter()
        .chain(LEGACY_ENUM_ATTRIBUTES)
        .find_map(|(name, value)| (*value == code).then_some(*name))
        .ok_or_else(|| Error::bitcode(format!("unsupported enum attribute code {code}")))
}

fn type_attribute_name(code: u64) -> Result<&'static str> {
    match code {
        3 => Ok("byval"),
        29 => Ok("sret"),
        38 => Ok("inalloca"),
        65 => Ok("preallocated"),
        69 => Ok("byref"),
        77 => Ok("elementtype"),
        _ => Err(Error::bitcode(format!(
            "unsupported type attribute code {code}"
        ))),
    }
}

fn decode_int_attribute(code: u64, value: u64) -> Result<Attribute> {
    let mut text = String::with_capacity(32);
    match code {
        1 => {
            text.push_str("align ");
            write_u64(&mut text, value);
        }
        25 => {
            text.push_str("alignstack(");
            write_u64(&mut text, value);
            text.push(')');
        }
        51 => {
            let count = value & 0xffff_ffff;
            text.push_str("allocsize(");
            write_u64(&mut text, value >> 32);
            if count != u64::from(u32::MAX) {
                text.push(',');
                write_u64(&mut text, count);
            }
            text.push(')');
        }
        74 => {
            text.push_str("vscale_range(");
            write_u64(&mut text, value >> 32);
            text.push(',');
            write_u64(&mut text, value & 0xffff_ffff);
            text.push(')');
        }
        33 => text.push_str(if value == 1 {
            "uwtable(sync)"
        } else {
            "uwtable"
        }),
        87 => {
            text.push_str("nofpclass(");
            text.push_str(&fp_class_names(value));
            text.push(')');
        }
        82 => {
            text = llvm_rust_ir::allockind_text(value);
            if value & !0x3f != 0 || llvm_rust_ir::parse_allockind(&text).is_none() {
                return Err(Error::bitcode(format!(
                    "unsupported allockind value {value}"
                )));
            }
        }
        41 => {
            text.push_str("dereferenceable(");
            write_u64(&mut text, value);
            text.push(')');
        }
        42 => {
            text.push_str("dereferenceable_or_null(");
            write_u64(&mut text, value);
            text.push(')');
        }
        102 => {
            if value & !0xff != 0 {
                return Err(Error::bitcode(format!(
                    "unsupported captures value {value}"
                )));
            }
            text = format_captures(value);
        }
        103 => {
            text.push_str("dead_on_return");
            if value != u64::MAX {
                text.push('(');
                write_u64(&mut text, value);
                text.push(')');
            }
        }
        106 => text = format_denormal_fpenv(value)?,
        _ => {
            return Err(Error::bitcode(format!(
                "unsupported integer attribute code {code}"
            )));
        }
    }
    Ok(Attribute(text))
}

/// The index used for function-level attributes in a PARAMATTR list.
pub(crate) const fn function_attr_index() -> u32 {
    FUNCTION_INDEX
}

#[cfg(test)]
mod key_tests {
    use super::*;

    #[test]
    fn string_attribute_kinds_accept_what_parsing_accepts() {
        for text in [
            "\"a\"",
            "\"a\"=\"v\"",
            "\"a\" = \"x\\41y\"",
            "\"a\"=\"\\5C\\5c\"",
            "\"a\"=\"\\4\"",
            "\"a\"=\"\\\"",
            "\"a\"=\"\\zz\"",
            "\"a\"=v",
            "\"a\"=\"",
            "\"\\61\"=\"\"",
            "\"unterminated",
        ] {
            let parsed = parse_string_attribute(text)
                .ok()
                .flatten()
                .map(|(kind, _)| kind);
            assert_eq!(string_attribute_kind(text), parsed, "{text}");
        }
    }

    /// The kind an attribute encodes to: its key bytes for a string
    /// attribute, its attribute code otherwise.
    fn encoded_kind(text: &str) -> Vec<u64> {
        let operands = encode_attribute(&Attribute(text.to_string()))
            .unwrap_or_else(|error| panic!("{text}: {error}"));
        match operands[0] {
            3 | 4 => operands[1..]
                .iter()
                .copied()
                .take_while(|byte| *byte != 0)
                .collect(),
            _ => vec![u64::MAX, operands[1]],
        }
    }

    #[test]
    fn keys_follow_the_encoded_kind() {
        // Two values of every kind the encoder handles, and an enum.
        let samples = [
            "\"a\"",
            "\"a\"=\"v\"",
            "\"b\"=\"v\"",
            "align 8",
            "align(16)",
            "alignstack(8)",
            "alignstack=16",
            "allocsize(0)",
            "allocsize(0,1)",
            "vscale_range(1,16)",
            "vscale_range(2)",
            "dereferenceable(8)",
            "dereferenceable(16)",
            "dereferenceable_or_null(8)",
            "dereferenceable_or_null(4)",
            "uwtable",
            "uwtable(sync)",
            "nofpclass(nan)",
            "nofpclass(inf)",
            "allockind(\"alloc\")",
            "allockind(\"free\")",
            "range(i32 0, 10)",
            "range(i8 1, 5)",
            "initializes((0, 4))",
            "initializes((0, 8), (12, 16))",
            "memory(none)",
            "memory(read)",
            "captures(none)",
            "captures(address)",
            "denormal_fpenv(ieee)",
            "denormal_fpenv(preservesign)",
            "denormal_fpenv(dynamic, float: preservesign|ieee)",
            "dead_on_return",
            "dead_on_return(8)",
            "noundef",
            "nounwind",
        ];
        for a in samples {
            for b in samples {
                let same_kind = encoded_kind(a) == encoded_kind(b);
                let same_key = attribute_key(&Attribute(a.to_string()))
                    == attribute_key(&Attribute(b.to_string()));
                assert_eq!(same_key, same_kind, "`{a}` and `{b}`");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attrs(values: &[&str]) -> Vec<Attribute> {
        values
            .iter()
            .map(|value| Attribute((*value).to_string()))
            .collect()
    }

    /// Every attribute LLVM knows has the code `getAttrKindEncoding` gives
    /// it, when written and when read.
    #[test]
    fn attribute_codes_match_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../llvm");
        let read = |file: &str| std::fs::read_to_string(root.join(file));
        let (Ok(td), Ok(codes), Ok(writer)) = (
            read("include/llvm/IR/Attributes.td"),
            read("include/llvm/Bitcode/LLVMBitCodes.h"),
            read("lib/Bitcode/Writer/BitcodeWriter.cpp"),
        ) else {
            // A sparse checkout without the oracle; CI checks out all of it.
            eprintln!("skipped: the oracle's sources are missing");
            return;
        };
        // `def NoFree : EnumAttr<"nofree", ...`, possibly over two lines.
        let td = td.split_whitespace().collect::<Vec<_>>().join(" ");
        let records: FastHashMap<&str, &str> = td
            .split(" def ")
            .filter_map(|definition| {
                let (record, rest) = definition.split_once(':')?;
                let name = rest.split_once('"')?.1.split_once('"')?.0;
                Some((name, record.trim()))
            })
            .collect();
        for (name, _) in llvm_rust_ir::attrs::ATTRIBUTES {
            // `case Attribute::NoFree:` and `return bitc::ATTR_KIND_NOFREE;`
            let constant = writer
                .split_once(&format!("case Attribute::{}:", records[name]))
                .and_then(|(_, rest)| rest.split_once("return bitc::"))
                .and_then(|(_, rest)| rest.split_once(';'))
                .map(|(constant, _)| constant)
                .unwrap_or_else(|| panic!("no code for {name}"));
            // `ATTR_KIND_NOFREE = 62,`
            let code: u64 = codes
                .split_once(&format!(" {constant} = "))
                .and_then(|(_, rest)| rest.split_once(','))
                .and_then(|(code, _)| code.parse().ok())
                .unwrap_or_else(|| panic!("no value for {constant}"));
            let text = match *name {
                "align" => "align 8".to_string(),
                "alignstack"
                | "allocsize"
                | "vscale_range"
                | "dereferenceable"
                | "dereferenceable_or_null" => format!("{name}(8)"),
                "allockind" => "allockind(\"alloc\")".to_string(),
                "captures" | "memory" => format!("{name}(none)"),
                "denormal_fpenv" => "denormal_fpenv(dynamic)".to_string(),
                "initializes" => "initializes((0, 4))".to_string(),
                "nofpclass" => "nofpclass(nan)".to_string(),
                "range" => "range(i8 0, 4)".to_string(),
                "byref" | "byval" | "elementtype" | "inalloca" | "preallocated" | "sret" => {
                    let text = format!("{name}(i32)");
                    assert_eq!(type_attribute_code(&text), Some(code), "{name}");
                    assert_eq!(type_attribute_name(code).ok(), Some(*name));
                    continue;
                }
                _ => (*name).to_string(),
            };
            let operands = encode_attribute(&Attribute(text)).expect("encode");
            assert_eq!(operands[1], code, "{name}");
            if operands[0] == 0 && !matches!(*name, "readnone" | "readonly" | "writeonly") {
                assert_eq!(decode_enum_attribute(code, 0).ok(), Some(*name));
            }
        }
    }

    #[test]
    fn merge_replaces_same_kind_or_string_key() {
        let mut existing = attrs(&[
            "align 8",
            "noundef",
            "\"key\"=\"a\"",
            "byval(%A)",
            "dereferenceable(8)",
        ]);
        merge_attributes(
            &mut existing,
            &attrs(&[
                "align 16",
                "\"key\"=\"b\"",
                "byval(%B)",
                "dereferenceable_or_null(16)",
            ]),
        );
        assert_eq!(
            existing,
            attrs(&[
                "align 16",
                "noundef",
                "\"key\"=\"b\"",
                "byval(%B)",
                "dereferenceable(8)",
                "dereferenceable_or_null(16)",
            ])
        );
    }

    #[test]
    fn merge_keeps_last_duplicate_from_incoming() {
        let mut existing = attrs(&["align 8"]);
        merge_attributes(&mut existing, &attrs(&["align 16", "align 32"]));
        assert_eq!(existing, attrs(&["align 32"]));
    }

    #[test]
    fn merge_collapses_duplicate_keys_already_present() {
        let mut existing = attrs(&["allocsize(0,1)", "nounwind", "allocsize(0,2)"]);
        merge_attributes(&mut existing, &attrs(&["allocsize(0,3)"]));
        assert_eq!(existing, attrs(&["allocsize(0,3)", "nounwind"]));
    }

    #[test]
    fn merge_drops_zero_vscale_range() {
        let mut existing = attrs(&["vscale_range(2,2)", "nounwind"]);
        merge_attributes(&mut existing, &attrs(&["vscale_range(0,0)"]));
        assert_eq!(existing, attrs(&["vscale_range(2,2)", "nounwind"]));

        let mut empty = attrs(&[]);
        merge_attributes(&mut empty, &attrs(&["vscale_range(0)"]));
        assert!(empty.is_empty());

        let mut stale = attrs(&["vscale_range(0,0)", "nounwind"]);
        merge_attributes(&mut stale, &[]);
        assert_eq!(stale, attrs(&["nounwind"]));
    }

    #[test]
    fn deduplicate_drops_zero_vscale_range() {
        let mut values = attrs(&["vscale_range(0,0)", "vscale_range(2,2)", "vscale_range(0)"]);
        deduplicate_attributes(&mut values);
        assert_eq!(values, attrs(&["vscale_range(2,2)"]));
    }

    #[test]
    fn memory_attributes_merge_by_kind_but_legacy_flags_stay_distinct() {
        let mut existing = attrs(&["memory(none)", "noundef"]);
        merge_attributes(&mut existing, &attrs(&["memory(read)"]));
        assert_eq!(existing, attrs(&["memory(read)", "noundef"]));

        let mut parameter = attrs(&["readnone"]);
        merge_attributes(&mut parameter, &attrs(&["memory(none)"]));
        assert_eq!(parameter, attrs(&["readnone", "memory(none)"]));
    }

    #[test]
    fn legacy_function_memory_effects_intersect() {
        let mut effects = MemoryEffects::unknown();
        for code in [20, 21, 20] {
            effects = effects.intersect(legacy_memory_effect(code).unwrap());
        }
        assert_eq!(effects.text(), "memory(none)");

        let mut effects = MemoryEffects::unknown();
        for code in [21, 21] {
            effects = effects.intersect(legacy_memory_effect(code).unwrap());
        }
        assert_eq!(effects.text(), "memory(read)");

        let mut effects = MemoryEffects::unknown();
        for code in [21, 52] {
            effects = effects.intersect(legacy_memory_effect(code).unwrap());
        }
        assert_eq!(effects.text(), "memory(none)");
    }

    #[test]
    fn decodes_legacy_function_memory_intersection() {
        let record = Record {
            code: PARAMATTR_GRP_CODE_ENTRY,
            operands: vec![1, u64::from(u32::MAX), 0, 20, 0, 21, 0, 20].into(),
            blob: None,
        };
        let (_, index, attrs) =
            decode_attribute_group(&record, &TypeTable::new(), &[], None, &mut Vec::new())
                .expect("decode");
        assert_eq!(index, u32::MAX);
        assert_eq!(attrs, vec![Attribute("memory(none)".to_string())]);
    }

    #[test]
    fn memory_encoding_uses_version_two_locations() {
        let encode = |text: &str| encode_attribute(&Attribute(text.to_string())).unwrap();
        assert_eq!(encode("memory(read)"), vec![1, 86, (2u64 << 56) | 0x555]);
        assert_eq!(encode("memory(write)"), vec![1, 86, (2u64 << 56) | 0xAAA]);
        assert_eq!(
            encode("memory(argmem: read, inaccessiblemem: write)"),
            vec![1, 86, (2u64 << 56) | 9]
        );
        assert_eq!(
            encode("memory(errnomem: read)"),
            vec![1, 86, (2u64 << 56) | 0x10]
        );
        assert_eq!(
            encode("memory(read, errnomem: read)"),
            vec![1, 86, (2u64 << 56) | 0x555]
        );
        assert_eq!(
            MemoryEffects::from_int((2u64 << 56) | 0x555, false)
                .unwrap()
                .text(),
            "memory(read)"
        );
        assert_eq!(
            MemoryEffects::from_int(21, false).unwrap().text(),
            "memory(read, target_mem: none)"
        );
    }

    #[test]
    fn version_two_memory_encoding_keeps_target_fields() {
        let encode = |text: &str| encode_attribute(&Attribute(text.to_string())).unwrap();
        assert_eq!(
            encode("memory(read, target_mem: read)"),
            vec![1, 86, (2u64 << 56) | 0x555]
        );
        assert_eq!(
            encode("memory(read, inaccessiblemem: write, target_mem: read)"),
            vec![1, 86, (2u64 << 56) | 0x559]
        );
        assert_eq!(
            encode("memory(read, inaccessiblemem: write, target_mem: write)"),
            vec![1, 86, (2u64 << 56) | 0xA59]
        );
    }

    #[test]
    fn memory_effects_decode_errno_and_target_locations() {
        assert_eq!(
            parse_memory_attribute("memory(errnomem: read)")
                .unwrap()
                .text(),
            "memory(errnomem: read)"
        );
        assert_eq!(
            parse_memory_attribute("memory(target_mem0: write)")
                .unwrap()
                .text(),
            "memory(target_mem0: write)"
        );
        assert_eq!(
            MemoryEffects::from_int((1u64 << 56) | (1 << 4), false)
                .unwrap()
                .text(),
            "memory(errnomem: read)"
        );
        assert_eq!(
            MemoryEffects::from_int((2u64 << 56) | (1 << 9), false)
                .unwrap()
                .text(),
            "memory(target_mem0: write)"
        );
        assert_eq!(
            parse_memory_attribute("memory(read, errnomem: read)")
                .unwrap()
                .text(),
            "memory(read)"
        );
        assert_eq!(
            parse_memory_attribute("memory(read, errnomem: none)")
                .unwrap()
                .text(),
            "memory(read, errnomem: none)"
        );
    }

    #[test]
    fn decodes_version_two_memory_with_target_effects() {
        let record = |value| Record {
            code: PARAMATTR_GRP_CODE_ENTRY,
            operands: vec![1, u64::from(u32::MAX), 1, 86, value].into(),
            blob: None,
        };
        let (_, _, attrs) = decode_attribute_group(
            &record((2u64 << 56) | 0x555),
            &TypeTable::new(),
            &[],
            None,
            &mut Vec::new(),
        )
        .expect("version 2 read");
        assert_eq!(attrs, vec![Attribute("memory(read)".to_string())]);
        let (_, _, attrs) = decode_attribute_group(
            &record((2u64 << 56) | (1 << 9)),
            &TypeTable::new(),
            &[],
            None,
            &mut Vec::new(),
        )
        .expect("version 2 target memory");
        assert_eq!(
            attrs,
            vec![Attribute("memory(target_mem0: write)".to_string())]
        );
    }

    #[test]
    fn resolves_target_memory_per_llvm_23() {
        let aarch64 = Some("aarch64-unknown-linux-gnu");
        let resolve =
            |text: &str| resolve_function_attributes(vec![Attribute(text.to_string())], aarch64);
        assert_eq!(
            resolve("memory(write, inaccessiblemem: none, errnomem: write)").unwrap(),
            vec![Attribute(
                "memory(write, inaccessiblemem: none)".to_string()
            )]
        );
        assert_eq!(
            resolve("memory(write, inaccessiblemem: none)").unwrap(),
            vec![Attribute(
                "memory(write, inaccessiblemem: none)".to_string()
            )]
        );
        assert_eq!(
            resolve("memory(read, inaccessiblemem: write)").unwrap(),
            vec![Attribute(
                "memory(read, inaccessiblemem: write)".to_string()
            )]
        );
        assert_eq!(
            resolve("memory(write, inaccessiblemem: write, errnomem: write)").unwrap(),
            vec![Attribute("memory(write)".to_string())]
        );
        assert_eq!(
            resolve("memory(read, inaccessiblemem: write, target_mem: write)").unwrap(),
            vec![Attribute(
                "memory(read, inaccessiblemem: write, target_mem: write)".to_string()
            )]
        );
        assert_eq!(
            resolve("memory(inaccessiblemem: read, target_mem0: read, target_mem1: read)").unwrap(),
            vec![Attribute(
                "memory(inaccessiblemem: read, target_mem: read)".to_string()
            )]
        );
        assert_eq!(
            resolve_function_attributes(
                vec![Attribute(
                    "memory(inaccessiblemem: read, target_mem0: read, target_mem1: read)"
                        .to_string()
                )],
                Some("x86_64-unknown-linux-gnu"),
            )
            .unwrap(),
            vec![Attribute(
                "memory(inaccessiblemem: read, target_mem: read)".to_string()
            )]
        );
    }

    #[test]
    fn decodes_explicit_target_memory() {
        let record = |value: u64| Record {
            code: PARAMATTR_GRP_CODE_ENTRY,
            operands: vec![1, u64::from(u32::MAX), 1, 86, value].into(),
            blob: None,
        };
        // arg=read, inaccessible=write, other=read, target0/1=write.
        let (_, _, attrs) = decode_attribute_group(
            &record((2u64 << 56) | 0xA49),
            &TypeTable::new(),
            &[],
            Some("aarch64-unknown-linux-gnu"),
            &mut Vec::new(),
        )
        .expect("target memory decode");
        assert_eq!(
            attrs,
            vec![Attribute(
                "memory(read, inaccessiblemem: write, errnomem: none, target_mem: write)"
                    .to_string()
            )]
        );
        let (_, _, attrs) = decode_attribute_group(
            &record((2u64 << 56) | 0x549),
            &TypeTable::new(),
            &[],
            Some("aarch64-unknown-linux-gnu"),
            &mut Vec::new(),
        )
        .expect("target read decode");
        assert_eq!(
            attrs,
            vec![Attribute(
                "memory(read, inaccessiblemem: write, errnomem: none)".to_string()
            )]
        );
    }

    #[test]
    fn legacy_target_memory_matches_inaccessible() {
        let encoded = (2u64 << 56) | 0x504;
        assert_eq!(
            MemoryEffects::from_int(encoded, true)
                .unwrap()
                .text_for_aarch64(),
            "memory(inaccessiblemem: read, target_mem: read)"
        );
        assert_eq!(
            MemoryEffects::from_int(encoded, false).unwrap().text(),
            "memory(inaccessiblemem: read, target_mem: read)"
        );
        let record = Record {
            code: PARAMATTR_GRP_CODE_ENTRY,
            operands: vec![1, u64::from(u32::MAX), 1, 86, encoded].into(),
            blob: None,
        };
        let (_, _, attrs) = decode_attribute_group(
            &record,
            &TypeTable::new(),
            &[],
            Some("aarch64-unknown-linux-gnu"),
            &mut Vec::new(),
        )
        .expect("aarch64 target memory");
        assert_eq!(
            attrs,
            vec![Attribute(
                "memory(inaccessiblemem: read, target_mem: read)".to_string()
            )]
        );
    }

    #[test]
    fn modern_memory_attributes_round_trip_through_text() {
        for text in [
            "memory(none)",
            "memory(read)",
            "memory(write)",
            "memory(readwrite)",
            "memory(argmem: read)",
            "memory(inaccessiblemem: write)",
            "memory(argmem: read, inaccessiblemem: write)",
        ] {
            let effects = parse_memory_attribute(text).expect(text);
            assert_eq!(effects.text(), text);
        }
    }

    #[test]
    fn integer_pair_attributes_round_trip() {
        for (text, code, packed) in [
            ("allocsize(0)", 51, u64::from(u32::MAX)),
            ("allocsize(0,4294967295)", 51, u64::from(u32::MAX)),
            ("allocsize(0,1)", 51, 1),
            ("allocsize(1,2)", 51, (1u64 << 32) | 2),
            ("vscale_range(2)", 74, (2u64 << 32) | 2),
            ("vscale_range(1,16)", 74, (1u64 << 32) | 16),
            ("vscale_range(2,0)", 74, 2u64 << 32),
            ("vscale_range(2,32)", 74, (2u64 << 32) | 32),
        ] {
            let attr = Attribute(text.to_string());
            assert_eq!(encode_attribute(&attr).unwrap(), vec![1, code, packed]);
            let decoded = decode_int_attribute(code, packed).unwrap();
            let expected = match text {
                "allocsize(0,4294967295)" => "allocsize(0)",
                "vscale_range(2)" => "vscale_range(2,2)",
                _ => text,
            };
            assert_eq!(decoded, Attribute(expected.to_string()));
        }
    }

    #[test]
    fn captures_and_denormal_attributes_round_trip() {
        for (text, code, value, canonical) in [
            ("captures(none)", 102, 0, "captures(none)"),
            ("captures(address)", 102, 51, "captures(address)"),
            (
                "captures(ret: address, provenance)",
                102,
                15,
                "captures(ret: address, provenance)",
            ),
            (
                "captures(address, ret: none)",
                102,
                48,
                "captures(address, ret: none)",
            ),
            (
                "captures(address_is_null, ret: address, provenance)",
                102,
                31,
                "captures(address_is_null, ret: address, provenance)",
            ),
            ("denormal_fpenv(ieee)", 106, 0, "denormal_fpenv(ieee)"),
            (
                "denormal_fpenv(dynamic, float: preservesign)",
                106,
                95,
                "denormal_fpenv(dynamic, float: preservesign)",
            ),
            (
                "denormal_fpenv(float: preservesign|ieee)",
                106,
                16,
                "denormal_fpenv(float: preservesign|ieee)",
            ),
        ] {
            let attr = Attribute(text.to_string());
            assert_eq!(encode_attribute(&attr).unwrap(), vec![1, code, value]);
            assert_eq!(
                decode_int_attribute(code, value).unwrap(),
                Attribute(canonical.to_string())
            );
        }
    }

    #[test]
    fn deduplicate_treats_equals_and_parenthesized_forms_as_the_same_kind() {
        let mut values = attrs(&["align=8", "noundef", "align(16)"]);
        deduplicate_attributes(&mut values);
        assert_eq!(values, attrs(&["align(16)", "noundef"]));
    }

    #[test]
    fn deduplicate_keeps_last_value_in_first_position() {
        let mut values = attrs(&["align 8", "noundef", "align 16", r#""k"="a""#, r#""k"="b""#]);
        deduplicate_attributes(&mut values);
        assert_eq!(values, attrs(&["align 16", "noundef", r#""k"="b""#]));
    }

    #[test]
    fn old_frame_pointer_attributes_become_one() {
        // `UpgradeAttributes`: `no-frame-pointer-elim`="true" goes before
        // `no-frame-pointer-elim-non-leaf`, in any order, and the result
        // before a `frame-pointer` of the group.
        const ELIM: &str = "no-frame-pointer-elim";
        const NON_LEAF: &str = "no-frame-pointer-elim-non-leaf";
        for (group, expected) in [
            (&[(ELIM, "true"), (NON_LEAF, "")][..], "all"),
            (&[(NON_LEAF, ""), (ELIM, "true")], "all"),
            (&[(NON_LEAF, ""), (ELIM, "false")], "non-leaf"),
            (&[(ELIM, "false")], "none"),
            (&[("frame-pointer", "all"), (NON_LEAF, "")], "non-leaf"),
            (&[(ELIM, "false"), ("frame-pointer", "all")], "none"),
        ] {
            let mut operands = vec![1, u64::from(FUNCTION_INDEX)];
            for (kind, value) in group {
                operands.push(4);
                for text in [kind, value] {
                    operands.extend(text.bytes().map(u64::from));
                    operands.push(0);
                }
            }
            let record = Record {
                code: 3,
                operands: operands.into(),
                blob: None,
            };
            let (_, _, mut attrs) =
                decode_attribute_group(&record, &TypeTable::new(), &[], None, &mut Vec::new())
                    .expect("decode the group");
            deduplicate_attributes(&mut attrs);
            let expected = format!("\"frame-pointer\"=\"{expected}\"");
            assert_eq!(attrs, [Attribute(expected)], "{group:?}");
        }
    }
}
