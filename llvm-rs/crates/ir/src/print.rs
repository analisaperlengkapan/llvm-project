//! Deterministic textual LLVM IR printer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;

use llvm_rust_support::{FastHashMap, FastHashSet, Symbol};
use std::sync::Arc;

use crate::constant::{ConstExpr, ConstId, ConstKind, Constant, GepExpr, InlineAsmData};
use crate::debug::{self, DebugKind, DebugLocation, DebugNode, DebugRecord, DebugRecordKind};
use crate::function::{Block, BlockId, FuncId, Function, LOCAL_SLOT_PREFIX, LocalId};
use crate::inst::{
    Attribute, BinOp, CallData, CastOp, CmpXchgData, FastMath, FcmpPred, IcmpPred, InsertValueData,
    InstId, InstKind, Instruction, IntFlags, LandingPadClause, OperandBundle, SyncScope, TailKind,
};
use crate::linkage::{Linkage, Visibility};
use crate::module::{
    Global, GlobalId, GlobalKind, Metadata, MetadataId, MetadataOperand, Module, UseListOrder,
    UseListTarget,
};
use crate::names::{
    encode_name_bytes, quote_name, unescape_name, write_metadata_identifier, write_name,
    write_quoted_bytes,
};
use crate::summary::{
    GlobalSummary, RefKind, SummaryCall, SummaryFlags, SummaryKind, SummaryRef, TypeIdSummary,
    WpdByArg, WpdResolution,
};
use crate::ty::{
    FloatKind, MESSAGE_TYPE_LIMIT, Type, TypeId, TypeTable, write_i128, write_type_within,
    write_u64,
};

fn write_optional_calling_conv(out: &mut Text, calling_conv: u32) {
    if let Some(vlen) = crate::riscv_vls_cc_vlen(calling_conv) {
        out.push_str("riscv_vls_cc(");
        write_u64(out, u64::from(vlen));
        out.push_str(") ");
    } else if let Some(name) = crate::calling_conv_name(calling_conv) {
        out.push_str(name);
        out.push(' ');
        if matches!(name, "avr_intrcc" | "avr_signalcc") {
            out.push(' ');
        }
    } else if calling_conv != 0 {
        out.push_str("cc");
        write_u64(out, u64::from(calling_conv));
        out.push(' ');
    }
}
use crate::value::{Operand, OperandKind};
use crate::verify::Dump;
use crate::verify_debug::by_kind;

/// How long the text of any module may get, whatever it was read from.
pub(crate) const TEXT_LIMIT: usize = 1 << 28;

/// The module text on its way out, and how long it may get.
///
/// Bitcode numbers its types and constants, so a file of a few hundred bytes
/// can name each of them twice in the next one. The text spells them out, and
/// then doubles with each of them (divergence D-0053). Everything that can
/// repeat a part of the input in the text stops once the text is full, and
/// [`Text::hand_on`] then reports that.
struct Text {
    text: String,
    /// How long `text` may get before it is handed on.
    limit: usize,
    /// The most that one such piece may have.
    piece: usize,
    /// How much all pieces may still have together.
    left: usize,
    /// How long one type may get. The rest of it is left out.
    type_limit: usize,
}

impl std::ops::Deref for Text {
    type Target = String;

    #[inline]
    fn deref(&self) -> &String {
        &self.text
    }
}

impl std::ops::DerefMut for Text {
    #[inline]
    fn deref_mut(&mut self) -> &mut String {
        &mut self.text
    }
}

impl Text {
    /// The text of a module that was read from `input_len` bytes. It may have
    /// 1024 bytes for each of them: a call can name a function in a few bits,
    /// and C++ names of a few kilobytes are common. A line of it is not much
    /// longer than what it was read from, and has to fit in memory.
    fn of_input(input_len: usize) -> Self {
        let left = input_len.saturating_mul(1024).max(TEXT_LIMIT);
        let piece = input_len.saturating_mul(256).max(TEXT_LIMIT);
        Self {
            text: String::new(),
            limit: piece,
            piece,
            left,
            type_limit: usize::MAX,
        }
    }

    /// Text that nothing bounds but memory.
    fn unlimited() -> Self {
        Self::of_input(usize::MAX)
    }

    /// The text of values in messages, where types end as in any message.
    fn of_messages() -> Self {
        Self {
            type_limit: MESSAGE_TYPE_LIMIT,
            ..Self::of_input(0)
        }
    }

    #[inline]
    fn is_full(&self) -> bool {
        self.text.len() > self.limit
    }

    /// Gives the text so far to `emit`, and starts again with none.
    fn hand_on(
        &mut self,
        emit: &mut dyn FnMut(&str) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        self.check()?;
        self.left -= self.text.len();
        self.limit = self.piece.min(self.left);
        emit(&self.text)?;
        self.text.clear();
        Ok(())
    }

    /// Takes the text of one value for a message, which begins at `start`:
    /// the first part of it if the text is full.
    fn take_message(&mut self, start: usize) -> String {
        let mut end = self.text.len().min(self.limit).max(start);
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        self.text.truncate(end);
        let message = self.text.split_off(start);
        self.left = self.left.saturating_sub(message.len());
        self.limit = self.piece.min(self.left);
        message
    }

    fn check(&self) -> std::io::Result<()> {
        if self.is_full() {
            return Err(std::io::Error::other(TEXT_TOO_LARGE));
        }
        Ok(())
    }
}

/// The error of [`print_module_chunks`] for a module whose text is much larger
/// than what it was read from.
pub const TEXT_TOO_LARGE: &str = "the text of the module is too large";

/// Writes a type, or its start if the text is full.
#[inline]
fn write_type(out: &mut Text, table: &TypeTable, id: TypeId) {
    let start = out.len();
    let limit = out.limit.min(start.saturating_add(out.type_limit));
    write_type_within(out, table, id, limit);
    if out.len() - start > out.type_limit {
        shorten_type(out, start);
    }
}

/// Ends the type from `start` on as [`crate::ty::TypeDisplay`] does.
#[cold]
fn shorten_type(out: &mut Text, start: usize) {
    let mut end = start + out.type_limit - 3;
    while !out.is_char_boundary(end) {
        end -= 1;
    }
    out.truncate(end);
    out.push_str("...");
}

/// Prints a module in canonical textual form.
///
/// The text of a small module can be too large for any machine:
/// [`print_module_within`] is for input that is not trusted.
pub fn print_module(module: &Module) -> String {
    let instruction_count: usize = module
        .functions
        .iter()
        .map(|(_, function)| function.insts.len())
        .sum();
    let mut result = Text::unlimited();
    result.reserve(
        instruction_count.saturating_mul(48)
            + module.metadata.len().saturating_mul(96)
            + module.globals.len().saturating_mul(64)
            + module.named_types.len().saturating_mul(32)
            + 4096,
    );
    print_module_into(module, &mut result, &mut |_| Ok(()), false, None)
        .expect("writing to String cannot fail");
    result.text
}

/// Prints a module that was read from `input_len` bytes, unless its text is
/// much larger than that.
pub fn print_module_within(module: &Module, input_len: usize) -> std::io::Result<String> {
    let mut result = Text::of_input(input_len);
    print_module_into(module, &mut result, &mut |_| Ok(()), false, None)?;
    result.check()?;
    Ok(result.text)
}

/// The parts of the module's text that the verifier prints after a message,
/// as C++'s `CheckFailed` does. One print of the module serves all of them.
#[derive(Default)]
struct Capture {
    /// The instructions wanted, and the text of each as [`print_module`]
    /// prints it: two leading spaces, its result, its operands and its
    /// attachments, numbered as in the whole module.
    wanted: FastHashSet<(FuncId, InstId)>,
    texts: FastHashMap<(FuncId, InstId), String>,
    /// The call arguments wanted, and each as `<type> <value>` (C++'s
    /// `printAsOperand` with its type).
    wanted_args: FastHashSet<(FuncId, InstId, u32)>,
    arg_texts: FastHashMap<(FuncId, InstId, u32), String>,
    /// The declarations wanted, and each with the comment above it.
    wanted_declarations: FastHashSet<FuncId>,
    declaration_texts: FastHashMap<FuncId, String>,
    /// The functions that hold what is wanted: the others are not printed.
    functions: FastHashSet<FuncId>,
}

/// The values the verifier prints after its messages: instructions (and
/// call arguments) and declarations, which need a print of the functions,
/// and the rest, which need only the module's metadata numbering.
#[derive(Default)]
pub(crate) struct DumpRequest {
    declarations: FastHashSet<FuncId>,
    insts: FastHashSet<(FuncId, InstId)>,
    args: FastHashSet<(FuncId, InstId, u32)>,
    others: FastHashSet<Dump>,
}

impl DumpRequest {
    pub(crate) fn add(&mut self, dump: Dump) {
        match dump {
            Dump::Inst(func, inst, arg) => {
                self.insts.insert((func, inst));
                if let Some(index) = arg {
                    self.args.insert((func, inst, index));
                }
            }
            Dump::Argument(func, inst, index) => {
                self.insts.insert((func, inst));
                self.args.insert((func, inst, index));
            }
            Dump::Declaration(func) => {
                self.declarations.insert(func);
            }
            Dump::Number(_) | Dump::Signed(_) => {}
            other => {
                self.others.insert(other);
            }
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.insts.is_empty() && self.declarations.is_empty() && self.others.is_empty()
    }
}

/// The lines printed for each requested value.
#[derive(Default)]
pub(crate) struct DumpTexts {
    declarations: FastHashMap<FuncId, String>,
    insts: FastHashMap<(FuncId, InstId), String>,
    args: FastHashMap<(FuncId, InstId, u32), String>,
    others: FastHashMap<Dump, Vec<String>>,
}

impl DumpTexts {
    /// Appends the lines C++ prints for `dump`: for an instruction with an
    /// argument, the argument and then the instruction. Many messages can
    /// name one value, so all of them share the `left` bytes.
    pub(crate) fn push_text(&self, dump: Dump, left: &mut usize, notes: &mut Vec<String>) {
        let mut push = |text: &String| {
            let mut end = text.len().min(*left);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            *left -= end;
            notes.push(text[..end].to_string());
        };
        match dump {
            Dump::Number(value) => push(&value.to_string()),
            Dump::Signed(value) => push(&value.to_string()),
            Dump::Declaration(func) => self.declarations.get(&func).into_iter().for_each(push),
            Dump::Argument(func, inst, index) => {
                let arg = self.args.get(&(func, inst, index));
                arg.into_iter().for_each(push);
            }
            Dump::Inst(func, inst, arg) => {
                let arg = arg.and_then(|index| self.args.get(&(func, inst, index)));
                let inst = self.insts.get(&(func, inst));
                arg.into_iter().chain(inst).for_each(push);
            }
            other => {
                let lines = self.others.get(&other);
                lines.into_iter().flatten().for_each(push);
            }
        }
    }
}

/// Prints every requested value as C++'s `VerifierSupport::Write` does,
/// numbered as in the whole module.
pub(crate) fn dump_texts(module: &Module, request: DumpRequest) -> DumpTexts {
    let functions = request.insts.iter().map(|(func, _)| *func);
    let mut capture = Capture {
        functions: functions
            .chain(request.declarations.iter().copied())
            .collect(),
        wanted: request.insts,
        wanted_args: request.args,
        wanted_declarations: request.declarations,
        ..Capture::default()
    };
    if !capture.wanted.is_empty() || !capture.wanted_declarations.is_empty() {
        let mut out = Text::of_messages();
        let _ = print_module_into(module, &mut out, &mut |_| Ok(()), true, Some(&mut capture));
    }
    let mut others = FastHashMap::default();
    if !request.others.is_empty() {
        let (_, ids) = metadata_numbering(module);
        let mut block_slots: FastHashMap<FuncId, Vec<Option<usize>>> = FastHashMap::default();
        let mut text = Text::of_messages();
        for dump in request.others {
            text.clear();
            let mut lines = Vec::with_capacity(1);
            match dump {
                Dump::Inst(..)
                | Dump::Argument(..)
                | Dump::Declaration(_)
                | Dump::Number(_)
                | Dump::Signed(_) => continue,
                Dump::Metadata(id) => {
                    write_metadata_dump(module, id, &ids, &mut text);
                    lines.push(text.take_message(0));
                }
                Dump::Record(func, inst, index) => {
                    let Some(record) = module.functions.try_get(func).and_then(|function| {
                        function
                            .inst_metadata
                            .debug_records(inst)
                            .get(index as usize)
                    }) else {
                        continue;
                    };
                    write_debug_record(module, record, &ids, &mut text);
                    lines.push(text.take_message(0));
                }
                Dump::Block(func, block) => {
                    let Some(function) = module.functions.try_get(func) else {
                        continue;
                    };
                    // One numbering per function, not per block printed.
                    let slots = block_slots
                        .entry(func)
                        .or_insert_with(|| block_slot_numbers(function));
                    text.push_str("label %");
                    write_block_label(&mut text, module, function, block, slots);
                    lines.push(text.take_message(0));
                }
                Dump::Param(func, local) => {
                    let Some(function) = module.functions.try_get(func) else {
                        continue;
                    };
                    write_type(&mut text, &module.types, function.local_type(local));
                    text.push_str(" %");
                    let unnamed = |local| {
                        function.local_slot(local).is_none() && function.local_name(local).is_none()
                    };
                    if unnamed(local) {
                        // The parameters of a declaration have no numbers.
                        let number = (0..local).filter(|&before| unnamed(before)).count();
                        write_u64(&mut text, number as u64);
                    } else {
                        write_local_name(&mut text, module, function, local);
                    }
                    lines.push(text.take_message(0));
                }
                Dump::Function(func) => {
                    let Some(function) = module.functions.try_get(func) else {
                        continue;
                    };
                    write_pointer_operand_type(&mut text, function.addrspace);
                    text.push('@');
                    write_function_name(&mut text, module, func);
                    lines.push(text.take_message(0));
                }
                Dump::Global(global) => {
                    let Some(data) = module.globals.try_get(global) else {
                        continue;
                    };
                    write_pointer_operand_type(&mut text, data.addrspace);
                    text.push('@');
                    write_global_name(&mut text, module, global);
                    lines.push(text.take_message(0));
                }
                Dump::Constant(id) => {
                    write_type(&mut text, &module.types, module.constant(id).ty);
                    text.push(' ');
                    write_constant(module, id, &mut text);
                    lines.push(text.take_message(0));
                }
                Dump::NamedMetadata(index) => {
                    let Some((name, nodes)) = module.named_metadata.get(index as usize) else {
                        continue;
                    };
                    // `NamedMDNode::print` ends its line, and `Write` ends
                    // another.
                    write_named_metadata(module, *name, nodes, &ids, &mut text);
                    lines.push(text.take_message(0));
                    lines.push(String::new());
                }
            }
            others.insert(dump, lines);
        }
    }
    DumpTexts {
        declarations: capture.declaration_texts,
        insts: capture.texts,
        args: capture.arg_texts,
        others,
    }
}

/// `ptr ` or `ptr addrspace(N) `: the type `printAsOperand` puts before a
/// global value.
fn write_pointer_operand_type(out: &mut Text, addrspace: u32) {
    out.push_str("ptr");
    if addrspace != 0 {
        out.push_str(" addrspace(");
        write_u64(out, u64::from(addrspace));
        out.push(')');
    }
    out.push(' ');
}

/// `Metadata::print`: a numbered node as `!N = <node>`, anything else
/// (a string, a value, an expression) as it is written as an operand.
fn write_metadata_dump(module: &Module, id: MetadataId, ids: &MetadataNumbers, out: &mut Text) {
    let numbered = match module.metadata(id) {
        Metadata::Debug(node) => !matches!(
            node.kind,
            crate::debug::DebugKind::Expression { .. } | crate::debug::DebugKind::ArgList { .. }
        ),
        Metadata::Node { .. } | Metadata::Location { .. } => true,
        _ => false,
    };
    if numbered && let Some(number) = ids.get(&id) {
        out.push('!');
        write_u64(out, u64::from(*number));
        out.push_str(" = ");
    }
    write_metadata_inline(module, id, ids, out);
}

/// Prints a module in chunks, flushing after each function.
///
/// This keeps the textual output out of a single large allocation, which
/// matters for large modules where the full string is much larger than one
/// function body. Long runs of globals and metadata nodes are flushed every
/// [`CHUNK_BYTES`] too: the metadata of a module with debug information can
/// be larger than all of its functions together.
///
/// The module was read from `input_len` bytes. A text that is much larger
/// than that is an error ([`TEXT_TOO_LARGE`]).
pub fn print_module_chunks(
    module: &Module,
    input_len: usize,
    emit: &mut dyn FnMut(&str) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut chunk = Text::of_input(input_len);
    print_module_into(module, &mut chunk, emit, true, None)
}

/// How much text the chunked printer collects in a run of globals or
/// metadata nodes before it hands the text on.
const CHUNK_BYTES: usize = 512 * 1024;

/// Hands `out` on once it holds [`CHUNK_BYTES`]. Callers flush only between
/// two items of one section, never after its last item: the code that joins
/// sections looks at the trailing newlines of `out`, and so sees the same
/// text as the unchunked printer.
fn flush_full(
    out: &mut Text,
    emit: &mut dyn FnMut(&str) -> std::io::Result<()>,
    chunked: bool,
) -> std::io::Result<()> {
    if chunked && out.len() >= CHUNK_BYTES {
        out.hand_on(emit)?;
    }
    Ok(())
}

fn print_module_into(
    module: &Module,
    out: &mut Text,
    emit: &mut dyn FnMut(&str) -> std::io::Result<()>,
    chunked: bool,
    capture: Option<&mut Capture>,
) -> std::io::Result<()> {
    let program_addrspace = module.program_address_space();
    let mut emitted_blank = false;
    let ordered_functions = module.ordered_functions();
    let captures_only = capture.is_some();
    let printed = |ids: Vec<GlobalId>| if captures_only { Vec::new() } else { ids };
    let globals = printed(module.ordered_globals());
    let aliases = printed(module.ordered_aliases());
    let ifuncs = printed(module.ordered_ifuncs());
    let named_types = if captures_only {
        Vec::new()
    } else {
        ordered_named_types(module)
    };
    let (ordered_metadata, metadata_ids) = metadata_numbering(module);
    // A blank line comes before each section, so none ends the text: what
    // the module has but does not print must not count.
    let has_globals = !globals.is_empty() || !aliases.is_empty() || !ifuncs.is_empty();
    let has_metadata = !ordered_metadata.is_empty() || !module.named_metadata.is_empty();
    let has_body = has_globals
        || !ordered_functions.is_empty()
        || has_metadata
        || named_types.iter().any(|&id| module.types.is_defined(id));
    if let Some(value) = &module.source_filename {
        out.push_str("source_filename = ");
        write_quoted_bytes(out, value.as_bytes());
        out.push('\n');
    }
    if let Some(value) = module.data_layout() {
        out.push_str("target datalayout = ");
        write_quoted_bytes(out, value.as_bytes());
        out.push('\n');
    }
    if let Some(value) = &module.target_triple {
        out.push_str("target triple = ");
        write_quoted_bytes(out, value.as_bytes());
        out.push('\n');
    }
    if (module.source_filename.is_some()
        || module.data_layout().is_some()
        || module.target_triple.is_some())
        && (has_body || !module.module_asm.is_empty())
    {
        out.push('\n');
    }
    if !module.module_asm.is_empty() {
        for fragment in &module.module_asm {
            out.push_str("module asm");
            let mut first = true;
            if let Some(features) = &fragment.target_features {
                out.push_str(if first { "(" } else { ", " });
                out.push_str("target_features: ");
                write_quoted_bytes(out, features.as_bytes());
                first = false;
            }
            if let Some(cpu) = &fragment.target_cpu {
                out.push_str(if first { "(" } else { ", " });
                out.push_str("target_cpu: ");
                write_quoted_bytes(out, cpu.as_bytes());
                first = false;
            }
            if !first {
                out.push(')');
            }
            out.push('\n');
            let mut rest = fragment.text.as_slice();
            loop {
                let (front, next) = match rest.iter().position(|byte| *byte == b'\n') {
                    Some(index) => (&rest[..index], &rest[index + 1..]),
                    None => (rest, &rest[rest.len()..]),
                };
                out.push_str("    ");
                write_quoted_bytes(out, front);
                out.push('\n');
                if next.is_empty() {
                    break;
                }
                rest = next;
            }
        }
        if has_body {
            out.push('\n');
        }
    }

    for &id in &named_types {
        if !module.types.is_defined(id) {
            continue;
        }
        let name = module.types.name(id).unwrap_or("anonymous");
        if module.types.is_opaque(id) {
            out.push('%');
            crate::ty::write_struct_name(out, name);
            out.push_str(" = type opaque\n");
            continue;
        }
        let (fields, packed) = module.types.struct_body(id).unwrap_or((&[], false));
        out.push('%');
        crate::ty::write_struct_name(out, name);
        out.push_str(" = type ");
        write_struct_body(out, module, fields, packed);
        out.push('\n');
    }
    if !named_types.is_empty() {
        out.push('\n');
    }

    for comdat_id in module.used_comdats() {
        let Some(comdat) = module.comdat_at(comdat_id) else {
            continue;
        };
        let _ = writeln!(
            out,
            "${} = comdat {}",
            quote_comdat_name(module.name(comdat.name)),
            comdat.selection.as_str()
        );
        out.push('\n');
    }

    let mut group_map = FastHashMap::default();
    let mut inline_groups: FastHashMap<FuncId, u32> = FastHashMap::default();
    let groups = module.attr_groups();
    let mut group_texts: Vec<String> = Vec::with_capacity(groups.len());
    let mut group_comments_text: Vec<Option<String>> = Vec::with_capacity(groups.len());
    // Attribute text comes from untrusted IR. RandomState prevents an input
    // from choosing colliding bodies for every group.
    let mut group_positions: HashMap<String, u32> = HashMap::with_capacity(groups.len());
    // Numbered as `SlotTracker` does: the groups of the variables, then those
    // of the functions, then those of the calls.
    let mut variable_groups = FastHashSet::default();
    for id in module.ordered_globals() {
        if let Some(raw) = module.globals[id].attr_group
            && variable_groups.insert(raw)
            && let Some(text) = module.attr_group_text(raw)
        {
            let (text, comment) = group_body_and_comment_cached(
                text,
                module
                    .attr_group_attributes(raw)
                    .map(|attrs| attrs.as_slice()),
            );
            let printed = *group_positions.entry(text.clone()).or_insert_with(|| {
                let index = group_texts.len() as u32;
                group_texts.push(text);
                group_comments_text.push(comment);
                index
            });
            group_map.insert(raw, printed);
        }
    }
    for id in &ordered_functions {
        let function = &module.functions[*id];
        if let Some(raw) = function.attr_group() {
            // Functions share groups: normalize each group's text once, not
            // once per function (the text can be long).
            if group_map.contains_key(&raw) {
                continue;
            }
            if let Some(text) = module.attr_group_text(raw) {
                let (text, comment) = group_body_and_comment_cached(
                    text,
                    module
                        .attr_group_attributes(raw)
                        .map(|attrs| attrs.as_slice()),
                );
                let printed = *group_positions.entry(text.clone()).or_insert_with(|| {
                    let index = group_texts.len() as u32;
                    group_texts.push(text);
                    group_comments_text.push(comment);
                    index
                });
                group_map.insert(raw, printed);
            }
        } else {
            for attr in function.attrs.iter() {
                if let Some(raw) = parse_group_ref(&attr.0)
                    && !group_map.contains_key(&raw)
                    && let Some(text) = module.attr_group_text(raw)
                {
                    let (text, comment) = group_body_and_comment_cached(
                        text,
                        module
                            .attr_group_attributes(raw)
                            .map(|attrs| attrs.as_slice()),
                    );
                    let printed = *group_positions.entry(text.clone()).or_insert_with(|| {
                        let index = group_texts.len() as u32;
                        group_texts.push(text);
                        group_comments_text.push(comment);
                        index
                    });
                    group_map.insert(raw, printed);
                }
            }
            let text = inline_group_text(function);
            if !text.is_empty() {
                let group = match group_positions.get(&text) {
                    Some(group) => *group,
                    None => {
                        let group = group_texts.len() as u32;
                        let comment = comment_from_normalized(&text);
                        group_positions.insert(text.clone(), group);
                        group_texts.push(text);
                        group_comments_text.push((!comment.is_empty()).then_some(comment));
                        group
                    }
                };
                inline_groups.insert(*id, group);
            }
        }
    }
    // The walk ends once every group has its number: most modules name them all
    // early, and only an unused group makes it read every call.
    let mut unnumbered: FastHashSet<u32> = groups
        .iter()
        .map(|(raw, _)| *raw)
        .filter(|raw| !group_map.contains_key(raw))
        .collect();
    let mut number_call_group = |raw: u32| {
        let Some(text) = module.attr_group_text(raw) else {
            return;
        };
        let (text, comment) = group_body_and_comment_cached(
            text,
            module
                .attr_group_attributes(raw)
                .map(|attrs| attrs.as_slice()),
        );
        let printed = *group_positions.entry(text.clone()).or_insert_with(|| {
            let index = group_texts.len() as u32;
            group_texts.push(text);
            group_comments_text.push(comment);
            index
        });
        group_map.insert(raw, printed);
    };
    let calls = ordered_functions.iter().flat_map(|id| {
        let function = &module.functions[*id];
        function
            .blocks_in_order()
            .flat_map(|(_, block)| &block.insts)
            .filter_map(|inst| match &function.insts[*inst].kind {
                InstKind::Call { data, .. }
                | InstKind::CallBr { data, .. }
                | InstKind::Invoke { data, .. } => Some(data),
                _ => None,
            })
    });
    for data in calls {
        if unnumbered.is_empty() {
            break;
        }
        if let Some(raw) = data.attr_group {
            if unnumbered.remove(&raw) {
                number_call_group(raw);
            }
            continue;
        }
        for attr in data.attrs.iter() {
            if let Some(raw) = parse_group_ref(&attr.0)
                && unnumbered.remove(&raw)
            {
                number_call_group(raw);
            }
        }
    }

    let mut use_list_orders: FastHashMap<FuncId, Vec<UseListOrder>> = FastHashMap::default();
    for order in &module.use_list_orders {
        if let (Some(function), UseListTarget::Block(_)) = (order.function, order.target) {
            use_list_orders
                .entry(function)
                .or_default()
                .push(order.clone());
        }
    }
    let mut cache = PrintCache {
        metadata_ids,
        types: FastHashMap::default(),
        constants: ConstantCache::default(),
        statepoints: FastHashMap::default(),
        use_list_orders,
        capture,
    };
    for (index, id) in globals.iter().enumerate() {
        if index != 0 {
            flush_full(out, emit, chunked)?;
        }
        print_global(
            module,
            *id,
            &module.globals[*id],
            &mut cache,
            &group_map,
            out,
        );
    }
    if !globals.is_empty() && (!aliases.is_empty() || !ifuncs.is_empty()) {
        out.push('\n');
    }
    for (index, id) in aliases.iter().enumerate() {
        if index != 0 {
            flush_full(out, emit, chunked)?;
        }
        print_global(
            module,
            *id,
            &module.globals[*id],
            &mut cache,
            &group_map,
            out,
        );
    }
    if !aliases.is_empty() && !ifuncs.is_empty() {
        out.push('\n');
    }
    for (index, id) in ifuncs.iter().enumerate() {
        if index != 0 {
            flush_full(out, emit, chunked)?;
        }
        print_global(
            module,
            *id,
            &module.globals[*id],
            &mut cache,
            &group_map,
            out,
        );
    }
    if has_globals && (!ordered_functions.is_empty() || !group_texts.is_empty() || has_metadata) {
        out.push('\n');
    }
    if chunked && !out.is_empty() {
        emitted_blank = out.ends_with("\n\n");
        out.hand_on(emit)?;
    }

    let mut first_function = true;
    // The "Function Attrs" comment of each printed group, made once.
    let mut group_comments: Vec<Option<Option<String>>> =
        group_comments_text.into_iter().map(Some).collect();
    for id in ordered_functions {
        let function = &module.functions[id];
        if let Some(capture) = &cache.capture
            && !capture.wanted_declarations.contains(&id)
        {
            // Messages show instructions of this function, but not the rest.
            if capture.functions.contains(&id) {
                capture_instructions(
                    module,
                    id,
                    function,
                    &group_map,
                    &mut cache,
                    program_addrspace,
                    out,
                );
            }
            continue;
        }
        if !first_function {
            out.push('\n');
        }
        first_function = false;
        let start = out.len();
        let printed = function
            .attr_group()
            .and_then(|raw| group_map.get(&raw).copied())
            .or_else(|| inline_groups.get(&id).copied())
            .or_else(|| single_group_ref(function, &group_map));
        let inline_comment = if printed.is_none() {
            function_attr_text(function, &group_map, &group_texts)
        } else {
            None
        };
        let comment = match printed {
            Some(printed) => group_comments[printed as usize]
                .get_or_insert_with(|| function_attr_text(function, &group_map, &group_texts))
                .as_deref(),
            None => inline_comment.as_deref(),
        };
        if let Some(text) = comment {
            out.push_str("; Function Attrs: ");
            write_attributes(out, module, text);
            out.push('\n');
        }
        if function.is_declaration {
            let name = module.name(function.name);
            if name.starts_with("llvm.") && !crate::intrinsics::is_known_intrinsic(name) {
                let _ = writeln!(out, "; Unknown intrinsic");
            }
        }
        print_function(
            module,
            id,
            function,
            &group_map,
            inline_groups.get(&id).copied(),
            &mut cache,
            program_addrspace,
            emit,
            chunked,
            out,
        )?;
        if let Some(capture) = cache.capture.as_deref_mut() {
            let mut text = out.take_message(start);
            text.truncate(text.trim_end().len());
            capture.declaration_texts.insert(id, text);
            out.clear();
        }
        if chunked && !out.is_empty() {
            emitted_blank = out.ends_with("\n\n");
            out.hand_on(emit)?;
        }
    }

    if captures_only {
        return Ok(());
    }
    if !group_texts.is_empty() {
        if out.is_empty() {
            if !emitted_blank {
                out.push('\n');
            }
        } else {
            while out.ends_with('\n') {
                out.pop();
            }
            out.push_str("\n\n");
        }
        for (group, text) in group_texts.iter().enumerate() {
            let _ = write!(out, "attributes #{group} = {{ ");
            write_attributes(out, module, text);
            out.push_str(" }\n");
        }
    }
    print_metadata(
        module,
        &ordered_metadata,
        &cache.metadata_ids,
        !first_function || !group_texts.is_empty(),
        out,
        emit,
        chunked,
    )?;
    print_summary(module, out, emitted_blank);
    if chunked && !out.is_empty() {
        out.hand_on(emit)?;
    }
    Ok(())
}

fn print_summary(module: &Module, out: &mut Text, previous_blank: bool) {
    let Some(summary) = &module.summary else {
        return;
    };
    while out.ends_with('\n') {
        out.pop();
    }
    if out.is_empty() {
        if !previous_blank {
            out.push('\n');
        }
    } else {
        out.push_str("\n\n");
    }

    for (index, info) in summary.modules.iter().enumerate() {
        let _ = write!(out, "^{index} = module: (path: ");
        let path = if info.path.is_empty() {
            "[Regular LTO]"
        } else {
            &info.path
        };
        write_quoted_bytes(out, path.as_bytes());
        out.push_str(", hash: (");
        for (word, hash) in info.hash.iter().enumerate() {
            if word != 0 {
                out.push_str(", ");
            }
            let _ = write!(out, "{hash}");
        }
        out.push_str("))\n");
    }

    let mut entries: Vec<&GlobalSummary> = summary.entries.iter().collect();
    entries.sort_by_key(|entry| entry.guid);
    let mut slots = FastHashMap::default();
    for entry in &entries {
        let next = slots.len() as u32 + summary.modules.len() as u32;
        slots.entry(entry.guid).or_insert(next);
    }

    let mut vtables: Vec<_> = summary.type_id_vtables.iter().collect();
    vtables.sort_by(|a, b| a.name.cmp(&b.name));
    let vtable_base = summary.modules.len() as u32 + slots.len() as u32;

    let mut type_ids: Vec<&TypeIdSummary> = summary.type_ids.iter().collect();
    type_ids.sort_by_key(|type_id| type_id.guid);
    let type_id_base = vtable_base + vtables.len() as u32;
    let mut type_slots = FastHashMap::default();
    for (offset, type_id) in type_ids.iter().enumerate() {
        type_slots.insert(type_id.guid, type_id_base + offset as u32);
    }

    let mut index = 0;
    while index < entries.len() {
        let guid = entries[index].guid;
        let mut end = index + 1;
        while end < entries.len() && entries[end].guid == guid {
            end += 1;
        }
        let group = &entries[index..end];
        let slot = slots.get(&guid).copied().unwrap_or(0);
        let _ = write!(out, "^{slot} = gv: (");
        if let Some(name) = group[0].name {
            out.push_str("name: ");
            write_quoted_bytes(out, module.name(name).as_bytes());
        } else {
            let _ = write!(out, "guid: {guid}");
        }
        if group.iter().any(|entry| !entry.summaries.is_empty()) {
            out.push_str(", summaries: (");
            let mut first = true;
            for entry in group {
                for value in &entry.summaries {
                    if !first {
                        out.push_str(", ");
                    }
                    first = false;
                    write_value_summary(out, value, &slots, &type_slots);
                }
            }
            out.push(')');
        }
        out.push(')');
        if group[0].name.is_some() {
            let _ = write!(out, " ; guid = {guid}");
        }
        out.push('\n');
        index = end;
    }

    for type_id in &type_ids {
        let slot = type_slots.get(&type_id.guid).copied().unwrap_or(0);
        let _ = write!(out, "^{slot} = typeid: (name: ");
        write_quoted_bytes(out, &encode_name_bytes(&type_id.name));
        write_type_id_summary(out, type_id);
        let _ = writeln!(out, ") ; guid = {}", type_id.guid);
    }

    for (slot, vtable) in (vtable_base..).zip(vtables) {
        let _ = write!(out, "^{slot} = typeidCompatibleVTable: (name: ");
        write_quoted_bytes(out, &encode_name_bytes(&vtable.name));
        out.push_str(", summary: (");
        let mut first = true;
        for (offset, guid) in &vtable.entries {
            if !first {
                out.push_str(", ");
            }
            first = false;
            let _ = write!(
                out,
                "(offset: {offset}, ^{})",
                slots.get(guid).copied().unwrap_or(0)
            );
        }
        let _ = writeln!(out, ")) ; guid = {}", vtable.guid);
    }

    let mut slot = type_id_base + type_slots.len() as u32;
    if summary.flags != 0 {
        let _ = writeln!(out, "^{slot} = flags: {}", summary.flags);
        slot += 1;
    }
    let _ = writeln!(out, "^{slot} = blockcount: {}", summary.block_count);
}

fn write_value_summary(
    out: &mut Text,
    value: &crate::summary::ValueSummary,
    slots: &FastHashMap<u64, u32>,
    type_slots: &FastHashMap<u64, u32>,
) {
    let _ = write!(out, "{}: (module: ^", value.kind.name());
    match value.module {
        // A module that the index does not have.
        u32::MAX => out.push_str("-1"),
        module => {
            let _ = write!(out, "{module}");
        }
    }
    out.push_str(", flags: (");
    write_summary_flags(out, value.flags);
    out.push(')');
    match &value.kind {
        SummaryKind::Function { insts } => {
            let _ = write!(out, ", insts: {insts}");
            if value.func_flags != 0 {
                let _ = write!(
                    out,
                    ", funcFlags: (readNone: {}, readOnly: {}, noRecurse: {}, returnDoesNotAlias: {}, noInline: {}, alwaysInline: {}, noUnwind: {}, mayThrow: {}, hasUnknownCall: {}, mustBeUnreachable: {})",
                    value.func_flags & 1,
                    (value.func_flags >> 1) & 1,
                    (value.func_flags >> 2) & 1,
                    (value.func_flags >> 3) & 1,
                    (value.func_flags >> 4) & 1,
                    (value.func_flags >> 5) & 1,
                    (value.func_flags >> 6) & 1,
                    (value.func_flags >> 7) & 1,
                    (value.func_flags >> 8) & 1,
                    (value.func_flags >> 9) & 1
                );
            }
            if !value.calls.is_empty() {
                out.push_str(", calls: (");
                let mut first = true;
                for call in &value.calls {
                    if !first {
                        out.push_str(", ");
                    }
                    first = false;
                    write_summary_call(out, call, slots);
                }
                out.push(')');
            }
            write_type_id_info(out, value, type_slots);
            if !value.allocs.is_empty() {
                out.push_str(", allocs: (");
                for (alloc_index, alloc) in value.allocs.iter().enumerate() {
                    if alloc_index != 0 {
                        out.push_str(", ");
                    }
                    out.push_str("(versions: (");
                    for (version_index, version) in alloc.versions.iter().enumerate() {
                        if version_index != 0 {
                            out.push_str(", ");
                        }
                        out.push_str(alloc_type_name(*version));
                    }
                    out.push_str("), memProf: (");
                    for (mib_index, mib) in alloc.mibs.iter().enumerate() {
                        if mib_index != 0 {
                            out.push_str(", ");
                        }
                        let _ = write!(
                            out,
                            "(type: {}, stackIds: (",
                            alloc_type_name(mib.alloc_type)
                        );
                        for (id_index, id) in mib.stack_ids.iter().enumerate() {
                            if id_index != 0 {
                                out.push_str(", ");
                            }
                            let _ = write!(out, "{id}");
                        }
                        out.push_str("))");
                    }
                    out.push_str("))");
                }
                out.push(')');
            }
            if !value.callsites.is_empty() {
                out.push_str(", callsites: (");
                for (site_index, site) in value.callsites.iter().enumerate() {
                    if site_index != 0 {
                        out.push_str(", ");
                    }
                    match site.callee {
                        Some(guid) => {
                            let _ =
                                write!(out, "(callee: ^{}", slots.get(&guid).copied().unwrap_or(0));
                        }
                        None => out.push_str("(callee: null"),
                    }
                    out.push_str(", clones: (");
                    for (clone_index, clone) in site.clones.iter().enumerate() {
                        if clone_index != 0 {
                            out.push_str(", ");
                        }
                        let _ = write!(out, "{clone}");
                    }
                    out.push_str("), stackIds: (");
                    for (id_index, id) in site.stack_ids.iter().enumerate() {
                        if id_index != 0 {
                            out.push_str(", ");
                        }
                        let _ = write!(out, "{id}");
                    }
                    out.push_str("))");
                }
                out.push(')');
            }
        }
        SummaryKind::Variable {
            readonly,
            writeonly,
            constant,
            vcall_visibility,
            vtable_funcs,
        } => {
            let _ = write!(
                out,
                ", varFlags: (readonly: {}, writeonly: {}, constant: {}",
                u8::from(*readonly),
                u8::from(*writeonly),
                u8::from(*constant)
            );
            if !vtable_funcs.is_empty() {
                let _ = write!(out, ", vcall_visibility: {vcall_visibility}");
            }
            out.push(')');
            if !vtable_funcs.is_empty() {
                out.push_str(", vTableFuncs: (");
                let mut first = true;
                for (guid, offset) in vtable_funcs {
                    if !first {
                        out.push_str(", ");
                    }
                    first = false;
                    let _ = write!(
                        out,
                        "(virtFunc: ^{}, offset: {offset})",
                        slots.get(guid).copied().unwrap_or(0)
                    );
                }
                out.push(')');
            }
        }
        SummaryKind::Alias { aliasee } => {
            out.push_str(", aliasee: ");
            match aliasee.and_then(|guid| slots.get(&guid)) {
                Some(slot) => {
                    let _ = write!(out, "^{slot}");
                }
                None => out.push_str("null"),
            }
        }
    }
    if !value.refs.is_empty() {
        out.push_str(", refs: (");
        let mut first = true;
        for reference in &value.refs {
            if !first {
                out.push_str(", ");
            }
            first = false;
            write_summary_ref(out, reference, slots);
        }
        out.push(')');
    }
    out.push(')');
}

fn write_type_id_info(
    out: &mut Text,
    value: &crate::summary::ValueSummary,
    type_slots: &FastHashMap<u64, u32>,
) {
    let empty = value.type_tests.is_empty()
        && value.type_test_assume_vcalls.is_empty()
        && value.type_checked_load_vcalls.is_empty()
        && value.type_test_assume_const_vcalls.is_empty()
        && value.type_checked_load_const_vcalls.is_empty();
    if empty {
        return;
    }
    out.push_str(", typeIdInfo: (");
    let mut first = true;
    if !value.type_tests.is_empty() {
        out.push_str("typeTests: (");
        for (index, guid) in value.type_tests.iter().enumerate() {
            if index != 0 {
                out.push_str(", ");
            }
            match type_slots.get(guid) {
                Some(slot) => {
                    let _ = write!(out, "^{slot}");
                }
                None => {
                    let _ = write!(out, "{guid}");
                }
            }
        }
        out.push(')');
        first = false;
    }
    if !value.type_test_assume_vcalls.is_empty() {
        if !first {
            out.push_str(", ");
        }
        first = false;
        write_non_const_vcalls(
            out,
            "typeTestAssumeVCalls",
            &value.type_test_assume_vcalls,
            type_slots,
        );
    }
    if !value.type_checked_load_vcalls.is_empty() {
        if !first {
            out.push_str(", ");
        }
        first = false;
        write_non_const_vcalls(
            out,
            "typeCheckedLoadVCalls",
            &value.type_checked_load_vcalls,
            type_slots,
        );
    }
    if !value.type_test_assume_const_vcalls.is_empty() {
        if !first {
            out.push_str(", ");
        }
        first = false;
        write_const_vcalls(
            out,
            "typeTestAssumeConstVCalls",
            &value.type_test_assume_const_vcalls,
            type_slots,
        );
    }
    if !value.type_checked_load_const_vcalls.is_empty() {
        if !first {
            out.push_str(", ");
        }
        write_const_vcalls(
            out,
            "typeCheckedLoadConstVCalls",
            &value.type_checked_load_const_vcalls,
            type_slots,
        );
    }
    out.push(')');
}

fn write_non_const_vcalls(
    out: &mut Text,
    tag: &str,
    calls: &[(u64, u64)],
    type_slots: &FastHashMap<u64, u32>,
) {
    let _ = write!(out, "{tag}: (");
    for (index, (guid, offset)) in calls.iter().enumerate() {
        if index != 0 {
            out.push_str(", ");
        }
        write_vfunc_id(out, *guid, *offset, type_slots);
    }
    out.push(')');
}

fn write_const_vcalls(
    out: &mut Text,
    tag: &str,
    calls: &[(u64, u64, Vec<u64>)],
    type_slots: &FastHashMap<u64, u32>,
) {
    let _ = write!(out, "{tag}: (");
    for (index, (guid, offset, args)) in calls.iter().enumerate() {
        if index != 0 {
            out.push_str(", ");
        }
        out.push('(');
        write_vfunc_id(out, *guid, *offset, type_slots);
        if !args.is_empty() {
            out.push_str(", args: (");
            for (arg_index, arg) in args.iter().enumerate() {
                if arg_index != 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "{arg}");
            }
            out.push(')');
        }
        out.push(')');
    }
    out.push(')');
}

fn write_vfunc_id(out: &mut Text, guid: u64, offset: u64, type_slots: &FastHashMap<u64, u32>) {
    match type_slots.get(&guid) {
        Some(slot) => {
            let _ = write!(out, "vFuncId: (^{slot}, offset: {offset})");
        }
        None => {
            let _ = write!(out, "vFuncId: (guid: {guid}, offset: {offset})");
        }
    }
}

fn alloc_type_name(kind: u8) -> &'static str {
    match kind {
        0 => "none",
        1 => "notcold",
        2 => "cold",
        4 => "hot",
        _ => "none",
    }
}

fn write_summary_ref(out: &mut Text, reference: &SummaryRef, slots: &FastHashMap<u64, u32>) {
    match reference.kind {
        RefKind::Normal => {}
        RefKind::ReadOnly => out.push_str("readonly "),
        RefKind::WriteOnly => out.push_str("writeonly "),
    }
    let _ = write!(out, "^{}", slots.get(&reference.guid).copied().unwrap_or(0));
}

fn write_summary_call(out: &mut Text, call: &SummaryCall, slots: &FastHashMap<u64, u32>) {
    let _ = write!(
        out,
        "(callee: ^{}",
        slots.get(&call.guid).copied().unwrap_or(0)
    );
    if call.hotness != 0 {
        let name = match call.hotness {
            1 => "cold",
            2 => "none",
            3 => "hot",
            4 => "critical",
            _ => "unknown",
        };
        let _ = write!(out, ", hotness: {name}");
    }
    if call.tail {
        out.push_str(", tail: 1");
    }
    out.push(')');
}

fn write_type_id_summary(out: &mut Text, type_id: &TypeIdSummary) {
    out.push_str(", summary: (typeTestRes: (kind: ");
    out.push_str(match type_id.kind {
        0 => "unsat",
        1 => "byteArray",
        2 => "inline",
        3 => "single",
        4 => "allOnes",
        _ => "unknown",
    });
    let _ = write!(out, ", sizeM1BitWidth: {}", type_id.size_m1_bit_width);
    if type_id.align_log2 != 0 {
        let _ = write!(out, ", alignLog2: {}", type_id.align_log2);
    }
    if type_id.size_m1 != 0 {
        let _ = write!(out, ", sizeM1: {}", type_id.size_m1);
    }
    if type_id.bit_mask != 0 {
        let _ = write!(out, ", bitMask: {}", type_id.bit_mask);
    }
    if type_id.inline_bits != 0 {
        let _ = write!(out, ", inlineBits: {}", type_id.inline_bits);
    }
    out.push(')');
    if !type_id.wpd.is_empty() {
        out.push_str(", wpdResolutions: (");
        let mut first = true;
        for wpd in &type_id.wpd {
            if !first {
                out.push_str(", ");
            }
            first = false;
            write_wpd_resolution(out, wpd);
        }
        out.push(')');
    }
    out.push(')');
}

fn write_wpd_resolution(out: &mut Text, wpd: &WpdResolution) {
    let _ = write!(out, "(offset: {}, wpdRes: (kind: ", wpd.offset);
    out.push_str(match wpd.kind {
        0 => "indir",
        1 => "singleImpl",
        2 => "branchFunnel",
        _ => "indir",
    });
    if let Some(name) = &wpd.single_impl_name {
        out.push_str(", singleImplName: ");
        write_quoted_bytes(out, &encode_name_bytes(name));
    }
    if !wpd.by_arg.is_empty() {
        out.push_str(", resByArg: (");
        let mut first = true;
        for by_arg in &wpd.by_arg {
            if !first {
                out.push_str(", ");
            }
            first = false;
            write_wpd_by_arg(out, by_arg);
        }
        out.push(')');
    }
    out.push_str("))");
}

fn write_wpd_by_arg(out: &mut Text, by_arg: &WpdByArg) {
    out.push_str("args: (");
    for (index, arg) in by_arg.args.iter().enumerate() {
        if index != 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{arg}");
    }
    out.push_str("), byArg: (kind: ");
    out.push_str(match by_arg.kind {
        0 => "indir",
        1 => "uniformRetVal",
        2 => "uniqueRetVal",
        3 => "virtualConstProp",
        _ => "indir",
    });
    if by_arg.kind == 1 || by_arg.kind == 2 {
        let _ = write!(out, ", info: {}", by_arg.info);
    }
    if by_arg.byte != 0 || by_arg.bit != 0 {
        let _ = write!(out, ", byte: {}, bit: {}", by_arg.byte, by_arg.bit);
    }
    out.push(')');
}

fn write_summary_flags(out: &mut Text, flags: SummaryFlags) {
    let _ = write!(
        out,
        "linkage: {}, visibility: {}, notEligibleToImport: {}, live: {}, dsoLocal: {}, canAutoHide: {}, importType: {}, noRenameOnPromotion: {}",
        flags.linkage.summary_name(),
        flags.visibility.summary_name(),
        u8::from(flags.not_eligible_to_import),
        u8::from(flags.live),
        u8::from(flags.dso_local),
        u8::from(flags.can_auto_hide),
        flags.import_type.name(),
        u8::from(flags.no_rename_on_promotion),
    );
}

fn metadata_numbering(module: &Module) -> (Vec<MetadataId>, MetadataNumbers) {
    let ordered = module.ordered_metadata();
    let mut ids = FastHashMap::with_capacity_and_hasher(ordered.len(), Default::default());
    for (index, id) in ordered.iter().enumerate() {
        ids.insert(*id, index as u32);
    }
    let numbers = MetadataNumbers {
        numbers: ids,
        constants: RefCell::default(),
    };
    (ordered, numbers)
}

fn print_metadata(
    module: &Module,
    ordered: &[MetadataId],
    ids: &MetadataNumbers,
    has_previous: bool,
    out: &mut Text,
    emit: &mut dyn FnMut(&str) -> std::io::Result<()>,
    chunked: bool,
) -> std::io::Result<()> {
    if module.named_metadata.is_empty() && ordered.is_empty() {
        return Ok(());
    }
    if (has_previous || !out.is_empty()) && !out.ends_with("\n\n") {
        out.push('\n');
    }
    for (index, (name, nodes)) in module.named_metadata.iter().enumerate() {
        if index != 0 {
            flush_full(out, emit, chunked)?;
        }
        write_named_metadata(module, *name, nodes, ids, out);
        out.push('\n');
    }
    if !module.named_metadata.is_empty() && !ordered.is_empty() {
        out.push('\n');
    }
    for (index, id) in ordered.iter().enumerate() {
        if index != 0 {
            flush_full(out, emit, chunked)?;
        }
        let number = ids.get(id).copied().unwrap_or(0);
        out.push('!');
        write_u64(out, u64::from(number));
        out.push_str(" = ");
        write_metadata_inline(module, *id, ids, out);
        out.push('\n');
    }
    Ok(())
}

/// A comdat has a name even if that is a number.
fn quote_comdat_name(name: &str) -> String {
    if !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit()) {
        return format!("\"{name}\"");
    }
    quote_name(name)
}

fn write_named_metadata(
    module: &Module,
    name: Symbol,
    nodes: &[MetadataId],
    ids: &MetadataNumbers,
    out: &mut Text,
) {
    out.push('!');
    write_metadata_identifier(out, module.name(name));
    out.push_str(" = !{");
    for (index, id) in nodes.iter().enumerate() {
        if index != 0 {
            out.push_str(", ");
        }
        match ids.get(id) {
            Some(number) => {
                out.push('!');
                write_u64(out, u64::from(*number));
            }
            None => write_metadata_inline(module, *id, ids, out),
        }
    }
    out.push('}');
}

fn write_metadata_node(module: &Module, id: MetadataId, ids: &MetadataNumbers, out: &mut Text) {
    let Metadata::Node { operands, .. } = module.metadata(id) else {
        write_metadata_inline(module, id, ids, out);
        return;
    };
    out.push_str("!{");
    for (index, operand) in operands.iter().enumerate() {
        if index != 0 {
            out.push_str(", ");
        }
        match operand {
            MetadataOperand::Null => out.push_str("null"),
            MetadataOperand::Node(operand) | MetadataOperand::Inline(operand) => {
                match ids.get(operand) {
                    Some(number) => {
                        out.push('!');
                        write_u64(out, u64::from(*number));
                    }
                    None => write_metadata_inline(module, *operand, ids, out),
                }
            }
        }
    }
    out.push('}');
}

fn debug_field(out: &mut Text, first: &mut bool, name: &str) {
    if !*first {
        out.push_str(", ");
    }
    *first = false;
    out.push_str(name);
    out.push_str(": ");
}

fn debug_value_sep(out: &mut Text, first: &mut bool) {
    if !*first {
        out.push_str(", ");
    }
    *first = false;
}

fn write_debug_ref(
    module: &Module,
    value: Option<MetadataId>,
    ids: &MetadataNumbers,
    out: &mut Text,
) {
    match value {
        None => out.push_str("null"),
        Some(id) => match ids.get(&id) {
            Some(number) => {
                out.push('!');
                write_u64(out, u64::from(*number));
            }
            None => write_metadata_inline(module, id, ids, out),
        },
    }
}

fn write_debug_string(
    module: &Module,
    value: Option<MetadataId>,
    ids: &MetadataNumbers,
    out: &mut Text,
) {
    if let Some(id) = value
        && let Metadata::String(text) = module.metadata(id)
    {
        write_quoted_bytes(out, text);
        return;
    }
    write_debug_ref(module, value, ids, out);
}

fn debug_string_is_empty(module: &Module, id: MetadataId) -> bool {
    matches!(module.metadata(id), Metadata::String(text) if text.is_empty())
}

fn write_debug_required_string(module: &Module, value: Option<MetadataId>, out: &mut Text) {
    if let Some(id) = value
        && let Metadata::String(text) = module.metadata(id)
    {
        write_quoted_bytes(out, text);
        return;
    }
    out.push_str("\"\"");
}

/// The integer of a `ConstantAsMetadata`, sign-extended from its type.
fn debug_constant_int(module: &Module, id: MetadataId) -> Option<i128> {
    let Metadata::Value { ty, value } = module.metadata(id) else {
        return None;
    };
    let Type::Int(width @ 1..=128) = *module.types.get(*ty) else {
        return None;
    };
    let ConstKind::Int(number) = module.constant(*value).kind else {
        return None;
    };
    let shift = 128 - width;
    Some((number << shift) as i128 >> shift)
}

/// `printMetadataOrInt` of an unsigned field: `getZExtValue`.
fn write_debug_int_or_meta(
    module: &Module,
    value: Option<MetadataId>,
    ids: &MetadataNumbers,
    out: &mut Text,
) {
    // The reader keeps a negative constant sign-extended past its width.
    let constant = value.and_then(|id| match *module.metadata(id) {
        Metadata::Value { ty, value } => match (module.types.get(ty), &module.constant(value).kind)
        {
            (Type::Int(width), ConstKind::Int(number)) => {
                let shift = 128u32.checked_sub(*width).filter(|shift| *shift < 128)?;
                u64::try_from((number << shift) >> shift).ok()
            }
            _ => None,
        },
        _ => None,
    });
    match constant {
        Some(number) => write_u64(out, number),
        None => write_debug_ref(module, value, ids, out),
    }
}

fn debug_int_or_meta_is_zero(module: &Module, value: Option<MetadataId>) -> bool {
    value.is_none_or(|id| debug_constant_int(module, id) == Some(0))
}

fn debug_generic_bound_constant(module: &Module, id: MetadataId) -> Option<i64> {
    let Metadata::Debug(node) = module.metadata(id) else {
        return None;
    };
    let DebugKind::Expression { elements } = &node.kind else {
        return None;
    };
    match elements.as_slice() {
        [0x11, value] => Some(*value as i64),
        _ => None,
    }
}

/// `printMetadataOrInt` of a signed field: `getSExtValue`.
fn write_debug_signed_or_meta(
    module: &Module,
    value: Option<MetadataId>,
    ids: &MetadataNumbers,
    out: &mut Text,
) {
    match value.and_then(|id| i64::try_from(debug_constant_int(module, id)?).ok()) {
        Some(number) => write_i128(out, i128::from(number)),
        None => write_debug_ref(module, value, ids, out),
    }
}

fn write_debug_enum(out: &mut Text, value: u64, name: Option<&'static str>) {
    match name {
        Some(name) => out.push_str(name),
        None => write_u64(out, value),
    }
}

fn write_subprogram_flags(out: &mut Text, value: u64) {
    if value == 0 {
        out.push('0');
        return;
    }
    let mut remaining = value;
    let mut first = true;
    for bit in [1u64, 2, 4, 8, 16, 32, 64, 128, 256, 512, 2048] {
        if remaining & bit == 0 {
            continue;
        }
        if let Some(name) = debug::subprogram_flag_name(bit) {
            if !first {
                out.push_str(" | ");
            }
            first = false;
            out.push_str(name);
            remaining &= !bit;
        }
    }
    if remaining != 0 {
        if !first {
            out.push_str(" | ");
        }
        write_u64(out, remaining);
    }
}

fn write_di_flags(out: &mut Text, value: u64) {
    if value == 0 {
        out.push('0');
        return;
    }
    // DINode::splitFlags: the packed fields and the two-bit flag first.
    const REPRESENTATION: u64 = 3 << 16;
    const INDIRECT_VIRTUAL_BASE: u64 = 1 << 2 | 1 << 5;
    let accessibility = value & 3;
    let representation = value & REPRESENTATION;
    let indirect = value & INDIRECT_VIRTUAL_BASE == INDIRECT_VIRTUAL_BASE;
    let mut remaining = value & !(accessibility | representation);
    if indirect {
        remaining &= !INDIRECT_VIRTUAL_BASE;
    }
    let mut first = true;
    let mut separate = |out: &mut Text| {
        if !std::mem::take(&mut first) {
            out.push_str(" | ");
        }
    };
    let packed = [accessibility, representation].map(debug::di_flag_name);
    let indirect = indirect.then_some("DIFlagIndirectVirtualBase");
    for name in packed.into_iter().chain([indirect]).flatten() {
        separate(out);
        out.push_str(name);
    }
    let mut bits = remaining;
    while bits != 0 {
        let bit = bits.isolate_lowest_one();
        bits &= !bit;
        if let Some(name) = debug::di_flag_name(bit) {
            separate(out);
            out.push_str(name);
            remaining &= !bit;
        }
    }
    if remaining != 0 {
        separate(out);
        write_u64(out, remaining);
    }
}

fn write_debug_record(
    module: &Module,
    record: &DebugRecord,
    ids: &MetadataNumbers,
    out: &mut Text,
) {
    out.push_str("#dbg_");
    out.push_str(record.kind.as_str());
    out.push('(');
    if record.kind == DebugRecordKind::Label {
        write_debug_ref(module, record.label, ids, out);
        out.push_str(", ");
        write_debug_ref(module, record.debug_loc, ids, out);
    } else {
        // `printDbgVariableRecord` prints a missing operand as `(null)`.
        let write = |value: Option<MetadataId>, out: &mut Text| match value {
            None => out.push_str("(null)"),
            Some(_) => write_debug_ref(module, value, ids, out),
        };
        write(record.location, out);
        out.push_str(", ");
        write(record.variable, out);
        out.push_str(", ");
        write(record.expression, out);
        out.push_str(", ");
        if record.kind == DebugRecordKind::Assign {
            write(record.assign_id, out);
            out.push_str(", ");
            write(record.address, out);
            out.push_str(", ");
            write(record.address_expression, out);
            out.push_str(", ");
        }
        write(record.debug_loc, out);
    }
    out.push(')');
}

fn write_debug_location(
    module: &Module,
    location: &DebugLocation,
    ids: &MetadataNumbers,
    out: &mut Text,
) {
    out.push_str("!DILocation(line: ");
    write_u64(out, u64::from(location.line));
    if location.column != 0 {
        out.push_str(", column: ");
        write_u64(out, u64::from(location.column));
    }
    out.push_str(", scope: ");
    write_debug_ref(module, location.scope, ids, out);
    if location.inlined_at.is_some() {
        out.push_str(", inlinedAt: ");
        write_debug_ref(module, location.inlined_at, ids, out);
    }
    if location.implicit_code {
        out.push_str(", isImplicitCode: true");
    }
    if location.atom_group != 0 {
        out.push_str(", atomGroup: ");
        write_u64(out, location.atom_group);
    }
    if location.atom_rank != 0 {
        out.push_str(", atomRank: ");
        write_u64(out, u64::from(location.atom_rank));
    }
    out.push(')');
}

fn write_debug_node(module: &Module, node: &DebugNode, ids: &MetadataNumbers, out: &mut Text) {
    out.push('!');
    out.push_str(node.tag());
    out.push('(');
    let mut first = true;
    match &node.kind {
        DebugKind::File {
            filename,
            directory,
            checksum_kind,
            checksum,
            source,
        } => {
            debug_field(out, &mut first, "filename");
            write_debug_required_string(module, *filename, out);
            debug_field(out, &mut first, "directory");
            write_debug_required_string(module, *directory, out);
            if *checksum_kind != 0 && checksum.is_some() {
                debug_field(out, &mut first, "checksumkind");
                write_debug_enum(
                    out,
                    u64::from(*checksum_kind),
                    match *checksum_kind {
                        1 => Some("CSK_MD5"),
                        2 => Some("CSK_SHA1"),
                        3 => Some("CSK_SHA256"),
                        _ => None,
                    },
                );
                debug_field(out, &mut first, "checksum");
                write_debug_string(module, *checksum, ids, out);
            }
            if let Some(source) = source {
                debug_field(out, &mut first, "source");
                write_debug_string(module, Some(*source), ids, out);
            }
        }
        DebugKind::BasicType {
            tag,
            name,
            scope,
            file,
            line,
            size,
            align,
            data_size,
            encoding,
            extra_inhabitants,
            flags,
        } => {
            if *tag != 0x24 {
                debug_field(out, &mut first, "tag");
                write_debug_enum(out, u64::from(*tag), debug::tag_name(u64::from(*tag)));
            }
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if scope.is_some() {
                debug_field(out, &mut first, "scope");
                write_debug_ref(module, *scope, ids, out);
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            if !debug_int_or_meta_is_zero(module, *size) {
                debug_field(out, &mut first, "size");
                write_debug_int_or_meta(module, *size, ids, out);
            }
            if *align != 0 {
                debug_field(out, &mut first, "align");
                write_u64(out, u64::from(*align));
            }
            if *data_size != 0 {
                debug_field(out, &mut first, "dataSize");
                write_u64(out, u64::from(*data_size));
            }
            if *encoding != 0 {
                debug_field(out, &mut first, "encoding");
                write_debug_enum(
                    out,
                    u64::from(*encoding),
                    debug::attribute_encoding_name(u64::from(*encoding)),
                );
            }
            if *extra_inhabitants != 0 {
                debug_field(out, &mut first, "num_extra_inhabitants");
                write_u64(out, u64::from(*extra_inhabitants));
            }
            if *flags != 0 {
                debug_field(out, &mut first, "flags");
                write_di_flags(out, u64::from(*flags));
            }
        }
        DebugKind::StringType {
            tag,
            name,
            string_length,
            string_length_exp,
            string_location_exp,
            size,
            align,
            encoding,
            char_type,
        } => {
            if *tag != 0x12 {
                debug_field(out, &mut first, "tag");
                write_debug_enum(out, u64::from(*tag), debug::tag_name(u64::from(*tag)));
            }
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if string_length.is_some() {
                debug_field(out, &mut first, "stringLength");
                write_debug_ref(module, *string_length, ids, out);
            }
            if string_length_exp.is_some() {
                debug_field(out, &mut first, "stringLengthExpression");
                write_debug_ref(module, *string_length_exp, ids, out);
            }
            if string_location_exp.is_some() {
                debug_field(out, &mut first, "stringLocationExpression");
                write_debug_ref(module, *string_location_exp, ids, out);
            }
            if !debug_int_or_meta_is_zero(module, *size) {
                debug_field(out, &mut first, "size");
                write_debug_int_or_meta(module, *size, ids, out);
            }
            if *align != 0 {
                debug_field(out, &mut first, "align");
                write_u64(out, u64::from(*align));
            }
            if *encoding != 0 {
                debug_field(out, &mut first, "encoding");
                write_debug_enum(
                    out,
                    u64::from(*encoding),
                    debug::attribute_encoding_name(u64::from(*encoding)),
                );
            }
            if char_type.is_some() {
                debug_field(out, &mut first, "charType");
                write_debug_ref(module, *char_type, ids, out);
            }
        }
        DebugKind::Macro {
            macinfo,
            line,
            name,
            value,
        } => {
            debug_field(out, &mut first, "type");
            write_debug_enum(
                out,
                u64::from(*macinfo),
                debug::macinfo_name(u64::from(*macinfo)),
            );
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            debug_field(out, &mut first, "name");
            write_debug_string(module, *name, ids, out);
            if value.is_some() {
                debug_field(out, &mut first, "value");
                write_debug_string(module, *value, ids, out);
            }
        }
        DebugKind::MacroFile {
            line, file, nodes, ..
        } => {
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            debug_field(out, &mut first, "file");
            write_debug_ref(module, *file, ids, out);
            if nodes.is_some() {
                debug_field(out, &mut first, "nodes");
                write_debug_ref(module, *nodes, ids, out);
            }
        }
        DebugKind::TemplateTypeParameter {
            name,
            ty,
            defaulted,
        } => {
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            debug_field(out, &mut first, "type");
            write_debug_ref(module, *ty, ids, out);
            if *defaulted {
                debug_field(out, &mut first, "defaulted");
                out.push_str("true");
            }
        }
        DebugKind::TemplateValueParameter {
            tag,
            name,
            ty,
            defaulted,
            value,
        } => {
            if *tag != 0x30 {
                debug_field(out, &mut first, "tag");
                write_debug_enum(out, u64::from(*tag), debug::tag_name(u64::from(*tag)));
            }
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if ty.is_some() {
                debug_field(out, &mut first, "type");
                write_debug_ref(module, *ty, ids, out);
            }
            if *defaulted {
                debug_field(out, &mut first, "defaulted");
                out.push_str("true");
            }
            debug_field(out, &mut first, "value");
            write_debug_ref(module, *value, ids, out);
        }
        DebugKind::Namespace {
            scope,
            name,
            export_symbols,
        } => {
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            if *export_symbols {
                debug_field(out, &mut first, "exportSymbols");
                out.push_str("true");
            }
        }
        DebugKind::ImportedEntity {
            tag,
            name,
            scope,
            entity,
            file,
            line,
            elements,
        } => {
            if *tag != 0 {
                debug_field(out, &mut first, "tag");
                write_debug_enum(out, u64::from(*tag), debug::tag_name(u64::from(*tag)));
            }
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            if entity.is_some() {
                debug_field(out, &mut first, "entity");
                write_debug_ref(module, *entity, ids, out);
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            if elements.is_some() {
                debug_field(out, &mut first, "elements");
                write_debug_ref(module, *elements, ids, out);
            }
        }
        DebugKind::GlobalVariable {
            name,
            linkage_name,
            scope,
            file,
            line,
            ty,
            is_local,
            is_definition,
            declaration,
            template_params,
            align,
            annotations,
        } => {
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if linkage_name.is_some() {
                debug_field(out, &mut first, "linkageName");
                write_debug_string(module, *linkage_name, ids, out);
            }
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            if ty.is_some() {
                debug_field(out, &mut first, "type");
                write_debug_ref(module, *ty, ids, out);
            }
            debug_field(out, &mut first, "isLocal");
            out.push_str(if *is_local { "true" } else { "false" });
            debug_field(out, &mut first, "isDefinition");
            out.push_str(if *is_definition { "true" } else { "false" });
            if declaration.is_some() {
                debug_field(out, &mut first, "declaration");
                write_debug_ref(module, *declaration, ids, out);
            }
            if template_params.is_some() {
                debug_field(out, &mut first, "templateParams");
                write_debug_ref(module, *template_params, ids, out);
            }
            if *align != 0 {
                debug_field(out, &mut first, "align");
                write_u64(out, u64::from(*align));
            }
            if annotations.is_some() {
                debug_field(out, &mut first, "annotations");
                write_debug_ref(module, *annotations, ids, out);
            }
        }
        DebugKind::GlobalVariableExpression {
            variable,
            expression,
        } => {
            debug_field(out, &mut first, "var");
            write_debug_ref(module, *variable, ids, out);
            debug_field(out, &mut first, "expr");
            write_debug_ref(module, *expression, ids, out);
        }
        DebugKind::DerivedType {
            tag,
            name,
            scope,
            file,
            line,
            base_type,
            size,
            align,
            offset,
            flags,
            extra_data,
            address_space,
            annotations,
            ptr_auth,
        } => {
            if *tag != 0 {
                debug_field(out, &mut first, "tag");
                write_debug_enum(out, u64::from(*tag), debug::tag_name(u64::from(*tag)));
            }
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if scope.is_some() {
                debug_field(out, &mut first, "scope");
                write_debug_ref(module, *scope, ids, out);
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            debug_field(out, &mut first, "baseType");
            write_debug_ref(module, *base_type, ids, out);
            if !debug_int_or_meta_is_zero(module, *size) {
                debug_field(out, &mut first, "size");
                write_debug_int_or_meta(module, *size, ids, out);
            }
            if *align != 0 {
                debug_field(out, &mut first, "align");
                write_u64(out, u64::from(*align));
            }
            if !debug_int_or_meta_is_zero(module, *offset) {
                debug_field(out, &mut first, "offset");
                write_debug_int_or_meta(module, *offset, ids, out);
            }
            if *flags != 0 {
                debug_field(out, &mut first, "flags");
                write_di_flags(out, u64::from(*flags));
            }
            if extra_data.is_some() {
                debug_field(out, &mut first, "extraData");
                write_debug_ref(module, *extra_data, ids, out);
            }
            if let Some(space) = address_space {
                debug_field(out, &mut first, "dwarfAddressSpace");
                write_u64(out, u64::from(*space));
            }
            if annotations.is_some() {
                debug_field(out, &mut first, "annotations");
                write_debug_ref(module, *annotations, ids, out);
            }
            if *ptr_auth != 0 {
                debug_field(out, &mut first, "ptrAuthKey");
                write_u64(out, *ptr_auth & 0xf);
                debug_field(out, &mut first, "ptrAuthIsAddressDiscriminated");
                out.push_str(if *ptr_auth & (1 << 4) != 0 {
                    "true"
                } else {
                    "false"
                });
                let discriminator = (*ptr_auth >> 5) & 0xffff;
                if discriminator != 0 {
                    debug_field(out, &mut first, "ptrAuthExtraDiscriminator");
                    write_u64(out, discriminator);
                }
                debug_field(out, &mut first, "ptrAuthIsaPointer");
                out.push_str(if *ptr_auth & (1 << 21) != 0 {
                    "true"
                } else {
                    "false"
                });
                debug_field(out, &mut first, "ptrAuthAuthenticatesNullValues");
                out.push_str(if *ptr_auth & (1 << 22) != 0 {
                    "true"
                } else {
                    "false"
                });
            }
        }
        DebugKind::Enumerator {
            value,
            value_high,
            is_unsigned,
            name,
            ..
        } => {
            debug_field(out, &mut first, "name");
            match name {
                Some(name) => write_debug_string(module, Some(*name), ids, out),
                None => out.push_str("\"\""),
            }
            debug_field(out, &mut first, "value");
            out.push_str(&debug::format_decimal_wide(
                *value,
                *value_high,
                !*is_unsigned,
            ));
            if *is_unsigned {
                debug_field(out, &mut first, "isUnsigned");
                out.push_str("true");
            }
        }
        DebugKind::Subrange {
            count,
            lower_bound,
            upper_bound,
            stride,
        } => {
            if count.is_some() {
                debug_field(out, &mut first, "count");
                write_debug_signed_or_meta(module, *count, ids, out);
            }
            if lower_bound.is_some() {
                debug_field(out, &mut first, "lowerBound");
                write_debug_signed_or_meta(module, *lower_bound, ids, out);
            }
            if upper_bound.is_some() {
                debug_field(out, &mut first, "upperBound");
                write_debug_signed_or_meta(module, *upper_bound, ids, out);
            }
            if stride.is_some() {
                debug_field(out, &mut first, "stride");
                write_debug_signed_or_meta(module, *stride, ids, out);
            }
        }
        DebugKind::GenericSubrange {
            count,
            lower_bound,
            upper_bound,
            stride,
        } => {
            for (name, bound) in [
                ("count", count),
                ("lowerBound", lower_bound),
                ("upperBound", upper_bound),
                ("stride", stride),
            ] {
                let Some(bound) = bound else { continue };
                debug_field(out, &mut first, name);
                if let Some(value) = debug_generic_bound_constant(module, *bound) {
                    let _ = write!(out, "{value}");
                } else {
                    write_debug_ref(module, Some(*bound), ids, out);
                }
            }
        }
        DebugKind::CompositeType {
            tag,
            name,
            scope,
            file,
            line,
            base_type,
            size,
            align,
            offset,
            flags,
            elements,
            runtime_lang,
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
            num_extra_inhabitants,
            enum_kind,
            bit_stride,
        } => {
            if *tag != 0 {
                debug_field(out, &mut first, "tag");
                write_debug_enum(out, u64::from(*tag), debug::tag_name(u64::from(*tag)));
            }
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if scope.is_some() {
                debug_field(out, &mut first, "scope");
                write_debug_ref(module, *scope, ids, out);
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            if base_type.is_some() {
                debug_field(out, &mut first, "baseType");
                write_debug_ref(module, *base_type, ids, out);
            }
            if !debug_int_or_meta_is_zero(module, *size) {
                debug_field(out, &mut first, "size");
                write_debug_int_or_meta(module, *size, ids, out);
            }
            if *align != 0 {
                debug_field(out, &mut first, "align");
                write_u64(out, u64::from(*align));
            }
            if !debug_int_or_meta_is_zero(module, *offset) {
                debug_field(out, &mut first, "offset");
                write_debug_int_or_meta(module, *offset, ids, out);
            }
            if *num_extra_inhabitants != 0 {
                debug_field(out, &mut first, "num_extra_inhabitants");
                write_u64(out, u64::from(*num_extra_inhabitants));
            }
            if *flags != 0 {
                debug_field(out, &mut first, "flags");
                write_di_flags(out, u64::from(*flags));
            }
            if elements.is_some() {
                debug_field(out, &mut first, "elements");
                write_debug_ref(module, *elements, ids, out);
            }
            if *runtime_lang != 0 {
                debug_field(out, &mut first, "runtimeLang");
                write_debug_enum(
                    out,
                    u64::from(*runtime_lang),
                    debug::language_name(u64::from(*runtime_lang)),
                );
            }
            if vtable_holder.is_some() {
                debug_field(out, &mut first, "vtableHolder");
                write_debug_ref(module, *vtable_holder, ids, out);
            }
            if template_params.is_some() {
                debug_field(out, &mut first, "templateParams");
                write_debug_ref(module, *template_params, ids, out);
            }
            if identifier.is_some() {
                debug_field(out, &mut first, "identifier");
                write_debug_string(module, *identifier, ids, out);
            }
            if discriminator.is_some() {
                debug_field(out, &mut first, "discriminator");
                write_debug_ref(module, *discriminator, ids, out);
            }
            if data_location.is_some() {
                debug_field(out, &mut first, "dataLocation");
                write_debug_ref(module, *data_location, ids, out);
            }
            if associated.is_some() {
                debug_field(out, &mut first, "associated");
                write_debug_ref(module, *associated, ids, out);
            }
            if allocated.is_some() {
                debug_field(out, &mut first, "allocated");
                write_debug_ref(module, *allocated, ids, out);
            }
            if rank.is_some() {
                debug_field(out, &mut first, "rank");
                write_debug_signed_or_meta(module, *rank, ids, out);
            }
            if annotations.is_some() {
                debug_field(out, &mut first, "annotations");
                write_debug_ref(module, *annotations, ids, out);
            }
            if specification.is_some() {
                debug_field(out, &mut first, "specification");
                write_debug_ref(module, *specification, ids, out);
            }
            if let Some(enum_kind) = *enum_kind {
                debug_field(out, &mut first, "enumKind");
                write_debug_enum(
                    out,
                    u64::from(enum_kind),
                    debug::enum_kind_name(u64::from(enum_kind)),
                );
            }
            if bit_stride.is_some() {
                debug_field(out, &mut first, "bitStride");
                write_debug_ref(module, *bit_stride, ids, out);
            }
        }
        DebugKind::SubroutineType { flags, cc, types } => {
            if *flags != 0 {
                debug_field(out, &mut first, "flags");
                write_di_flags(out, u64::from(*flags));
            }
            if *cc != 0 {
                debug_field(out, &mut first, "cc");
                write_debug_enum(
                    out,
                    u64::from(*cc),
                    debug::calling_convention_name(u64::from(*cc)),
                );
            }
            debug_field(out, &mut first, "types");
            write_debug_ref(module, *types, ids, out);
        }
        DebugKind::CompileUnit {
            language,
            file,
            producer,
            is_optimized,
            flags,
            runtime_version,
            split_debug_filename,
            emission_kind,
            enums,
            retained_types,
            globals,
            imports,
            macros,
            dwo_id,
            split_debug_inlining,
            debug_info_for_profiling,
            name_table_kind,
            ranges_base_address,
            sysroot,
            sdk,
            source_language_version,
            dialect,
        } => {
            if *language & (1u64 << 63) != 0 {
                debug_field(out, &mut first, "sourceLanguageName");
                write_debug_enum(
                    out,
                    *language & !(1u64 << 63),
                    debug::language_name_name(*language & !(1u64 << 63)),
                );
            } else {
                debug_field(out, &mut first, "language");
                write_debug_enum(out, *language, debug::language_name(*language));
            }
            if *source_language_version != 0 {
                debug_field(out, &mut first, "sourceLanguageVersion");
                write_u64(out, u64::from(*source_language_version));
            }
            debug_field(out, &mut first, "file");
            write_debug_ref(module, *file, ids, out);
            if producer.is_some_and(|id| !debug_string_is_empty(module, id)) {
                debug_field(out, &mut first, "producer");
                write_debug_string(module, *producer, ids, out);
            }
            debug_field(out, &mut first, "isOptimized");
            out.push_str(if *is_optimized { "true" } else { "false" });
            if flags.is_some_and(|id| !debug_string_is_empty(module, id)) {
                debug_field(out, &mut first, "flags");
                write_debug_string(module, *flags, ids, out);
            }
            debug_field(out, &mut first, "runtimeVersion");
            write_u64(out, u64::from(*runtime_version));
            if split_debug_filename.is_some_and(|id| !debug_string_is_empty(module, id)) {
                debug_field(out, &mut first, "splitDebugFilename");
                write_debug_string(module, *split_debug_filename, ids, out);
            }
            debug_field(out, &mut first, "emissionKind");
            write_debug_enum(
                out,
                u64::from(*emission_kind),
                debug::emission_kind_name(u64::from(*emission_kind)),
            );
            for (name, value) in [
                ("enums", enums),
                ("retainedTypes", retained_types),
                ("globals", globals),
                ("imports", imports),
                ("macros", macros),
            ] {
                if value.is_some() {
                    debug_field(out, &mut first, name);
                    write_debug_ref(module, *value, ids, out);
                }
            }
            if *dwo_id != 0 {
                debug_field(out, &mut first, "dwoId");
                write_u64(out, *dwo_id);
            }
            if !*split_debug_inlining {
                debug_field(out, &mut first, "splitDebugInlining");
                out.push_str("false");
            }
            if *debug_info_for_profiling {
                debug_field(out, &mut first, "debugInfoForProfiling");
                out.push_str("true");
            }
            if *name_table_kind != 0 {
                debug_field(out, &mut first, "nameTableKind");
                write_debug_enum(
                    out,
                    u64::from(*name_table_kind),
                    debug::name_table_kind_name(u64::from(*name_table_kind)),
                );
            }
            if *ranges_base_address {
                debug_field(out, &mut first, "rangesBaseAddress");
                out.push_str("true");
            }
            if sysroot.is_some() {
                debug_field(out, &mut first, "sysroot");
                write_debug_string(module, *sysroot, ids, out);
            }
            if sdk.is_some() {
                debug_field(out, &mut first, "sdk");
                write_debug_string(module, *sdk, ids, out);
            }
            if *dialect != 0 {
                debug_field(out, &mut first, "dialect");
                write_debug_enum(
                    out,
                    u64::from(*dialect),
                    debug::language_dialect_name(u64::from(*dialect)),
                );
            }
        }
        DebugKind::Subprogram {
            scope,
            name,
            linkage_name,
            file,
            line,
            ty,
            scope_line,
            containing_type,
            virtual_index,
            this_adjustment,
            flags,
            sp_flags,
            unit,
            template_params,
            declaration,
            retained_nodes,
            thrown_types,
            annotations,
            target_func_name,
            key_instructions,
        } => {
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if linkage_name.is_some() {
                debug_field(out, &mut first, "linkageName");
                write_debug_string(module, *linkage_name, ids, out);
            }
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            if ty.is_some() {
                debug_field(out, &mut first, "type");
                write_debug_ref(module, *ty, ids, out);
            }
            if *scope_line != 0 {
                debug_field(out, &mut first, "scopeLine");
                write_u64(out, u64::from(*scope_line));
            }
            if containing_type.is_some() {
                debug_field(out, &mut first, "containingType");
                write_debug_ref(module, *containing_type, ids, out);
            }
            if *virtual_index != 0 || *sp_flags & 3 != 0 {
                debug_field(out, &mut first, "virtualIndex");
                write_u64(out, u64::from(*virtual_index));
            }
            if *this_adjustment != 0 {
                debug_field(out, &mut first, "thisAdjustment");
                write_i128(out, i128::from(*this_adjustment));
            }
            if *flags != 0 {
                debug_field(out, &mut first, "flags");
                write_di_flags(out, u64::from(*flags));
            }
            debug_field(out, &mut first, "spFlags");
            write_subprogram_flags(out, u64::from(*sp_flags));
            if unit.is_some() {
                debug_field(out, &mut first, "unit");
                write_debug_ref(module, *unit, ids, out);
            }
            for (name, value) in [
                ("templateParams", template_params),
                ("declaration", declaration),
                ("retainedNodes", retained_nodes),
                ("thrownTypes", thrown_types),
                ("annotations", annotations),
            ] {
                if value.is_some() {
                    debug_field(out, &mut first, name);
                    write_debug_ref(module, *value, ids, out);
                }
            }
            if target_func_name.is_some() {
                debug_field(out, &mut first, "targetFuncName");
                write_debug_string(module, *target_func_name, ids, out);
            }
            if *key_instructions {
                debug_field(out, &mut first, "keyInstructions");
                out.push_str("true");
            }
        }
        DebugKind::LocalVariable {
            scope,
            name,
            file,
            line,
            ty,
            arg,
            flags,
            align,
            annotations,
        } => {
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if *arg != 0 {
                debug_field(out, &mut first, "arg");
                write_u64(out, u64::from(*arg));
            }
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            if ty.is_some() {
                debug_field(out, &mut first, "type");
                write_debug_ref(module, *ty, ids, out);
            }
            if *flags != 0 {
                debug_field(out, &mut first, "flags");
                write_di_flags(out, u64::from(*flags));
            }
            if *align != 0 {
                debug_field(out, &mut first, "align");
                write_u64(out, u64::from(*align));
            }
            if annotations.is_some() {
                debug_field(out, &mut first, "annotations");
                write_debug_ref(module, *annotations, ids, out);
            }
        }
        DebugKind::LexicalBlock {
            scope,
            file,
            line,
            column,
        } => {
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            if *column != 0 {
                debug_field(out, &mut first, "column");
                write_u64(out, u64::from(*column));
            }
        }
        DebugKind::LexicalBlockFile {
            scope,
            file,
            discriminator,
        } => {
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            debug_field(out, &mut first, "discriminator");
            write_u64(out, u64::from(*discriminator));
        }
        DebugKind::Expression { elements } => {
            // `writeDIExpression` names the operations of a valid
            // expression only; an invalid one prints as plain numbers.
            let valid = crate::verify::valid_di_expression(elements);
            if !valid {
                for element in elements {
                    debug_value_sep(out, &mut first);
                    write_u64(out, *element);
                }
            }
            let mut index = if valid { 0 } else { elements.len() };
            while index < elements.len() {
                let op = elements[index];
                debug_value_sep(out, &mut first);
                write_debug_enum(out, op, debug::expression_op_name(op));
                index += 1;
                let operands = debug::expression_op_size(op).saturating_sub(1);
                for operand_index in 0..operands {
                    let Some(value) = elements.get(index) else {
                        break;
                    };
                    debug_value_sep(out, &mut first);
                    if op == 0x1001 && operand_index == 1 {
                        write_debug_enum(out, *value, debug::attribute_encoding_name(*value));
                    } else {
                        write_u64(out, *value);
                    }
                    index += 1;
                }
            }
        }
        DebugKind::ArgList { values } => {
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                write_debug_ref(module, Some(*value), ids, out);
            }
        }
        DebugKind::Label {
            scope,
            name,
            file,
            line,
            column,
            is_artificial,
            coro_suspend_idx,
        } => {
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            // The parser requires the name. C++ skips an empty one and then
            // cannot read its own output (divergence D-0015).
            debug_field(out, &mut first, "name");
            if name.is_some() {
                write_debug_string(module, *name, ids, out);
            } else {
                out.push_str("\"\"");
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            debug_field(out, &mut first, "line");
            write_u64(out, u64::from(*line));
            if *column != 0 {
                debug_field(out, &mut first, "column");
                write_u64(out, u64::from(*column));
            }
            if *is_artificial {
                debug_field(out, &mut first, "isArtificial");
                out.push_str("true");
            }
            if let Some(index) = coro_suspend_idx {
                debug_field(out, &mut first, "coroSuspendIdx");
                write_u64(out, u64::from(*index));
            }
        }
        DebugKind::CommonBlock {
            scope,
            declaration,
            name,
            file,
            line,
        } => {
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            debug_field(out, &mut first, "declaration");
            write_debug_ref(module, *declaration, ids, out);
            if !name.is_none_or(|name| debug_string_is_empty(module, name)) {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
        }
        DebugKind::Module {
            file,
            scope,
            name,
            config_macros,
            include_path,
            apinotes,
            line,
            is_decl,
        } => {
            debug_field(out, &mut first, "scope");
            write_debug_ref(module, *scope, ids, out);
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if config_macros.is_some() {
                debug_field(out, &mut first, "configMacros");
                write_debug_string(module, *config_macros, ids, out);
            }
            if include_path.is_some() {
                debug_field(out, &mut first, "includePath");
                write_debug_string(module, *include_path, ids, out);
            }
            if apinotes.is_some() {
                debug_field(out, &mut first, "apinotes");
                write_debug_string(module, *apinotes, ids, out);
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            if *is_decl {
                debug_field(out, &mut first, "isDecl");
                out.push_str("true");
            }
        }
        DebugKind::ObjCProperty {
            name,
            file,
            line,
            setter,
            getter,
            attributes,
            ty,
        } => {
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                write_u64(out, u64::from(*line));
            }
            if setter.is_some() {
                debug_field(out, &mut first, "setter");
                write_debug_string(module, *setter, ids, out);
            }
            if getter.is_some() {
                debug_field(out, &mut first, "getter");
                write_debug_string(module, *getter, ids, out);
            }
            if *attributes != 0 {
                debug_field(out, &mut first, "attributes");
                write_u64(out, u64::from(*attributes));
            }
            if ty.is_some() {
                debug_field(out, &mut first, "type");
                write_debug_ref(module, *ty, ids, out);
            }
        }
        DebugKind::Generic {
            tag,
            header,
            operands,
        } => {
            debug_field(out, &mut first, "tag");
            write_debug_enum(out, u64::from(*tag), debug::tag_name(u64::from(*tag)));
            if header.is_some() {
                debug_field(out, &mut first, "header");
                write_debug_string(module, *header, ids, out);
            }
            if !operands.is_empty() {
                debug_field(out, &mut first, "operands");
                out.push('{');
                for (index, operand) in operands.iter().enumerate() {
                    if index != 0 {
                        out.push_str(", ");
                    }
                    write_debug_ref(module, *operand, ids, out);
                }
                out.push('}');
            }
        }
        DebugKind::FixedPointType {
            tag,
            name,
            scope,
            file,
            line,
            size,
            align,
            encoding,
            flags,
            kind,
            factor,
            ratio,
        } => {
            if *tag != 0x24 {
                debug_field(out, &mut first, "tag");
                write_debug_enum(out, u64::from(*tag), debug::tag_name(u64::from(*tag)));
            }
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if scope.is_some() {
                debug_field(out, &mut first, "scope");
                write_debug_ref(module, *scope, ids, out);
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                let _ = write!(out, "{line}");
            }
            if !debug_int_or_meta_is_zero(module, *size) {
                debug_field(out, &mut first, "size");
                write_debug_int_or_meta(module, *size, ids, out);
            }
            if *align != 0 {
                debug_field(out, &mut first, "align");
                let _ = write!(out, "{align}");
            }
            if *encoding != 0 {
                debug_field(out, &mut first, "encoding");
                write_debug_enum(
                    out,
                    u64::from(*encoding),
                    debug::attribute_encoding_name(u64::from(*encoding)),
                );
            }
            if *flags != 0 {
                debug_field(out, &mut first, "flags");
                write_di_flags(out, u64::from(*flags));
            }
            debug_field(out, &mut first, "kind");
            write_debug_enum(out, u64::from(*kind), debug::fixed_point_kind_name(*kind));
            if *kind == 2 {
                for (field, value) in ["numerator", "denominator"].into_iter().zip(ratio.iter()) {
                    debug_field(out, &mut first, field);
                    let _ = match value.signed() {
                        Some(value) if *encoding == debug::DW_ATE_SIGNED_FIXED => {
                            write!(out, "{value}")
                        }
                        _ => write!(out, "{}", value.value()),
                    };
                }
            } else if *factor != 0 {
                debug_field(out, &mut first, "factor");
                let _ = write!(out, "{}", *factor as i64);
            }
        }
        DebugKind::SubrangeType {
            name,
            scope,
            file,
            line,
            size,
            align,
            flags,
            base_type,
            lower_bound,
            upper_bound,
            stride,
            bias,
        } => {
            if name.is_some() {
                debug_field(out, &mut first, "name");
                write_debug_string(module, *name, ids, out);
            }
            if scope.is_some() {
                debug_field(out, &mut first, "scope");
                write_debug_ref(module, *scope, ids, out);
            }
            if file.is_some() {
                debug_field(out, &mut first, "file");
                write_debug_ref(module, *file, ids, out);
            }
            if *line != 0 {
                debug_field(out, &mut first, "line");
                let _ = write!(out, "{line}");
            }
            if !debug_int_or_meta_is_zero(module, *size) {
                debug_field(out, &mut first, "size");
                write_debug_int_or_meta(module, *size, ids, out);
            }
            if *align != 0 {
                debug_field(out, &mut first, "align");
                let _ = write!(out, "{align}");
            }
            if *flags != 0 {
                debug_field(out, &mut first, "flags");
                write_di_flags(out, u64::from(*flags));
            }
            debug_field(out, &mut first, "baseType");
            write_debug_ref(module, *base_type, ids, out);
            for (name, value) in [
                ("lowerBound", lower_bound),
                ("upperBound", upper_bound),
                ("stride", stride),
                ("bias", bias),
            ] {
                if value.is_some() {
                    debug_field(out, &mut first, name);
                    write_debug_ref(module, *value, ids, out);
                }
            }
        }
        DebugKind::AssignId => {}
    }
    out.push(')');
}

fn write_metadata_inline(module: &Module, id: MetadataId, ids: &MetadataNumbers, out: &mut Text) {
    if out.is_full() {
        return;
    }
    match module.metadata(id) {
        Metadata::String(text) => {
            out.push('!');
            write_quoted_bytes(out, text);
        }
        Metadata::Value { ty, value } => {
            write_type(out, &module.types, *ty);
            out.push(' ');
            write_constant_iter(module, *value, out, &mut ids.constants.borrow_mut());
        }
        Metadata::LocalValue {
            function,
            ty,
            local,
        } => {
            write_metadata_local_value(module, *function, *ty, *local, out);
        }
        Metadata::Node { distinct, .. } => {
            if *distinct {
                out.push_str("distinct ");
            }
            write_metadata_node(module, id, ids, out);
        }
        Metadata::Debug(node) => {
            if node.distinct {
                out.push_str("distinct ");
            }
            write_debug_node(module, node, ids, out);
        }
        Metadata::Location { distinct, location } => {
            if *distinct {
                out.push_str("distinct ");
            }
            write_debug_location(module, location, ids, out);
        }
        Metadata::Placeholder => out.push_str("null"),
    }
}

fn write_metadata_local_value(
    module: &Module,
    function: FuncId,
    ty: TypeId,
    local: LocalId,
    out: &mut Text,
) {
    write_type(out, &module.types, ty);
    out.push(' ');
    out.push('%');
    write_local_name(out, module, &module.functions[function], local);
}

fn group_body_text(text: &str) -> String {
    group_body_and_comment(text).0
}

fn group_body_and_comment(text: &str) -> (String, Option<String>) {
    if !text.contains("align(") && !text.contains("alignstack(") && !text.contains("=\"\"") {
        let attrs = crate::parser::split_attribute_body(text);
        let mut previous_rank = None;
        let mut previous_string = None;
        let mut seen_string = false;
        let canonical = attrs.iter().all(|attr| {
            if attr.starts_with('"') {
                if previous_string.is_some_and(|previous| !in_string_order(previous, attr)) {
                    return false;
                }
                previous_string = Some(*attr);
                seen_string = true;
                return true;
            }
            if seen_string {
                return false;
            }
            let rank = attribute_rank(attr);
            if previous_rank.is_some_and(|previous| previous > rank) {
                return false;
            }
            previous_rank = Some(rank);
            true
        });
        if canonical {
            return body_and_comment_from_attrs(&attrs);
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut quoted = false;
    let mut escaped = false;
    while index < text.len() {
        let ch = text[index..].chars().next().expect("char boundary");
        if quoted {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            index += ch.len_utf8();
            continue;
        }
        if ch == '"' {
            quoted = true;
            out.push(ch);
            index += 1;
            continue;
        }
        let at_boundary = text[..index]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        let rest = &text[index..];
        if at_boundary
            && rest.starts_with('"')
            && let Some(close) = rest[1..].find('"')
        {
            let end = close + 2;
            if rest[end..].starts_with("=\"\"") {
                out.push_str(&rest[..end]);
                index += end + 3;
                continue;
            }
        }
        let normalized = at_boundary
            .then(|| {
                ["alignstack", "align"].into_iter().find_map(|name| {
                    let value = rest
                        .strip_prefix(name)?
                        .strip_prefix('(')?
                        .split_once(')')?
                        .0;
                    Some((name, value))
                })
            })
            .flatten();
        if let Some((name, value)) = normalized {
            out.push_str(name);
            out.push('=');
            out.push_str(value);
            index += name.len() + 1 + value.len() + 1;
            continue;
        }
        out.push(ch);
        index += ch.len_utf8();
    }
    let attrs = crate::parser::split_attribute_body(&out);
    let mut enums = Vec::with_capacity(attrs.len());
    let mut strings = Vec::new();
    for attr in attrs {
        if attr.starts_with('"') {
            strings.push(attr.strip_suffix("=\"\"").unwrap_or(attr));
        } else {
            enums.push(attr);
        }
    }
    enums.sort_by_key(attribute_rank_key);
    strings.sort_by(|a, b| crate::attrs::compare_string_attributes(a, b));
    enums.extend(strings);
    body_and_comment_from_attrs(&enums)
}

fn body_and_comment_from_attrs(attrs: &[&str]) -> (String, Option<String>) {
    let capacity = attrs.iter().map(|attr| attr.len() + 1).sum();
    let mut body = String::with_capacity(capacity);
    let mut comment = String::new();
    for attr in attrs {
        if !body.is_empty() {
            body.push(' ');
        }
        body.push_str(attr);
        if attr.starts_with('"') {
            continue;
        }
        if !comment.is_empty() {
            comment.push(' ');
        }
        match attr.strip_prefix("alignstack=") {
            Some(value) => {
                comment.push_str("alignstack(");
                comment.push_str(value);
                comment.push(')');
            }
            None => comment.push_str(attr),
        }
    }
    (body, (!comment.is_empty()).then_some(comment))
}

fn group_body_and_comment_cached(
    text: &str,
    attrs: Option<&[crate::Attribute]>,
) -> (String, Option<String>) {
    let Some(attrs) = attrs else {
        return group_body_and_comment(text);
    };
    if text.contains("align ") && attrs.iter().any(|attr| attr.0.starts_with("align ")) {
        // `Attribute::getAsString` with InAttrGrp. A group's text has no
        // space inside an attribute.
        let attrs: Vec<String> = attrs
            .iter()
            .map(|attr| crate::parser::normalize_group_attribute(attr.clone()).0)
            .collect();
        return group_body_and_comment(&attrs.join(" "));
    }
    if text.contains("align(") || text.contains("alignstack(") || text.contains("=\"\"") {
        return group_body_and_comment(text);
    }
    if attributes_are_canonical(attrs) {
        return body_and_comment_from_attribute_slice(attrs);
    }
    sorted_attribute_text_and_comment(attrs)
}

/// Whether the string attribute `next` may follow `previous` in a set.
fn in_string_order(previous: &str, next: &str) -> bool {
    crate::attrs::compare_string_attributes(previous, next).is_le()
}

fn attributes_are_canonical(attrs: &[crate::Attribute]) -> bool {
    match attrs {
        [] | [_] => return true,
        [first, second] if !first.0.starts_with('"') && second.0.starts_with('"') => {
            return true;
        }
        _ => {}
    }
    let mut previous_rank = None;
    let mut previous_string = None;
    let mut seen_string = false;
    for attr in attrs {
        let text = attr.0.as_str();
        if text.starts_with('"') {
            if previous_string.is_some_and(|previous| !in_string_order(previous, text)) {
                return false;
            }
            previous_string = Some(text);
            seen_string = true;
            continue;
        }
        if seen_string {
            return false;
        }
        let rank = attribute_rank(text);
        if previous_rank.is_some_and(|previous| previous > rank) {
            return false;
        }
        previous_rank = Some(rank);
    }
    true
}

fn body_and_comment_from_attribute_slice(attrs: &[crate::Attribute]) -> (String, Option<String>) {
    let capacity = attrs.iter().map(|attr| attr.0.len() + 1).sum();
    let mut body = String::with_capacity(capacity);
    let mut comment = String::new();
    for attr in attrs {
        if !body.is_empty() {
            body.push(' ');
        }
        body.push_str(&attr.0);
        if attr.0.starts_with('"') {
            continue;
        }
        if !comment.is_empty() {
            comment.push(' ');
        }
        match attr.0.strip_prefix("alignstack=") {
            Some(value) => {
                comment.push_str("alignstack(");
                comment.push_str(value);
                comment.push(')');
            }
            None => comment.push_str(&attr.0),
        }
    }
    (body, (!comment.is_empty()).then_some(comment))
}

/// Writes attribute text, with the spelling of each type that an attribute
/// holds a key for.
#[inline]
fn write_attributes(out: &mut Text, module: &Module, text: &str) {
    if out.is_full() {
        return;
    }
    if module.has_attribute_type_keys {
        write_attributes_with_type_keys(out, module, text);
    } else {
        out.push_str(text);
    }
}

/// [`write_attributes`] for one attribute in a message.
pub(crate) fn printed_attribute(module: &Module, text: &str) -> String {
    let mut out = Text::of_messages();
    write_attributes(&mut out, module, text);
    out.text
}

#[cold]
fn write_attributes_with_type_keys(out: &mut Text, module: &Module, text: &str) {
    for (index, attr) in crate::parser::split_attribute_body(text)
        .into_iter()
        .enumerate()
    {
        if index > 0 {
            out.push(' ');
        }
        match module.attribute_type_key(attr) {
            Some((name, ty)) => {
                out.push_str(name);
                out.push('(');
                write_type(out, &module.types, ty);
                out.push(')');
            }
            None => out.push_str(attr),
        }
    }
}

fn sorted_attribute_text(attrs: &[crate::Attribute]) -> String {
    sorted_attribute_text_and_comment(attrs).0
}

fn sorted_attribute_text_and_comment(attrs: &[crate::Attribute]) -> (String, Option<String>) {
    let mut enums: Vec<&str> = Vec::with_capacity(attrs.len());
    let mut strings: Vec<&str> = Vec::new();
    for attr in attrs {
        if attr.0.starts_with('"') {
            strings.push(&attr.0);
        } else {
            enums.push(&attr.0);
        }
    }
    enums.sort_by_key(attribute_rank_key);
    strings.sort_by(|a, b| crate::attrs::compare_string_attributes(a, b));
    enums.extend(strings);
    body_and_comment_from_attrs(&enums)
}

/// `attribute_rank` as a sort key. Both attribute sorts pass this one
/// function, so the stable sort is compiled once, not once per closure.
fn attribute_rank_key(attr: &&str) -> u8 {
    attribute_rank(attr)
}

/// An attribute's place among the non-string attributes of its set.
fn attribute_rank(attr: &str) -> u8 {
    crate::attrs::attribute_kind(crate::attrs::attribute_name(attr)).unwrap_or(u8::MAX)
}

fn parse_group_ref(text: &str) -> Option<u32> {
    text.trim().strip_prefix('#')?.parse().ok()
}

/// The printed group of a function whose attributes are exactly one group
/// reference and no inline group attributes.
fn single_group_ref(function: &Function, group_map: &FastHashMap<u32, u32>) -> Option<u32> {
    let mut group = None;
    for attr in function.attrs.iter() {
        match parse_group_ref(&attr.0) {
            Some(raw) => {
                if group.replace(*group_map.get(&raw)?).is_some() {
                    return None;
                }
            }
            None if is_group_attribute(&attr.0) => return None,
            None => {}
        }
    }
    group
}

fn function_attr_text(
    function: &Function,
    group_map: &FastHashMap<u32, u32>,
    group_texts: &[String],
) -> Option<String> {
    if let Some(group) = function.attr_group() {
        let index = *group_map.get(&group)? as usize;
        let text = comment_from_normalized(group_texts.get(index)?);
        return (!text.is_empty()).then_some(text);
    }
    let text = inline_group_text(function);
    let has_group = function
        .attrs
        .iter()
        .any(|attr| parse_group_ref(&attr.0).is_some());
    if text.is_empty() && !has_group {
        return None;
    }
    let mut parts = Vec::new();
    for attr in function.attrs.iter() {
        if let Some(group) = parse_group_ref(&attr.0) {
            let index = *group_map.get(&group)? as usize;
            parts.push(group_texts[index].clone());
        } else if is_group_attribute(&attr.0) {
            parts.push(attr.0.trim().to_string());
        }
    }
    let text = comment_attribute_text(&parts.join(" "));
    (!text.is_empty()).then_some(text)
}

fn comment_attribute_text(text: &str) -> String {
    comment_from_normalized(&group_body_text(text))
}

fn comment_from_normalized(text: &str) -> String {
    crate::parser::split_attribute_body(text)
        .into_iter()
        .filter(|attr| !attr.starts_with('"'))
        .map(|attr| match attr.strip_prefix("alignstack=") {
            Some(value) => format!("alignstack({value})"),
            None => attr.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_group_attribute(text: &str) -> bool {
    let text = text.trim();
    !(text.starts_with("align ")
        || text.starts_with("section ")
        || text.starts_with("gc ")
        || text.starts_with("prefix ")
        || text.starts_with("prologue ")
        || text == "unnamed_addr"
        || text == "local_unnamed_addr"
        || text.starts_with("comdat"))
}

fn inline_group_text(function: &Function) -> String {
    let text = function
        .attrs
        .iter()
        .filter(|attr| parse_group_ref(&attr.0).is_none() && is_group_attribute(&attr.0))
        .map(|attr| attr.0.trim())
        .collect::<Vec<_>>()
        .join(" ");
    group_body_text(&text)
}

pub(crate) fn ordered_named_types(module: &Module) -> Vec<TypeId> {
    if module.named_types.is_empty() {
        return Vec::new();
    }
    let is_numeric = |id: TypeId| {
        module
            .types
            .name(id)
            .is_some_and(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit()))
    };
    if let [id] = module.named_types.as_slice()
        && !module.types.is_opaque(*id)
        && !is_numeric(*id)
    {
        return vec![*id];
    }
    let mut seen = FastHashSet::default();
    let mut seen_constants: FastHashSet<ConstId> = FastHashSet::default();
    let mut seen_attrs: FastHashSet<(usize, usize)> = FastHashSet::default();
    let mut named_by_name: Option<FastHashMap<&str, TypeId>> = None;
    let mut ordered = Vec::with_capacity(module.named_types.len());
    for id in module
        .ordered_globals()
        .into_iter()
        .chain(module.ordered_aliases())
        .chain(module.ordered_ifuncs())
    {
        let global = &module.globals[id];
        collect_type_order(module, global.ty, &mut seen, &mut ordered);
        if let Some(init) = global.init {
            collect_constant_types(module, init, &mut seen, &mut seen_constants, &mut ordered);
        }
    }
    for id in module.ordered_functions() {
        let function = &module.functions[id];
        collect_type_order(module, function.ty, &mut seen, &mut ordered);
        for index in 0..function.param_count() {
            collect_attribute_types(
                module,
                function.param_attrs(index),
                &mut seen,
                &mut ordered,
                &mut named_by_name,
                &mut seen_attrs,
            );
        }
        for (_, block) in function.blocks_in_order() {
            for &inst_id in &block.insts {
                collect_instruction_types(
                    module,
                    &function.insts[inst_id],
                    &mut seen,
                    &mut seen_constants,
                    &mut ordered,
                    &mut named_by_name,
                    &mut seen_attrs,
                );
            }
        }
    }
    for (_, metadata) in module.metadata.iter() {
        match metadata {
            Metadata::Value { ty, value } => {
                collect_type_order(module, *ty, &mut seen, &mut ordered);
                collect_constant_types(
                    module,
                    *value,
                    &mut seen,
                    &mut seen_constants,
                    &mut ordered,
                );
            }
            Metadata::LocalValue { ty, .. } => {
                collect_type_order(module, *ty, &mut seen, &mut ordered);
            }
            _ => {}
        }
    }
    let mut result: Vec<TypeId> = ordered
        .iter()
        .copied()
        .filter(|id| is_numeric(*id))
        .collect();
    result.sort_by_key(|id| {
        module
            .types
            .name(*id)
            .and_then(|name| name.parse::<u64>().ok())
            .unwrap_or(u64::MAX)
    });
    let mut emitted: FastHashSet<TypeId> = result.iter().copied().collect();
    let referenced: FastHashSet<TypeId> = ordered.iter().copied().collect();
    for id in ordered {
        if !is_numeric(id) && emitted.insert(id) {
            result.push(id);
        }
    }
    for &id in &module.named_types {
        if !is_numeric(id)
            && emitted.insert(id)
            && (!module.types.is_opaque(id) || referenced.contains(&id))
        {
            result.push(id);
        }
    }
    result
}

fn collect_operand_types(
    module: &Module,
    operand: Operand,
    seen: &mut FastHashSet<TypeId>,
    seen_constants: &mut FastHashSet<ConstId>,
    ordered: &mut Vec<TypeId>,
) {
    collect_type_order(module, operand.ty, seen, ordered);
    if let OperandKind::Const(id) = operand.kind() {
        collect_constant_types(module, id, seen, seen_constants, ordered);
    }
}

fn collect_constant_types(
    module: &Module,
    id: ConstId,
    seen: &mut FastHashSet<TypeId>,
    seen_constants: &mut FastHashSet<ConstId>,
    ordered: &mut Vec<TypeId>,
) {
    if !matches!(module.constant(id).kind, ConstKind::Expr(_)) {
        if !seen_constants.insert(id) {
            return;
        }
        collect_type_order(module, module.constant(id).ty, seen, ordered);
        return;
    }

    enum Step {
        Type(TypeId),
        Constant(ConstId),
    }

    let mut stack = vec![Step::Constant(id)];
    while let Some(step) = stack.pop() {
        match step {
            Step::Type(ty) => collect_type_order(module, ty, seen, ordered),
            Step::Constant(id) => {
                if !seen_constants.insert(id) {
                    continue;
                }
                collect_type_order(module, module.constant(id).ty, seen, ordered);
                let push_operand = |stack: &mut Vec<Step>, value: Operand| {
                    if let OperandKind::Const(id) = value.kind() {
                        stack.push(Step::Constant(id));
                    }
                    stack.push(Step::Type(value.ty));
                };
                match &module.constant(id).kind {
                    ConstKind::Expr(ConstExpr::Gep(gep)) => {
                        for index in gep.indices.iter().rev() {
                            push_operand(&mut stack, index.value);
                        }
                        push_operand(&mut stack, gep.ptr);
                        stack.push(Step::Type(gep.source_ty));
                    }
                    ConstKind::Expr(ConstExpr::Cast { value, .. })
                    | ConstKind::Expr(ConstExpr::Unary { value, .. })
                    | ConstKind::Expr(ConstExpr::DsoLocalEquivalent { value })
                    | ConstKind::Expr(ConstExpr::NoCfi { value }) => {
                        push_operand(&mut stack, *value);
                    }
                    ConstKind::Expr(ConstExpr::Select {
                        cond,
                        true_value,
                        false_value,
                    }) => {
                        push_operand(&mut stack, *false_value);
                        push_operand(&mut stack, *true_value);
                        push_operand(&mut stack, *cond);
                    }
                    ConstKind::Expr(ConstExpr::Cmp { lhs, rhs, .. })
                    | ConstKind::Expr(ConstExpr::Binary { lhs, rhs, .. }) => {
                        push_operand(&mut stack, *rhs);
                        push_operand(&mut stack, *lhs);
                    }
                    ConstKind::Expr(ConstExpr::InsertElement {
                        vector,
                        value,
                        index,
                    }) => {
                        push_operand(&mut stack, *index);
                        push_operand(&mut stack, *value);
                        push_operand(&mut stack, *vector);
                    }
                    ConstKind::Expr(ConstExpr::ExtractElement { vector, index }) => {
                        push_operand(&mut stack, *index);
                        push_operand(&mut stack, *vector);
                    }
                    ConstKind::Expr(ConstExpr::ShuffleVector { lhs, rhs, mask }) => {
                        push_operand(&mut stack, *mask);
                        push_operand(&mut stack, *rhs);
                        push_operand(&mut stack, *lhs);
                    }
                    ConstKind::Expr(ConstExpr::Ptrauth { operands }) => {
                        for operand in operands.iter().rev() {
                            push_operand(&mut stack, *operand);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn collect_attribute_types<'a>(
    module: &'a Module,
    attrs: &[Attribute],
    seen: &mut FastHashSet<TypeId>,
    ordered: &mut Vec<TypeId>,
    named_by_name: &mut Option<FastHashMap<&'a str, TypeId>>,
    seen_attrs: &mut FastHashSet<(usize, usize)>,
) {
    if attrs.is_empty() || !seen_attrs.insert((attrs.as_ptr() as usize, attrs.len())) {
        return;
    }
    if !attrs.iter().any(|attr| attr.0.contains('(')) {
        return;
    }
    let named_by_name = named_by_name.get_or_insert_with(|| {
        let mut by_name = FastHashMap::default();
        for &id in &module.named_types {
            if let Some(name) = module.types.name(id) {
                by_name.entry(name).or_insert(id);
            }
        }
        by_name
    });
    for attr in attrs {
        let text = attr.0.trim();
        let Some((_, rest)) = text.split_once('(') else {
            continue;
        };
        let Some(name) = rest.strip_suffix(')') else {
            continue;
        };
        if let Some(id) = module.attribute_type(name) {
            collect_type_order(module, id, seen, ordered);
            continue;
        }
        let name = name.strip_prefix('%').unwrap_or(name);
        let unquoted = name
            .strip_prefix('"')
            .and_then(|name| name.strip_suffix('"'))
            .and_then(unescape_name);
        let name = unquoted.as_deref().unwrap_or(name);
        if let Some(&id) = named_by_name.get(name) {
            collect_type_order(module, id, seen, ordered);
        }
    }
}

fn collect_instruction_types<'a>(
    module: &'a Module,
    inst: &Instruction,
    seen: &mut FastHashSet<TypeId>,
    seen_constants: &mut FastHashSet<ConstId>,
    ordered: &mut Vec<TypeId>,
    named_by_name: &mut Option<FastHashMap<&'a str, TypeId>>,
    seen_attrs: &mut FastHashSet<(usize, usize)>,
) {
    match &inst.kind {
        InstKind::Binary { lhs, rhs, .. }
        | InstKind::ICmp { lhs, rhs, .. }
        | InstKind::FCmp { lhs, rhs, .. } => {
            collect_operand_types(module, *lhs, seen, seen_constants, ordered);
            collect_operand_types(module, *rhs, seen, seen_constants, ordered);
        }
        InstKind::FNeg { value, .. } | InstKind::Freeze { value } | InstKind::Resume { value } => {
            collect_operand_types(module, *value, seen, seen_constants, ordered);
        }
        InstKind::Alloca { elem_ty, count, .. } => {
            collect_type_order(module, *elem_ty, seen, ordered);
            if let Some(count) = *count {
                collect_operand_types(module, count, seen, seen_constants, ordered);
            }
        }
        InstKind::Load { ty, ptr, .. } => {
            collect_type_order(module, *ty, seen, ordered);
            collect_operand_types(module, *ptr, seen, seen_constants, ordered);
        }
        InstKind::Store { value, ptr, .. } => {
            collect_operand_types(module, *value, seen, seen_constants, ordered);
            collect_operand_types(module, *ptr, seen, seen_constants, ordered);
        }
        InstKind::AtomicRmw { ptr, value, .. } => {
            collect_operand_types(module, *ptr, seen, seen_constants, ordered);
            collect_operand_types(module, *value, seen, seen_constants, ordered);
        }
        InstKind::CmpXchg { data } => {
            collect_operand_types(module, data.ptr, seen, seen_constants, ordered);
            collect_operand_types(module, data.cmp, seen, seen_constants, ordered);
            collect_operand_types(module, data.new, seen, seen_constants, ordered);
        }
        InstKind::Gep {
            source_ty,
            ptr,
            indices,
            ..
        } => {
            collect_type_order(module, *source_ty, seen, ordered);
            collect_operand_types(module, *ptr, seen, seen_constants, ordered);
            for index in indices {
                collect_operand_types(module, index.value, seen, seen_constants, ordered);
            }
        }
        InstKind::Call { data, .. }
        | InstKind::CallBr { data, .. }
        | InstKind::Invoke { data, .. } => collect_call_types(
            module,
            data,
            seen,
            seen_constants,
            ordered,
            named_by_name,
            seen_attrs,
        ),
        InstKind::LandingPad { ty, clauses, .. } => {
            collect_type_order(module, *ty, seen, ordered);
            for (_, operand) in clauses {
                collect_operand_types(module, *operand, seen, seen_constants, ordered);
            }
        }
        InstKind::CatchSwitch { data } => {
            if let Some(parent_pad) = data.parent_pad {
                collect_operand_types(module, parent_pad, seen, seen_constants, ordered);
            }
        }
        InstKind::CatchPad { parent_pad, args } | InstKind::CleanupPad { parent_pad, args } => {
            if let Some(parent_pad) = *parent_pad {
                collect_operand_types(module, parent_pad, seen, seen_constants, ordered);
            }
            for arg in args.iter() {
                collect_operand_types(module, *arg, seen, seen_constants, ordered);
            }
        }
        InstKind::CatchRet { catch_pad, .. } => {
            collect_operand_types(module, *catch_pad, seen, seen_constants, ordered);
        }
        InstKind::CleanupRet { cleanup_pad, .. } => {
            collect_operand_types(module, *cleanup_pad, seen, seen_constants, ordered);
        }
        InstKind::Phi { incoming, .. } => {
            for (operand, _) in incoming {
                collect_operand_types(module, *operand, seen, seen_constants, ordered);
            }
        }
        InstKind::Select {
            cond,
            on_true,
            on_false,
            ..
        } => {
            collect_operand_types(module, *cond, seen, seen_constants, ordered);
            collect_operand_types(module, *on_true, seen, seen_constants, ordered);
            collect_operand_types(module, *on_false, seen, seen_constants, ordered);
        }
        InstKind::Cast { value, to, .. } => {
            collect_operand_types(module, *value, seen, seen_constants, ordered);
            collect_type_order(module, *to, seen, ordered);
        }
        InstKind::Ret { value } => {
            if let Some(value) = *value {
                collect_operand_types(module, value, seen, seen_constants, ordered);
            }
        }
        InstKind::CondBr { cond, .. } => {
            collect_operand_types(module, *cond, seen, seen_constants, ordered);
        }
        InstKind::Switch { value, cases, .. } => {
            collect_operand_types(module, *value, seen, seen_constants, ordered);
            for (case, _) in cases.iter() {
                collect_constant_types(module, *case, seen, seen_constants, ordered);
            }
        }
        InstKind::ExtractValue { aggregate, .. } => {
            collect_operand_types(module, *aggregate, seen, seen_constants, ordered);
        }
        InstKind::InsertValue { data } => {
            collect_operand_types(module, data.aggregate, seen, seen_constants, ordered);
            collect_operand_types(module, data.value, seen, seen_constants, ordered);
        }
        InstKind::ExtractElement { vector, index } => {
            collect_operand_types(module, *vector, seen, seen_constants, ordered);
            collect_operand_types(module, *index, seen, seen_constants, ordered);
        }
        InstKind::InsertElement {
            vector,
            value,
            index,
        } => {
            collect_operand_types(module, *vector, seen, seen_constants, ordered);
            collect_operand_types(module, *value, seen, seen_constants, ordered);
            collect_operand_types(module, *index, seen, seen_constants, ordered);
        }
        InstKind::ShuffleVector {
            first,
            second,
            mask,
        } => {
            collect_operand_types(module, *first, seen, seen_constants, ordered);
            collect_operand_types(module, *second, seen, seen_constants, ordered);
            collect_operand_types(module, *mask, seen, seen_constants, ordered);
        }
        InstKind::VaArg { list, ty } => {
            collect_operand_types(module, *list, seen, seen_constants, ordered);
            collect_type_order(module, *ty, seen, ordered);
        }
        InstKind::IndirectBr { address, .. } => {
            collect_operand_types(module, *address, seen, seen_constants, ordered);
        }
        InstKind::Br { .. } | InstKind::Fence { .. } | InstKind::Unreachable => {}
    }
}

fn collect_call_types<'a>(
    module: &'a Module,
    data: &CallData,
    seen: &mut FastHashSet<TypeId>,
    seen_constants: &mut FastHashSet<ConstId>,
    ordered: &mut Vec<TypeId>,
    named_by_name: &mut Option<FastHashMap<&'a str, TypeId>>,
    seen_attrs: &mut FastHashSet<(usize, usize)>,
) {
    collect_type_order(module, data.fn_ty, seen, ordered);
    collect_type_order(module, data.ret_ty, seen, ordered);
    // A forward call names its callee before the declaration is known; the
    // call signature above is the authoritative type in that case.
    if module.types.is_valid(data.callee.ty) {
        collect_operand_types(module, data.callee, seen, seen_constants, ordered);
    }
    for arg in &data.args {
        collect_operand_types(module, *arg, seen, seen_constants, ordered);
    }
    for attrs in data.arg_attrs.iter() {
        collect_attribute_types(module, attrs, seen, ordered, named_by_name, seen_attrs);
    }
    collect_attribute_types(
        module,
        &data.ret_attrs,
        seen,
        ordered,
        named_by_name,
        seen_attrs,
    );
    if data.attr_group.is_none() {
        collect_attribute_types(
            module,
            &data.attrs,
            seen,
            ordered,
            named_by_name,
            seen_attrs,
        );
    }
    for bundle in &data.operand_bundles {
        for input in &bundle.inputs {
            collect_operand_types(module, *input, seen, seen_constants, ordered);
        }
    }
}

fn collect_type_order(
    module: &Module,
    id: TypeId,
    seen: &mut FastHashSet<TypeId>,
    ordered: &mut Vec<TypeId>,
) {
    if !matches!(
        module.types.get(id),
        Type::Struct { .. } | Type::Array { .. } | Type::Vector { .. } | Type::Function { .. }
    ) {
        return;
    }
    let mut stack = vec![id];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        match module.types.get(id) {
            Type::Struct { fields, name, .. } => {
                if name.is_some() {
                    ordered.push(id);
                }
                for field in fields.iter().rev() {
                    stack.push(*field);
                }
            }
            Type::Array { elem, .. } | Type::Vector { elem, .. } => stack.push(*elem),
            Type::Function { ret, params, .. } => {
                for param in params.iter().rev() {
                    stack.push(*param);
                }
                stack.push(*ret);
            }
            _ => {}
        }
    }
}

fn write_struct_body(out: &mut Text, module: &Module, fields: &[TypeId], packed: bool) {
    if fields.is_empty() {
        out.push_str(if packed { "<{}>" } else { "{}" });
        return;
    }
    out.push_str(if packed { "<{ " } else { "{ " });
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        write_type(out, &module.types, *field);
    }
    out.push_str(if packed { " }>" } else { " }" });
}

fn write_declared_name(out: &mut Text, module: &Module, symbol: Symbol) {
    if out.is_full() {
        return;
    }
    let name = module.name(symbol);
    if !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit()) {
        out.push('"');
        out.push_str(name);
        out.push('"');
    } else if module.name_is_unquoted(symbol) {
        out.push_str(name);
    } else {
        let _ = write_name(&mut **out, name);
    }
}

fn write_global_name(out: &mut Text, module: &Module, id: GlobalId) {
    if module.is_unnamed_global(id) {
        if let Some(slot) = module.unnamed_global_slot(id) {
            write_i128(out, i128::from(slot));
        } else {
            out.push_str(module.name(module.globals[id].name));
        }
        return;
    }
    write_declared_name(out, module, module.globals[id].name);
}

fn write_function_name(out: &mut Text, module: &Module, id: FuncId) {
    if module.is_unnamed_function(id) {
        if let Some(slot) = module.unnamed_function_slot(id) {
            write_i128(out, i128::from(slot));
        } else {
            out.push_str(module.name(module.functions[id].name));
        }
        return;
    }
    write_declared_name(out, module, module.functions[id].name);
}

fn print_global(
    module: &Module,
    id: GlobalId,
    global: &Global,
    cache: &mut PrintCache,
    group_map: &FastHashMap<u32, u32>,
    out: &mut Text,
) {
    out.push('@');
    write_global_name(out, module, id);
    out.push_str(" = ");
    if global.linkage != Linkage::External {
        out.push_str(global.linkage.as_str());
        out.push(' ');
    }
    if global.visibility != Visibility::Default {
        out.push_str(global.visibility.as_str());
        out.push(' ');
    }
    if global.init.is_none() && global.linkage == Linkage::External && !global.kind.is_alias() {
        out.push_str("external ");
    }
    if global.dso_local
        && !global.visibility.implies_dso_local()
        && !matches!(global.linkage, Linkage::Private | Linkage::Internal)
    {
        out.push_str("dso_local ");
    }
    if let Some(storage) = global.dll_storage.as_str() {
        out.push_str(storage);
        out.push(' ');
    }
    if global.tls_model.is_thread_local() {
        out.push_str(global.tls_model.as_str());
        out.push(' ');
    }
    if global.local_unnamed_addr {
        out.push_str("local_unnamed_addr ");
    } else if global.unnamed_addr {
        out.push_str("unnamed_addr ");
    }
    if global.externally_initialized {
        out.push_str("externally_initialized ");
    }
    if global.kind.is_alias() {
        out.push_str(if global.kind == GlobalKind::IFunc {
            "ifunc "
        } else {
            "alias "
        });
        write_type(out, &module.types, global.ty);
        if let Some(init) = global.init {
            let aliasee = module.constant(init);
            out.push_str(", ");
            if !matches!(aliasee.kind, ConstKind::Expr(_)) {
                write_type(out, &module.types, aliasee.ty);
                out.push(' ');
            }
            write_constant_cached(module, init, out, &mut cache.constants);
        }
        if let Some(partition) = &global.partition {
            out.push_str(", partition ");
            write_quoted_bytes(out, &encode_name_bytes(partition));
        }
        write_global_attachments(module, global, cache, out);
        out.push('\n');
        return;
    }
    if global.addrspace != 0 {
        out.push_str("addrspace(");
        write_i128(out, i128::from(global.addrspace));
        out.push_str(") ");
    }
    out.push_str(if global.is_const {
        "constant "
    } else {
        "global "
    });
    write_type(out, &module.types, global.ty);
    if let Some(init) = global.init {
        out.push(' ');
        write_constant_cached(module, init, out, &mut cache.constants);
    }
    if let Some(section) = &global.section {
        out.push_str(", section ");
        write_quoted_bytes(out, section.as_bytes());
    }
    if let Some(partition) = &global.partition {
        out.push_str(", partition ");
        write_quoted_bytes(out, &encode_name_bytes(partition));
    }
    if let Some(model) = global.code_model.as_str() {
        out.push_str(", code_model ");
        write_quoted_bytes(out, model.as_bytes());
    }
    if global.no_sanitize_address {
        out.push_str(", no_sanitize_address");
    }
    if global.no_sanitize_hwaddress {
        out.push_str(", no_sanitize_hwaddress");
    }
    if global.sanitize_memtag {
        out.push_str(", sanitize_memtag");
    }
    if global.sanitize_address_dyninit {
        out.push_str(", sanitize_address_dyninit");
    }
    if let Some(comdat) = global.comdat {
        out.push_str(", comdat");
        if module.name(comdat) != module.name(global.name) {
            out.push_str("($");
            out.push_str(&quote_comdat_name(module.name(comdat)));
            out.push(')');
        }
    }
    if let Some(align) = global.align {
        out.push_str(", align ");
        write_i128(out, i128::from(align));
    }
    write_global_attachments(module, global, cache, out);
    if let Some(group) = global.attr_group {
        out.push_str(" #");
        write_u64(
            out,
            u64::from(group_map.get(&group).copied().unwrap_or(group)),
        );
    }
    out.push('\n');
}

fn write_global_attachments(
    module: &Module,
    global: &Global,
    cache: &mut PrintCache,
    out: &mut Text,
) {
    for attachment in by_kind(global.metadata()).iter() {
        if out.is_full() {
            break;
        }
        out.push_str(", !");
        write_metadata_identifier(out, &attachment.kind);
        out.push(' ');
        write_metadata_operand(module, attachment.node, cache, out);
    }
}

/// Collects the text of the instructions of a function that messages show.
fn capture_instructions(
    module: &Module,
    id: FuncId,
    function: &Function,
    group_map: &FastHashMap<u32, u32>,
    cache: &mut PrintCache,
    program_addrspace: u32,
    out: &mut Text,
) {
    let (_, statepoints) = block_predecessors(module, function);
    cache.statepoints = statepoints;
    let block_positions = block_slot_numbers(function);
    let wanted = |cache: &PrintCache, inst| {
        let capture = cache.capture.as_deref();
        capture.is_some_and(|capture| capture.wanted.contains(&(id, inst)))
    };
    let insts = function
        .blocks_in_order()
        .flat_map(|(_, block)| &block.insts);
    for &inst_id in insts {
        if !wanted(cache, inst_id) {
            continue;
        }
        let inst = &function.insts[inst_id];
        let result = function.inst_result(inst_id);
        out.clear();
        out.push_str("  ");
        if let Some(result) = result {
            out.push('%');
            write_local_name(out, module, function, result);
            out.push_str(" = ");
        }
        write_instruction(
            module,
            function,
            inst_id,
            inst,
            result,
            &block_positions,
            group_map,
            cache,
            program_addrspace,
            out,
        );
        let text = out.take_message(0);
        if let Some(capture) = cache.capture.as_deref_mut() {
            capture.texts.insert((id, inst_id), text);
        }
        let (InstKind::Call { data, .. }
        | InstKind::Invoke { data, .. }
        | InstKind::CallBr { data, .. }) = &inst.kind
        else {
            continue;
        };
        for (index, arg) in data.args.iter().enumerate() {
            let key = (id, inst_id, index as u32);
            let capture = cache.capture.as_deref();
            if !capture.is_some_and(|capture| capture.wanted_args.contains(&key)) {
                continue;
            }
            write_operand(module, function, *arg, cache, out);
            let text = out.take_message(0);
            if let Some(capture) = cache.capture.as_deref_mut() {
                capture.arg_texts.insert(key, text);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn print_function(
    module: &Module,
    id: FuncId,
    function: &Function,
    group_map: &FastHashMap<u32, u32>,
    inline_group: Option<u32>,
    cache: &mut PrintCache,
    program_addrspace: u32,
    emit: &mut dyn FnMut(&str) -> std::io::Result<()>,
    chunked: bool,
    out: &mut Text,
) -> std::io::Result<()> {
    let Some((ret, params, varargs)) = module.function_signature(id) else {
        return Ok(());
    };
    out.push_str(if function.is_declaration {
        "declare "
    } else {
        "define "
    });
    if function.is_declaration {
        for attachment in by_kind(function.metadata()).iter() {
            out.push('!');
            write_metadata_identifier(out, &attachment.kind);
            out.push(' ');
            write_metadata_operand(module, attachment.node, cache, out);
            out.push(' ');
        }
    }
    if function.linkage != Linkage::External {
        out.push_str(function.linkage.as_str());
        out.push(' ');
    }
    if function.visibility != Visibility::Default {
        out.push_str(function.visibility.as_str());
        out.push(' ');
    }
    if function.dso_local
        && !function.visibility.implies_dso_local()
        && !matches!(function.linkage, Linkage::Private | Linkage::Internal)
    {
        out.push_str("dso_local ");
    }
    if let Some(storage) = function.dll_storage().as_str() {
        out.push_str(storage);
        out.push(' ');
    }
    write_optional_calling_conv(out, function.calling_conv);
    for attr in function.ret_attrs.iter() {
        write_attributes(out, module, &attr.0);
        out.push(' ');
    }
    write_type_cached(out, &module.types, ret, cache);
    out.push_str(" @");
    write_function_name(out, module, id);
    out.push('(');
    for index in 0..function.param_count() {
        if index > 0 {
            out.push_str(", ");
        }
        write_type_cached(out, &module.types, function.local_type(index as u32), cache);
        let attrs = sorted_attribute_text(function.param_attrs(index));
        if !attrs.is_empty() {
            out.push(' ');
            write_attributes(out, module, &attrs);
        }
        // A declaration shows the types only.
        if !function.is_declaration && function.local_name(index as u32).is_some() {
            out.push_str(" %");
            write_local_name(out, module, function, index as u32);
        }
    }
    if varargs {
        if !params.is_empty() {
            out.push_str(", ");
        }
        out.push_str("...");
    }
    out.push(')');
    if function.local_unnamed_addr {
        out.push_str(" local_unnamed_addr");
    } else if function.unnamed_addr {
        out.push_str(" unnamed_addr");
    }
    if function.addrspace != 0 || program_addrspace != 0 {
        out.push_str(" addrspace(");
        write_i128(out, i128::from(function.addrspace));
        out.push(')');
    }
    let group = function
        .attr_group()
        .and_then(|group| group_map.get(&group).copied())
        .or(inline_group);
    if let Some(group) = group {
        out.push_str(" #");
        write_u64(out, u64::from(group));
    }
    // A resolved group already contains every attribute in `attrs`.
    if function.attr_group().is_none() {
        for attr in function.attrs.iter() {
            if let Some(old) = parse_group_ref(&attr.0) {
                if let Some(group) = group_map.get(&old) {
                    out.push_str(" #");
                    write_u64(out, u64::from(*group));
                }
            } else if !is_group_attribute(&attr.0) && !attr.0.starts_with('"') {
                out.push(' ');
                write_attributes(out, module, &attr.0);
            }
        }
    }
    if let Some(section) = function.section() {
        out.push_str(" section ");
        write_quoted_bytes(out, section.as_bytes());
    }
    if let Some(partition) = function.partition() {
        out.push_str(" partition ");
        write_quoted_bytes(out, &encode_name_bytes(partition));
    }
    if let Some(comdat) = function.comdat() {
        out.push_str(" comdat");
        if module.name(comdat) != module.name(function.name) {
            out.push_str("($");
            out.push_str(&quote_comdat_name(module.name(comdat)));
            out.push(')');
        }
    }
    if let Some(align) = function.align() {
        out.push_str(" align ");
        write_i128(out, i128::from(align));
    }
    if let Some(align) = function.preferred_align() {
        out.push_str(" prefalign(");
        write_i128(out, i128::from(align));
        out.push(')');
    }
    if let Some(gc) = function.gc() {
        out.push_str(" gc ");
        write_quoted_bytes(out, gc.as_bytes());
    }
    if let Some(prefix) = function.prefix() {
        out.push_str(" prefix ");
        write_operand(module, function, prefix, cache, out);
    }
    if let Some(prologue) = function.prologue() {
        out.push_str(" prologue ");
        write_operand(module, function, prologue, cache, out);
    }
    if let Some(personality) = function.personality() {
        out.push_str(" personality ");
        write_operand(module, function, personality, cache, out);
    }
    if function.is_declaration {
        out.push('\n');
        return Ok(());
    }
    for attachment in by_kind(function.metadata()).iter() {
        out.push_str(" !");
        write_metadata_identifier(out, &attachment.kind);
        out.push(' ');
        write_metadata_operand(module, attachment.node, cache, out);
    }
    out.push_str(" {\n");
    let (mut predecessors, statepoints) = block_predecessors(module, function);
    cache.statepoints = statepoints;
    {
        let orders = cache
            .use_list_orders
            .get(&id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        apply_use_list_orders(orders, &mut predecessors);
    }
    let block_positions = block_slot_numbers(function);
    for (index, (block_id, block)) in function.blocks_in_order().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let line_start = out.len();
        let named = block.name().is_some_and(|_| !block.name_is_slot());
        match block.name() {
            Some(_) if named => {
                write_block_label(out, module, function, block_id, &block_positions);
                out.push(':');
            }
            _ if index > 0 => {
                write_block_label(out, module, function, block_id, &block_positions);
                out.push(':');
            }
            _ => {}
        }
        if index > 0 {
            out.push(' ');
            pad_to_column(out, line_start, 50);
            out.push_str("; ");
            let preds = &predecessors[block_id.index()];
            if preds.is_empty() {
                out.push_str("No predecessors!");
            } else {
                out.push_str("preds = ");
                for (position, pred) in preds.iter().rev().enumerate() {
                    if position > 0 {
                        out.push_str(", ");
                    }
                    out.push('%');
                    write_block_label(out, module, function, *pred, &block_positions);
                }
            }
        }
        if out.len() > line_start {
            out.push('\n');
        }
        for &inst_id in &block.insts {
            let inst = &function.insts[inst_id];
            for record in function.inst_metadata.debug_records(inst_id) {
                out.push_str("    ");
                write_debug_record(module, record, &cache.metadata_ids, out);
                out.push('\n');
            }
            out.push_str("  ");
            if let Some(result) = function.inst_result(inst_id) {
                out.push('%');
                write_local_name(out, module, function, result);
                out.push_str(" = ");
            }
            write_instruction(
                module,
                function,
                inst_id,
                inst,
                function.inst_result(inst_id),
                &block_positions,
                group_map,
                cache,
                program_addrspace,
                out,
            );
            out.push('\n');
            if chunked && out.len() >= CHUNK_BYTES {
                out.hand_on(emit)?;
            }
        }
    }
    out.push_str("}\n");
    Ok(())
}

fn write_local_name(out: &mut Text, module: &Module, function: &Function, id: LocalId) {
    if out.is_full() {
        return;
    }
    if let Some(slot) = function.local_slot(id) {
        match module.slot_text(slot) {
            Some(text) => out.push_str(text),
            None => write_u64(out, u64::from(slot)),
        }
        return;
    }
    let Some(name) = function.local_name(id) else {
        out.push('0');
        return;
    };
    let text = module.name(name);
    if function.local_name_is_slot(id) {
        let slot = text.strip_prefix(LOCAL_SLOT_PREFIX).unwrap_or(text);
        debug_assert!(slot.bytes().all(|byte| byte.is_ascii_digit()));
        out.push_str(slot);
    } else if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) {
        out.push('"');
        out.push_str(text);
        out.push('"');
    } else if module.name_is_unquoted(name) {
        out.push_str(text);
    } else {
        let _ = write_name(&mut **out, text);
    }
}

fn block_slot_numbers(function: &Function) -> Vec<Option<usize>> {
    let mut slots = vec![None; function.blocks.len()];
    let mut next = 0;
    let unnamed =
        |id: LocalId| function.local_name(id).is_none() || function.local_name_is_slot(id);
    for index in 0..function.param_count() {
        if unnamed(index as u32) {
            next += 1;
        }
    }
    let mut blocks = function.blocks_in_order().peekable();
    while let Some((block_id, block)) = blocks.next() {
        if block.name().is_none() || block.name_is_slot() {
            slots[block_id.index()] = Some(next);
            next += 1;
        }
        // A later block's label only needs the locals before it, so the last
        // block's instructions cannot affect any slot number.
        if blocks.peek().is_some() {
            for inst_id in &block.insts {
                if let Some(result) = function.inst_result(*inst_id)
                    && unnamed(result)
                {
                    next += 1;
                }
            }
        }
    }
    slots
}

fn pad_to_column(out: &mut Text, line_start: usize, column: usize) {
    while out.len() - line_start < column {
        out.push(' ');
    }
}

fn write_block_label(
    out: &mut Text,
    module: &Module,
    function: &Function,
    block: BlockId,
    positions: &[Option<usize>],
) {
    if out.is_full() {
        return;
    }
    let data = &function.blocks[block];
    if data.name_is_slot() {
        let index = positions
            .get(block.index())
            .copied()
            .flatten()
            .unwrap_or(block.index());
        write_u64(out, index as u64);
    } else if let Some(name) = data.name() {
        let text = module.name(name);
        if text.bytes().all(|byte| byte.is_ascii_digit()) {
            out.push('"');
            out.push_str(text);
            out.push('"');
        } else if module.name_is_unquoted(name) {
            out.push_str(text);
        } else {
            let _ = write_name(&mut **out, text);
        }
    } else {
        let index = positions
            .get(block.index())
            .copied()
            .flatten()
            .unwrap_or(block.index());
        write_u64(out, index as u64);
    }
}

fn apply_use_list_orders(orders: &[UseListOrder], predecessors: &mut [Vec<BlockId>]) {
    for order in orders {
        let UseListTarget::Block(block) = order.target else {
            continue;
        };
        let Some(list) = predecessors.get_mut(block.index()) else {
            continue;
        };
        if order.indices.len() != list.len() {
            continue;
        }
        let default: Vec<BlockId> = list.iter().rev().copied().collect();
        let mut seen = vec![false; list.len()];
        let mut reordered = Vec::with_capacity(list.len());
        for &index in &order.indices {
            let Some(slot) = seen.get_mut(index as usize) else {
                break;
            };
            if std::mem::replace(slot, true) {
                break;
            }
            reordered.push(default[index as usize]);
        }
        if reordered.len() == list.len() {
            reordered.reverse();
            *list = reordered;
        }
    }
}

fn block_predecessors(
    module: &Module,
    function: &Function,
) -> (Vec<Vec<BlockId>>, FastHashMap<LocalId, InstId>) {
    let mut predecessors = vec![Vec::new(); function.blocks.len()];
    let mut statepoints = FastHashMap::default();
    let mut statepoint_invokes = FastHashMap::default();
    // The order is that in which the branches were made. The reader puts a
    // block for the constants of a phi before the phi, but makes it last.
    let made = |block: &Block| block.insts.last().map(|inst| inst.index());
    let mut last_made = None;
    let mut in_order = true;
    for (block_id, block) in function.blocks_in_order() {
        let block_made = made(block);
        in_order &= last_made <= block_made;
        last_made = block_made;
        for &inst_id in &block.insts {
            if let InstKind::Call { data, .. } | InstKind::Invoke { data, .. } =
                &function.insts[inst_id].kind
                && is_statepoint(module, data)
            {
                if let Some(local) = function.inst_result(inst_id) {
                    statepoints.entry(local).or_insert(inst_id);
                }
                if let InstKind::Invoke { unwind_dest, .. } = &function.insts[inst_id].kind {
                    statepoint_invokes.entry(*unwind_dest).or_insert(inst_id);
                }
            }
            let mut add = |dest: BlockId| {
                if let Some(list) = predecessors.get_mut(dest.index()) {
                    list.push(block_id);
                }
            };
            match &function.insts[inst_id].kind {
                InstKind::Br { dest } => add(*dest),
                InstKind::CondBr {
                    then_block,
                    else_block,
                    ..
                } => {
                    add(*then_block);
                    add(*else_block);
                }
                InstKind::Switch { default, cases, .. } => {
                    add(*default);
                    for (_, dest) in cases {
                        add(*dest);
                    }
                }
                InstKind::IndirectBr { destinations, .. } => {
                    for dest in destinations {
                        add(*dest);
                    }
                }
                InstKind::CallBr {
                    default_dest,
                    indirect_dests,
                    ..
                } => {
                    add(*default_dest);
                    for dest in indirect_dests {
                        add(*dest);
                    }
                }
                InstKind::Invoke {
                    normal_dest,
                    unwind_dest,
                    ..
                } => {
                    add(*normal_dest);
                    add(*unwind_dest);
                }
                InstKind::CatchSwitch { data } => {
                    for dest in &data.handlers {
                        add(*dest);
                    }
                    if let Some(dest) = &data.unwind_dest {
                        add(*dest);
                    }
                }
                InstKind::CatchRet { successor, .. } => add(*successor),
                InstKind::CleanupRet {
                    unwind_dest: Some(dest),
                    ..
                } => add(*dest),
                _ => {}
            }
        }
    }
    if !in_order {
        for list in &mut predecessors {
            list.sort_by_key(|block| made(&function.blocks[*block]));
        }
    }
    for (block_id, block) in function.blocks_in_order() {
        let Some(&statepoint) = statepoint_invokes.get(&block_id) else {
            continue;
        };
        for &inst_id in &block.insts {
            if matches!(function.insts[inst_id].kind, InstKind::LandingPad { .. })
                && let Some(local) = function.inst_result(inst_id)
            {
                statepoints.entry(local).or_insert(statepoint);
            }
        }
    }
    (predecessors, statepoints)
}

#[allow(clippy::too_many_arguments)]
fn write_instruction(
    module: &Module,
    function: &Function,
    inst_id: InstId,
    inst: &Instruction,
    result: Option<LocalId>,
    positions: &[Option<usize>],
    group_map: &FastHashMap<u32, u32>,
    cache: &mut PrintCache,
    program_addrspace: u32,
    out: &mut Text,
) {
    match &inst.kind {
        InstKind::Binary {
            op,
            flags,
            fastmath,
            lhs,
            rhs,
        } => {
            out.push_str(op.as_str());
            write_int_flags(*flags, out);
            write_fastmath(*fastmath, out);
            out.push(' ');
            write_operand(module, function, *lhs, cache, out);
            out.push_str(", ");
            write_value(module, function, *rhs, cache, out);
        }
        InstKind::FNeg { flags, value } => {
            out.push_str("fneg");
            write_fastmath(*flags, out);
            out.push(' ');
            write_operand(module, function, *value, cache, out);
        }
        InstKind::ICmp {
            pred,
            samesign,
            lhs,
            rhs,
        } => {
            out.push_str("icmp ");
            if *samesign {
                out.push_str("samesign ");
            }
            out.push_str(pred.as_str());
            out.push(' ');
            write_operand(module, function, *lhs, cache, out);
            out.push_str(", ");
            write_value(module, function, *rhs, cache, out);
        }
        InstKind::FCmp {
            pred,
            flags,
            lhs,
            rhs,
        } => {
            out.push_str("fcmp");
            write_fastmath(*flags, out);
            out.push(' ');
            out.push_str(pred.as_str());
            out.push(' ');
            write_operand(module, function, *lhs, cache, out);
            out.push_str(", ");
            write_value(module, function, *rhs, cache, out);
        }
        InstKind::Alloca {
            elem_ty,
            count,
            align,
            inalloca,
            swifterror,
            addrspace,
        } => {
            out.push_str("alloca ");
            if *inalloca {
                out.push_str("inalloca ");
            }
            if *swifterror {
                out.push_str("swifterror ");
            }
            write_type(out, &module.types, *elem_ty);
            if let Some(count) = count {
                out.push_str(", ");
                write_operand(module, function, *count, cache, out);
            }
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(align.get()));
            }
            if *addrspace != 0 {
                out.push_str(", addrspace(");
                write_i128(out, i128::from(*addrspace));
                out.push(')');
            }
        }
        InstKind::Load {
            ty,
            ptr,
            align,
            volatile,
            ordering,
            syncscope,
        } => {
            out.push_str("load ");
            if ordering.is_atomic() {
                out.push_str("atomic ");
            }
            if *volatile {
                out.push_str("volatile ");
            }
            write_type(out, &module.types, *ty);
            out.push_str(", ");
            write_operand(module, function, *ptr, cache, out);
            if ordering.is_atomic() {
                out.push(' ');
                write_sync_scope(module, syncscope, out);
                out.push_str(ordering.as_str());
            }
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(align.get()));
            }
        }
        InstKind::Store {
            value,
            ptr,
            align,
            volatile,
            ordering,
            syncscope,
        } => {
            out.push_str("store ");
            if ordering.is_atomic() {
                out.push_str("atomic ");
            }
            if *volatile {
                out.push_str("volatile ");
            }
            write_operand(module, function, *value, cache, out);
            out.push_str(", ");
            write_operand(module, function, *ptr, cache, out);
            if ordering.is_atomic() {
                out.push(' ');
                write_sync_scope(module, syncscope, out);
                out.push_str(ordering.as_str());
            }
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(align.get()));
            }
        }
        InstKind::AtomicRmw {
            op,
            elementwise,
            ptr,
            value,
            align,
            volatile,
            ordering,
            syncscope,
        } => {
            out.push_str("atomicrmw ");
            if *volatile {
                out.push_str("volatile ");
            }
            if *elementwise {
                out.push_str("elementwise ");
            }
            out.push_str(op.as_str());
            out.push(' ');
            write_operand(module, function, *ptr, cache, out);
            out.push_str(", ");
            write_operand(module, function, *value, cache, out);
            out.push(' ');
            write_sync_scope(module, syncscope, out);
            out.push_str(ordering.as_str());
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(align.get()));
            }
        }
        InstKind::CmpXchg { data } => {
            let CmpXchgData {
                ptr,
                cmp,
                new,
                align,
                volatile,
                success,
                failure,
                syncscope,
                weak,
            } = &**data;
            out.push_str("cmpxchg ");
            if *weak {
                out.push_str("weak ");
            }
            if *volatile {
                out.push_str("volatile ");
            }
            write_operand(module, function, *ptr, cache, out);
            out.push_str(", ");
            write_operand(module, function, *cmp, cache, out);
            out.push_str(", ");
            write_operand(module, function, *new, cache, out);
            out.push(' ');
            write_sync_scope(module, syncscope, out);
            out.push_str(success.as_str());
            out.push(' ');
            out.push_str(failure.as_str());
            if let Some(align) = align {
                out.push_str(", align ");
                write_i128(out, i128::from(align.get()));
            }
        }
        InstKind::Gep {
            flags,
            source_ty,
            ptr,
            indices,
        } => {
            out.push_str("getelementptr ");
            write_gep_flags(u32::from(*flags), out);
            write_type(out, &module.types, *source_ty);
            out.push_str(", ");
            write_operand(module, function, *ptr, cache, out);
            let print_all_types = indices.iter().any(|index| index.value.ty != ptr.ty);
            for index in indices {
                out.push_str(", ");
                if print_all_types {
                    write_operand(module, function, index.value, cache, out);
                } else {
                    write_value(module, function, index.value, cache, out);
                }
            }
        }
        InstKind::Call { tail, data } => {
            let CallData {
                ret_ty,
                fn_ty,
                callee,
                args,
                arg_attrs,
                fastmath,
                calling_conv,
                operand_bundles,
                ret_attrs,
                attrs,
                attr_group,
            } = &**data;
            write_call(
                module,
                function,
                *tail,
                "call",
                *ret_ty,
                *fn_ty,
                *callee,
                args,
                arg_attrs,
                *fastmath,
                *calling_conv,
                operand_bundles,
                ret_attrs,
                attrs,
                attr_group.and_then(|group| group_map.get(&group).copied()),
                group_map,
                cache,
                program_addrspace,
                out,
            );
            write_gc_relocate_comment(module, function, *callee, args, cache, out);
        }
        InstKind::CallBr {
            data,
            default_dest,
            indirect_dests,
        } => {
            let CallData {
                ret_ty,
                fn_ty,
                callee,
                args,
                arg_attrs,
                fastmath,
                calling_conv,
                operand_bundles,
                ret_attrs,
                attrs,
                attr_group,
            } = &**data;
            write_call(
                module,
                function,
                TailKind::None,
                "callbr",
                *ret_ty,
                *fn_ty,
                *callee,
                args,
                arg_attrs,
                *fastmath,
                *calling_conv,
                operand_bundles,
                ret_attrs,
                attrs,
                attr_group.and_then(|group| group_map.get(&group).copied()),
                group_map,
                cache,
                program_addrspace,
                out,
            );
            out.push_str("\n          to label %");
            write_block_label(out, module, function, *default_dest, positions);
            out.push_str(" [");
            for (index, destination) in indirect_dests.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                out.push_str("label %");
                write_block_label(out, module, function, *destination, positions);
            }
            out.push(']');
        }
        InstKind::Invoke {
            data,
            normal_dest,
            unwind_dest,
        } => {
            let CallData {
                ret_ty,
                fn_ty,
                callee,
                args,
                arg_attrs,
                fastmath,
                calling_conv,
                operand_bundles,
                ret_attrs,
                attrs,
                attr_group,
            } = &**data;
            write_call(
                module,
                function,
                TailKind::None,
                "invoke",
                *ret_ty,
                *fn_ty,
                *callee,
                args,
                arg_attrs,
                *fastmath,
                *calling_conv,
                operand_bundles,
                ret_attrs,
                attrs,
                attr_group.and_then(|group| group_map.get(&group).copied()),
                group_map,
                cache,
                program_addrspace,
                out,
            );
            out.push_str("\n          to label %");
            write_block_label(out, module, function, *normal_dest, positions);
            out.push_str(" unwind label %");
            write_block_label(out, module, function, *unwind_dest, positions);
        }
        InstKind::LandingPad {
            ty,
            cleanup,
            clauses,
        } => {
            out.push_str("landingpad ");
            write_type(out, &module.types, *ty);
            if *cleanup {
                out.push_str("\n          cleanup");
            }
            for (clause, value) in clauses {
                out.push_str(match clause {
                    LandingPadClause::Catch => "\n          catch ",
                    LandingPadClause::Filter => "\n          filter ",
                });
                write_operand(module, function, *value, cache, out);
            }
        }
        InstKind::Resume { value } => {
            out.push_str("resume ");
            write_operand(module, function, *value, cache, out);
        }
        InstKind::CatchSwitch { data } => {
            let parent_pad = &data.parent_pad;
            let handlers = &data.handlers;
            let unwind_dest = &data.unwind_dest;
            out.push_str("catchswitch ");
            write_parent_pad(module, function, *parent_pad, cache, out);
            out.push_str(" [");
            for (index, handler) in handlers.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str("label %");
                write_block_label(out, module, function, *handler, positions);
            }
            out.push(']');
            write_unwind_dest(module, function, *unwind_dest, positions, out);
        }
        InstKind::CatchPad { parent_pad, args } => {
            out.push_str("catchpad ");
            write_parent_pad(module, function, *parent_pad, cache, out);
            write_pad_args(module, function, args, cache, out);
        }
        InstKind::CleanupPad { parent_pad, args } => {
            out.push_str("cleanuppad ");
            write_parent_pad(module, function, *parent_pad, cache, out);
            write_pad_args(module, function, args, cache, out);
        }
        InstKind::CatchRet {
            catch_pad,
            successor,
        } => {
            out.push_str("catchret from ");
            write_value(module, function, *catch_pad, cache, out);
            out.push_str(" to label %");
            write_block_label(out, module, function, *successor, positions);
        }
        InstKind::CleanupRet {
            cleanup_pad,
            unwind_dest,
        } => {
            out.push_str("cleanupret from ");
            write_value(module, function, *cleanup_pad, cache, out);
            write_unwind_dest(module, function, *unwind_dest, positions, out);
        }
        InstKind::Phi { incoming, fastmath } => {
            out.push_str("phi");
            write_fastmath(*fastmath, out);
            out.push(' ');
            if let Some((first, _)) = incoming.first() {
                write_type(out, &module.types, first.ty);
                out.push(' ');
            } else if let Some(result) = result {
                write_type(out, &module.types, function.local_type(result));
                out.push(' ');
            }
            for (index, (value, block)) in incoming.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str("[ ");
                write_value(module, function, *value, cache, out);
                out.push_str(", %");
                write_block_label(out, module, function, *block, positions);
                out.push_str(" ]");
            }
        }
        InstKind::Select {
            cond,
            on_true,
            on_false,
            fastmath,
        } => {
            out.push_str("select");
            write_fastmath(*fastmath, out);
            out.push(' ');
            write_operand(module, function, *cond, cache, out);
            out.push_str(", ");
            write_operand(module, function, *on_true, cache, out);
            out.push_str(", ");
            write_operand(module, function, *on_false, cache, out);
        }
        InstKind::Cast {
            op,
            value,
            to,
            flags,
        } => {
            out.push_str(op.as_str());
            match *op {
                CastOp::Trunc => {
                    if *flags & 1 != 0 {
                        out.push_str(" nuw");
                    }
                    if *flags & 2 != 0 {
                        out.push_str(" nsw");
                    }
                }
                CastOp::ZExt => {
                    if *flags & 1 != 0 {
                        out.push_str(" nneg");
                    }
                }
                CastOp::UIToFP => {
                    write_fastmath(FastMath::from_bits(u64::from(*flags >> 1)), out);
                    if *flags & 1 != 0 {
                        out.push_str(" nneg");
                    }
                }
                op if op.is_fp_cast() => {
                    write_fastmath(FastMath::from_bits(u64::from(*flags)), out);
                }
                _ => {}
            }
            out.push(' ');
            write_operand(module, function, *value, cache, out);
            out.push_str(" to ");
            write_type(out, &module.types, *to);
        }
        InstKind::Ret { value } => {
            out.push_str("ret ");
            if let Some(value) = value {
                write_operand(module, function, *value, cache, out);
            } else {
                out.push_str("void");
            }
        }
        InstKind::Br { dest } => {
            out.push_str("br label %");
            write_block_label(out, module, function, *dest, positions);
        }
        InstKind::CondBr {
            cond,
            then_block,
            else_block,
        } => {
            out.push_str("br ");
            write_operand(module, function, *cond, cache, out);
            out.push_str(", ");
            out.push_str("label %");
            write_block_label(out, module, function, *then_block, positions);
            out.push_str(", label %");
            write_block_label(out, module, function, *else_block, positions);
        }
        InstKind::Switch {
            value,
            default,
            cases,
        } => {
            out.push_str("switch ");
            write_operand(module, function, *value, cache, out);
            out.push_str(", label %");
            write_block_label(out, module, function, *default, positions);
            out.push_str(" [");
            for (case, block) in cases {
                out.push_str("\n    ");
                let constant = module.constant(*case);
                write_type(out, &module.types, constant.ty);
                out.push(' ');
                write_constant_cached(module, *case, out, &mut cache.constants);
                out.push_str(", label %");
                write_block_label(out, module, function, *block, positions);
            }
            out.push_str("\n  ]");
        }
        InstKind::ExtractValue { aggregate, indices } => {
            out.push_str("extractvalue ");
            write_operand(module, function, *aggregate, cache, out);
            for index in indices.iter() {
                out.push_str(", ");
                write_i128(out, i128::from(*index));
            }
        }
        InstKind::InsertValue { data } => {
            let InsertValueData {
                aggregate,
                value,
                indices,
            } = &**data;
            out.push_str("insertvalue ");
            write_operand(module, function, *aggregate, cache, out);
            out.push_str(", ");
            write_operand(module, function, *value, cache, out);
            for index in indices.iter() {
                out.push_str(", ");
                write_i128(out, i128::from(*index));
            }
        }
        InstKind::ExtractElement { vector, index } => {
            out.push_str("extractelement ");
            write_operand(module, function, *vector, cache, out);
            out.push_str(", ");
            write_operand(module, function, *index, cache, out);
        }
        InstKind::InsertElement {
            vector,
            value,
            index,
        } => {
            out.push_str("insertelement ");
            write_operand(module, function, *vector, cache, out);
            out.push_str(", ");
            write_operand(module, function, *value, cache, out);
            out.push_str(", ");
            write_operand(module, function, *index, cache, out);
        }
        InstKind::ShuffleVector {
            first,
            second,
            mask,
        } => {
            out.push_str("shufflevector ");
            write_operand(module, function, *first, cache, out);
            out.push_str(", ");
            write_operand(module, function, *second, cache, out);
            out.push_str(", ");
            write_shuffle_mask(module, function, *mask, cache, out);
        }
        InstKind::Freeze { value } => {
            out.push_str("freeze ");
            write_operand(module, function, *value, cache, out);
        }
        InstKind::Fence {
            ordering,
            syncscope,
        } => {
            out.push_str("fence ");
            write_sync_scope(module, syncscope, out);
            out.push_str(ordering.as_str());
        }
        InstKind::VaArg { list, ty } => {
            out.push_str("va_arg ");
            write_operand(module, function, *list, cache, out);
            out.push_str(", ");
            write_type(out, &module.types, *ty);
        }
        InstKind::IndirectBr {
            address,
            destinations,
        } => {
            out.push_str("indirectbr ");
            write_operand(module, function, *address, cache, out);
            out.push_str(", [");
            for (index, destination) in destinations.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                out.push_str("label %");
                write_block_label(out, module, function, *destination, positions);
            }
            out.push(']');
        }
        InstKind::Unreachable => out.push_str("unreachable"),
    }
    // `!dbg` first, as C++ `getAllMetadata` orders attachments.
    let inst_metadata = function.inst_metadata.get(inst_id);
    if let Some(node) = inst_metadata.debug_loc {
        out.push_str(", !dbg ");
        write_metadata_operand(module, node, cache, out);
    }
    for attachment in by_kind(inst_metadata.metadata).iter() {
        out.push_str(", !");
        write_metadata_identifier(out, &attachment.kind);
        out.push(' ');
        write_metadata_operand(module, attachment.node, cache, out);
    }
}

fn fpclass_mask_names(mask: u128) -> String {
    const NAMES: [(u128, &str); 16] = [
        (1023, "all"),
        (3, "nan"),
        (1, "snan"),
        (2, "qnan"),
        (516, "inf"),
        (4, "ninf"),
        (512, "pinf"),
        (96, "zero"),
        (32, "nzero"),
        (64, "pzero"),
        (144, "sub"),
        (16, "nsub"),
        (128, "psub"),
        (264, "norm"),
        (8, "nnorm"),
        (256, "pnorm"),
    ];
    if mask == 0 {
        return "none".to_string();
    }
    let mut remaining = mask;
    let mut text = String::new();
    for (bits, name) in NAMES {
        if remaining & bits == bits {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(name);
            remaining &= !bits;
        }
    }
    text
}

fn pretty_arg_comment(
    module: &Module,
    callee: Operand,
    index: usize,
    arg: Operand,
) -> Option<String> {
    if index != 1 {
        return None;
    }
    let OperandKind::Function(id) = callee.kind() else {
        return None;
    };
    let name = module.name(module.functions[id].name);
    if !name.starts_with("llvm.is.fpclass.") {
        return None;
    }
    let OperandKind::Const(id) = arg.kind() else {
        return None;
    };
    let ConstKind::Int(mask) = module.constant(id).kind else {
        return None;
    };
    Some(format!("({})", fpclass_mask_names(mask)))
}

#[allow(clippy::too_many_arguments)]
fn write_call(
    module: &Module,
    function: &Function,
    tail: TailKind,
    mnemonic: &str,
    ret_ty: TypeId,
    fn_ty: TypeId,
    callee: Operand,
    args: &[Operand],
    arg_attrs: &[Arc<Vec<Attribute>>],
    fastmath: FastMath,
    calling_conv: u32,
    operand_bundles: &[OperandBundle],
    ret_attrs: &[Attribute],
    attrs: &[Attribute],
    attr_group: Option<u32>,
    group_map: &FastHashMap<u32, u32>,
    cache: &mut PrintCache,
    program_addrspace: u32,
    out: &mut Text,
) {
    out.push_str(tail.prefix());
    out.push_str(mnemonic);
    write_fastmath(fastmath, out);
    out.push(' ');
    write_optional_calling_conv(out, calling_conv);
    for attr in ret_attrs {
        write_attributes(out, module, &attr.0);
        out.push(' ');
    }
    let callee_addrspace = match callee.kind() {
        OperandKind::Function(id) => module.functions[id].addrspace,
        OperandKind::Global(id) => module.globals[id].addrspace,
        _ => match module.types.get(callee.ty) {
            crate::ty::Type::Pointer(addrspace) => *addrspace,
            _ => 0,
        },
    };
    if mnemonic != "callbr" && (callee_addrspace != 0 || program_addrspace != 0) {
        out.push_str("addrspace(");
        write_u64(out, u64::from(callee_addrspace));
        out.push_str(") ");
    }
    let ty = match module.types.get(fn_ty) {
        Type::Function { varargs: true, .. } => fn_ty,
        _ => ret_ty,
    };
    write_type_cached(out, &module.types, ty, cache);
    out.push(' ');
    write_callee(module, function, callee, cache, out);
    out.push('(');
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        if let Some(comment) = pretty_arg_comment(module, callee, index, *arg) {
            out.push_str("/* ");
            out.push_str(&comment);
            out.push_str(" */ ");
        }
        write_type_cached(out, &module.types, arg.ty, cache);
        out.push(' ');
        if let Some(attrs) = arg_attrs.get(index) {
            for attr in attrs.iter() {
                write_attributes(out, module, &attr.0);
                out.push(' ');
            }
        }
        write_value(module, function, *arg, cache, out);
    }
    if tail == TailKind::MustTail
        && matches!(
            module.types.get(function.ty),
            Type::Function { varargs: true, .. }
        )
    {
        if !args.is_empty() {
            out.push_str(", ");
        }
        out.push_str("...");
    }
    out.push(')');
    if let Some(group) = attr_group {
        out.push_str(" #");
        write_u64(out, u64::from(group));
    } else {
        for attr in attrs.iter() {
            out.push(' ');
            if let Some(raw) = parse_group_ref(&attr.0) {
                if let Some(group) = group_map.get(&raw) {
                    out.push('#');
                    write_u64(out, u64::from(*group));
                }
            } else {
                write_attributes(out, module, &attr.0);
            }
        }
    }
    if !operand_bundles.is_empty() {
        out.push_str(" [ ");
        for (index, bundle) in operand_bundles.iter().enumerate() {
            if out.is_full() {
                break;
            }
            if index > 0 {
                out.push_str(", ");
            }
            write_quoted_bytes(out, &encode_name_bytes(&bundle.tag));
            out.push('(');
            for (position, input) in bundle.inputs.iter().enumerate() {
                if position > 0 {
                    out.push_str(", ");
                }
                write_type_cached(out, &module.types, input.ty, cache);
                out.push(' ');
                write_value(module, function, *input, cache, out);
            }
            out.push(')');
        }
        out.push_str(" ]");
    }
}

fn write_sync_scope(module: &Module, syncscope: &SyncScope, out: &mut Text) {
    match syncscope {
        SyncScope::System => {}
        SyncScope::SingleThread => out.push_str("syncscope(\"singlethread\") "),
        SyncScope::Custom(index) => {
            let name = module.sync_scope_name(*index).unwrap_or("");
            out.push_str("syncscope(");
            write_quoted_bytes(out, &encode_name_bytes(name));
            out.push_str(") ");
        }
    }
}

fn write_gep_flags(flags: u32, out: &mut Text) {
    if flags & 0b001 != 0 {
        out.push_str("inbounds ");
    } else if flags & 0b010 != 0 {
        out.push_str("nusw ");
    }
    if flags & 0b100 != 0 {
        out.push_str("nuw ");
    }
}

fn write_callee(
    module: &Module,
    function: &Function,
    operand: Operand,
    cache: &mut PrintCache,
    out: &mut Text,
) {
    match operand.kind() {
        OperandKind::Function(id) => {
            out.push('@');
            write_function_name(out, module, id);
        }
        OperandKind::Global(id) => {
            out.push('@');
            write_global_name(out, module, id);
        }
        OperandKind::Local(id) => {
            out.push('%');
            write_local_name(out, module, function, id);
        }
        OperandKind::Const(id) => write_constant_cached(module, id, out, &mut cache.constants),
        OperandKind::Metadata(id) => write_metadata_operand(module, id, cache, out),
    }
}

fn write_metadata_operand(module: &Module, id: MetadataId, cache: &mut PrintCache, out: &mut Text) {
    match cache.metadata_ids.get(&id) {
        Some(number) => {
            out.push('!');
            write_u64(out, u64::from(*number));
        }
        None => write_metadata_inline(module, id, &cache.metadata_ids, out),
    }
}

fn write_parent_pad(
    module: &Module,
    function: &Function,
    parent_pad: Option<Operand>,
    cache: &mut PrintCache,
    out: &mut Text,
) {
    out.push_str("within ");
    match parent_pad {
        Some(parent_pad) => write_value(module, function, parent_pad, cache, out),
        None => out.push_str("none"),
    }
}

fn write_unwind_dest(
    module: &Module,
    function: &Function,
    unwind_dest: Option<BlockId>,
    positions: &[Option<usize>],
    out: &mut Text,
) {
    out.push_str(" unwind ");
    match unwind_dest {
        Some(dest) => {
            out.push_str("label %");
            write_block_label(out, module, function, dest, positions);
        }
        None => out.push_str("to caller"),
    }
}

fn write_pad_args(
    module: &Module,
    function: &Function,
    args: &[Operand],
    cache: &mut PrintCache,
    out: &mut Text,
) {
    out.push_str(" [");
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        write_operand(module, function, *arg, cache, out);
    }
    out.push(']');
}

/// Writes a type as [`write_type`] does, and keeps its text for the next time.
/// Lists of operands call this for each of them.
fn write_type_cached(out: &mut Text, table: &TypeTable, id: TypeId, cache: &mut PrintCache) {
    if out.is_full() {
        return;
    }
    if let Some(text) = cache.types.get(&id) {
        out.push_str(text);
        return;
    }
    let start = out.len();
    write_type(out, table, id);
    // The type may have lost its end if the text is full.
    if !out.is_full() {
        let text = out[start..].to_string();
        cache.types.insert(id, text);
    }
}

fn write_operand(
    module: &Module,
    function: &Function,
    operand: Operand,
    cache: &mut PrintCache,
    out: &mut Text,
) {
    write_type_cached(out, &module.types, operand.ty, cache);
    out.push(' ');
    write_value(module, function, operand, cache, out);
}

fn write_gc_relocate_comment(
    module: &Module,
    function: &Function,
    callee: Operand,
    args: &[Operand],
    cache: &mut PrintCache,
    out: &mut Text,
) {
    let OperandKind::Function(id) = callee.kind() else {
        return;
    };
    let name = module.name(module.functions[id].name);
    if !name.starts_with("llvm.experimental.gc.relocate.") || args.len() < 3 {
        return;
    }
    let (Some(base_index), Some(derived_index)) = (
        constant_index(module, args[1]),
        constant_index(module, args[2]),
    ) else {
        return;
    };
    let Some(statepoint) = statepoint_for_token(function, args[0], cache) else {
        let undef = matches!(
            args[0].kind(),
            OperandKind::Const(id)
                if matches!(
                    module.constant(id).kind,
                    ConstKind::Null | ConstKind::Undef | ConstKind::Poison
                )
        );
        out.push_str(if undef {
            " ; (undef, undef)"
        } else {
            " ; (invalid, invalid)"
        });
        return;
    };
    let bundle = statepoint
        .operand_bundles
        .iter()
        .find(|bundle| bundle.tag == "gc-live");
    let mut resolve = |index: i64, out: &mut Text| {
        if index < 0 {
            out.push_str("invalid");
            return;
        }
        let index = index as usize;
        if let Some(bundle) = bundle {
            if index > bundle.inputs.len() {
                out.push_str("invalid");
            } else if let Some(value) = bundle.inputs.get(index) {
                write_value(module, function, *value, cache, out);
            } else {
                write_value(module, function, statepoint.callee, cache, out);
            }
        } else if let Some(value) = statepoint.args.get(index) {
            write_value(module, function, *value, cache, out);
        } else {
            out.push_str("invalid");
        }
    };
    out.push_str(" ; (");
    resolve(base_index, out);
    out.push_str(", ");
    resolve(derived_index, out);
    out.push(')');
}

fn constant_index(module: &Module, operand: Operand) -> Option<i64> {
    let OperandKind::Const(id) = operand.kind() else {
        return None;
    };
    match module.constant(id).kind {
        ConstKind::Int(value) => Some(i64::from(value as u32 as i32)),
        _ => None,
    }
}

fn is_statepoint(module: &Module, data: &CallData) -> bool {
    let OperandKind::Function(id) = data.callee.kind() else {
        return false;
    };
    module
        .name(module.functions[id].name)
        .starts_with("llvm.experimental.gc.statepoint.")
}

fn statepoint_for_token<'a>(
    function: &'a Function,
    token: Operand,
    cache: &PrintCache,
) -> Option<&'a CallData> {
    let OperandKind::Local(local) = token.kind() else {
        return None;
    };
    let inst_id = *cache.statepoints.get(&local)?;
    match &function.insts[inst_id].kind {
        InstKind::Call { data, .. } | InstKind::Invoke { data, .. } => Some(data),
        _ => None,
    }
}

fn write_value(
    module: &Module,
    function: &Function,
    operand: Operand,
    cache: &mut PrintCache,
    out: &mut Text,
) {
    match operand.kind() {
        OperandKind::Local(id) => {
            out.push('%');
            write_local_name(out, module, function, id);
        }
        OperandKind::Const(id) => write_constant_cached(module, id, out, &mut cache.constants),
        OperandKind::Global(id) => {
            out.push('@');
            write_global_name(out, module, id);
        }
        OperandKind::Function(id) => {
            out.push('@');
            write_function_name(out, module, id);
        }
        OperandKind::Metadata(id) => write_metadata_operand(module, id, cache, out),
    }
}

fn write_shuffle_mask(
    module: &Module,
    function: &Function,
    operand: Operand,
    cache: &mut PrintCache,
    out: &mut Text,
) {
    let Type::Vector {
        scalable: false,
        elem,
        len,
    } = module.types.get(operand.ty)
    else {
        write_operand(module, function, operand, cache, out);
        return;
    };
    let OperandKind::Const(id) = operand.kind() else {
        write_operand(module, function, operand, cache, out);
        return;
    };
    let constant = module.constant(id);
    let print_elements = |out: &mut Text, values: &[ConstId], cache: &mut ConstantCache| {
        write_type(out, &module.types, operand.ty);
        out.push_str(" <");
        for (index, value) in values.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            write_type(out, &module.types, module.constant(*value).ty);
            out.push(' ');
            // C++ keeps no more of the mask than the lane numbers.
            if matches!(module.constant(*value).kind, ConstKind::Undef) {
                out.push_str("poison");
            } else {
                write_constant_cached(module, *value, out, cache);
            }
        }
        out.push('>');
    };
    match &constant.kind {
        ConstKind::Undef | ConstKind::Poison => {
            write_type(out, &module.types, operand.ty);
            out.push_str(" poison");
        }
        ConstKind::Aggregate(values)
            if values.iter().all(|value| {
                matches!(
                    module.constant(*value).kind,
                    ConstKind::Undef | ConstKind::Poison
                )
            }) =>
        {
            write_type(out, &module.types, operand.ty);
            out.push_str(" poison");
        }
        ConstKind::Aggregate(values)
            if !values.is_empty() && !cache.constants.is_zero(module, id) =>
        {
            print_elements(out, values, &mut cache.constants);
        }
        ConstKind::Int(value) => {
            write_type(out, &module.types, operand.ty);
            out.push_str(" <");
            for index in 0..*len {
                if out.is_full() {
                    break;
                }
                if index > 0 {
                    out.push_str(", ");
                }
                write_type(out, &module.types, *elem);
                out.push(' ');
                write_scalar_int(module, *elem, *value, out);
            }
            out.push('>');
        }
        _ => write_operand(module, function, operand, cache, out),
    }
}

/// What printing a module computes once and reuses for every value: the
/// metadata numbering, and what printing constants caches.
struct PrintCache<'a> {
    metadata_ids: MetadataNumbers,
    /// Type text by id: one function signature or struct literal is printed
    /// once per operand otherwise.
    types: FastHashMap<TypeId, String>,
    constants: ConstantCache,
    /// The statepoint that defines each gc token and landingpad result of
    /// the function being printed, so a gc.relocate comment costs O(1).
    statepoints: FastHashMap<LocalId, InstId>,
    /// Block use-list orders grouped by function, so printing a function does
    /// not scan every order in the module.
    use_list_orders: FastHashMap<FuncId, Vec<UseListOrder>>,
    /// The parts whose text `dump_texts` collects.
    capture: Option<&'a mut Capture>,
}

/// The number of each metadata node that has one, and what printing the
/// constants in metadata caches: many nodes may share a constant.
#[derive(Default)]
struct MetadataNumbers {
    numbers: FastHashMap<MetadataId, u32>,
    constants: RefCell<ConstantCache>,
}

impl MetadataNumbers {
    #[inline]
    fn get(&self, id: &MetadataId) -> Option<&u32> {
        self.numbers.get(id)
    }
}

/// What printing constants computes once per module, because many users,
/// or many elements of one aggregate, may share a constant.
#[derive(Default)]
struct ConstantCache {
    /// The slot of each block of a function that a `blockaddress` names.
    block_slots: FastHashMap<FuncId, Vec<Option<usize>>>,
    /// The form of each aggregate printed so far. C++ keeps the same answer
    /// in the constant: an all-zero aggregate is a `ConstantAggregateZero`,
    /// and a `ConstantDataVector` caches whether it is a splat.
    aggregate_forms: FastHashMap<ConstId, AggregateForm>,
}

/// Whether an aggregate prints in a short form: its elements are all zero
/// (`zeroinitializer`, unless it has none), or it is a vector whose elements
/// are all equal (a splat).
#[derive(Clone, Copy)]
struct AggregateForm {
    zero: bool,
    uniform_vector: bool,
}

impl ConstantCache {
    /// The form of aggregate `id`, found once per constant: shared nested
    /// aggregates are each scanned once, not once per path that reaches them.
    fn aggregate_form(&mut self, module: &Module, id: ConstId) -> AggregateForm {
        if let Some(form) = self.aggregate_forms.get(&id) {
            return *form;
        }
        let constant = module.constant(id);
        let ConstKind::Aggregate(elems) = &constant.kind else {
            let form = AggregateForm {
                zero: is_zero_scalar(module, id),
                uniform_vector: false,
            };
            self.aggregate_forms.insert(id, form);
            return form;
        };
        if !elems
            .iter()
            .any(|elem| matches!(module.constant(*elem).kind, ConstKind::Aggregate(_)))
        {
            let zero = elems.iter().all(|elem| is_zero_scalar(module, *elem));
            let uniform_vector = !elems.is_empty()
                && matches!(module.types.get(constant.ty), Type::Vector { .. })
                && {
                    let first_kind = &module.constant(elems[0]).kind;
                    elems
                        .iter()
                        .all(|elem| module.constant(*elem).kind == *first_kind)
                };
            let form = AggregateForm {
                zero,
                uniform_vector,
            };
            self.aggregate_forms.insert(id, form);
            return form;
        }
        let mut entered = FastHashSet::default();
        let mut stack = vec![(id, false)];
        while let Some((id, expanded)) = stack.pop() {
            if self.aggregate_forms.contains_key(&id) {
                continue;
            }
            let constant = module.constant(id);
            let ConstKind::Aggregate(elems) = &constant.kind else {
                let form = AggregateForm {
                    zero: is_zero_scalar(module, id),
                    uniform_vector: false,
                };
                self.aggregate_forms.insert(id, form);
                continue;
            };
            if expanded {
                let zero = elems.iter().all(|elem| match module.constant(*elem).kind {
                    ConstKind::Aggregate(_) => {
                        self.aggregate_forms.get(elem).is_some_and(|form| form.zero)
                    }
                    _ => is_zero_scalar(module, *elem),
                });
                let uniform_vector = !elems.is_empty()
                    && matches!(module.types.get(constant.ty), Type::Vector { .. })
                    && {
                        let first_kind = &module.constant(elems[0]).kind;
                        elems
                            .iter()
                            .all(|elem| module.constant(*elem).kind == *first_kind)
                    };
                self.aggregate_forms.insert(
                    id,
                    AggregateForm {
                        zero,
                        uniform_vector,
                    },
                );
                continue;
            }
            if !entered.insert(id) {
                continue;
            }
            stack.push((id, true));
            for elem in elems.iter().rev() {
                if matches!(module.constant(*elem).kind, ConstKind::Aggregate(_))
                    && !self.aggregate_forms.contains_key(elem)
                {
                    stack.push((*elem, false));
                }
            }
        }
        self.aggregate_forms[&id]
    }

    /// Whether `id` is all zero, with each aggregate's answer kept.
    fn is_zero(&mut self, module: &Module, id: ConstId) -> bool {
        match module.constant(id).kind {
            ConstKind::Aggregate(_) => self.aggregate_form(module, id).zero,
            _ => is_zero_scalar(module, id),
        }
    }
}

enum ConstantTask {
    Constant(ConstId),
    Operand(Operand),
    TypedOperand(TypeId, Operand),
    Type(TypeId),
    Text(&'static str),
    Char(char),
}

fn write_constant(module: &Module, id: ConstId, out: &mut Text) {
    write_constant_iter(module, id, out, &mut ConstantCache::default());
}

fn write_constant_iter(module: &Module, id: ConstId, out: &mut Text, cache: &mut ConstantCache) {
    if !matches!(
        module.constant(id).kind,
        ConstKind::Aggregate(_) | ConstKind::Expr(_)
    ) {
        write_constant_cached(module, id, out, cache);
        return;
    }
    let mut tasks = vec![ConstantTask::Constant(id)];
    while !out.is_full()
        && let Some(task) = tasks.pop()
    {
        match task {
            ConstantTask::Type(ty) => write_type(out, &module.types, ty),
            ConstantTask::Text(text) => out.push_str(text),
            ConstantTask::Char(ch) => out.push(ch),
            ConstantTask::Operand(operand) => match operand.kind() {
                OperandKind::Const(id) => tasks.push(ConstantTask::Constant(id)),
                OperandKind::Global(id) => {
                    out.push('@');
                    write_global_name(out, module, id);
                }
                OperandKind::Function(id) => {
                    out.push('@');
                    write_function_name(out, module, id);
                }
                OperandKind::Local(_) => out.push_str("%<local>"),
                OperandKind::Metadata(id) => {
                    write_metadata_inline(module, id, &MetadataNumbers::default(), out)
                }
            },
            ConstantTask::TypedOperand(ty, operand) => {
                write_type(out, &module.types, ty);
                out.push(' ');
                tasks.push(ConstantTask::Operand(operand));
            }
            ConstantTask::Constant(id) => {
                let constant = module.constant(id);
                let ConstKind::Aggregate(elems) = &constant.kind else {
                    if let ConstKind::Expr(expr) = &constant.kind {
                        schedule_const_expr(module, constant.ty, expr, out, &mut tasks);
                    } else {
                        write_constant_cached(module, id, out, cache);
                    }
                    continue;
                };
                let form = cache.aggregate_form(module, id);
                if !elems.is_empty() && form.zero {
                    out.push_str("zeroinitializer");
                    continue;
                }
                if let Type::Array { elem, .. } = module.types.get(constant.ty)
                    && matches!(module.types.get(*elem), Type::Int(8) | Type::Byte(8))
                    && let Some(bytes) = byte_array_bytes(module, elems)
                {
                    out.push('c');
                    write_quoted_bytes(out, &bytes);
                    continue;
                }
                // `ConstantVector::getSplatValue`, of which only a number or a
                // null pointer is written so.
                if form.uniform_vector {
                    let first = elems[0];
                    match module.constant(first).kind {
                        ConstKind::Int(0) | ConstKind::Float(0) => {
                            out.push_str("zeroinitializer");
                            continue;
                        }
                        ConstKind::Int(_)
                        | ConstKind::Float(_)
                        | ConstKind::Float128(_)
                        | ConstKind::Null => {
                            out.push_str("splat (");
                            write_type(out, &module.types, module.constant(first).ty);
                            out.push(' ');
                            tasks.push(ConstantTask::Char(')'));
                            tasks.push(ConstantTask::Constant(first));
                            continue;
                        }
                        _ => {}
                    }
                }
                let (open, close, padded) = match module.types.get(constant.ty) {
                    Type::Array { .. } => ("[", "]", false),
                    Type::Vector { .. } => ("<", ">", false),
                    Type::Struct { packed: true, .. } => ("<{", "}>", true),
                    Type::Struct { .. } => ("{", "}", true),
                    _ => ("[", "]", false),
                };
                out.push_str(open);
                if padded && !elems.is_empty() {
                    out.push(' ');
                }
                tasks.push(ConstantTask::Text(close));
                if padded && !elems.is_empty() {
                    tasks.push(ConstantTask::Char(' '));
                }
                for (index, elem) in elems.iter().enumerate().rev() {
                    tasks.push(ConstantTask::Constant(*elem));
                    tasks.push(ConstantTask::Char(' '));
                    tasks.push(ConstantTask::Type(module.constant(*elem).ty));
                    if index > 0 {
                        tasks.push(ConstantTask::Text(", "));
                    }
                }
            }
        }
    }
}

fn schedule_const_expr(
    module: &Module,
    result_ty: TypeId,
    expr: &ConstExpr,
    out: &mut Text,
    tasks: &mut Vec<ConstantTask>,
) {
    match expr {
        ConstExpr::Gep(gep) => {
            let GepExpr {
                flags,
                inrange,
                source_ty,
                ptr,
                indices,
            } = &**gep;
            out.push_str("getelementptr ");
            write_gep_flags(*flags, out);
            if let Some((lower, upper)) = inrange {
                out.push_str("inrange(");
                write_i128(out, *lower);
                out.push_str(", ");
                write_i128(out, *upper);
                out.push_str(") ");
            }
            out.push('(');
            write_type(out, &module.types, *source_ty);
            out.push_str(", ");
            tasks.push(ConstantTask::Char(')'));
            for index in indices.iter().rev() {
                tasks.push(ConstantTask::Operand(index.value));
                tasks.push(ConstantTask::Char(' '));
                tasks.push(ConstantTask::Type(index.ty));
                tasks.push(ConstantTask::Text(", "));
            }
            tasks.push(ConstantTask::TypedOperand(ptr.ty, *ptr));
        }
        ConstExpr::Unary { op, value } => {
            out.push_str(match op {
                0 => "fneg (",
                _ => "unop (",
            });
            tasks.push(ConstantTask::Char(')'));
            tasks.push(ConstantTask::TypedOperand(value.ty, *value));
        }
        ConstExpr::Select {
            cond,
            true_value,
            false_value,
        } => {
            out.push_str("select (");
            tasks.push(ConstantTask::Char(')'));
            tasks.push(ConstantTask::TypedOperand(false_value.ty, *false_value));
            tasks.push(ConstantTask::Text(", "));
            tasks.push(ConstantTask::TypedOperand(true_value.ty, *true_value));
            tasks.push(ConstantTask::Text(", "));
            tasks.push(ConstantTask::TypedOperand(cond.ty, *cond));
        }
        ConstExpr::Cmp {
            pred,
            is_float,
            lhs,
            rhs,
        } => {
            if *is_float {
                out.push_str("fcmp ");
                out.push_str(
                    FcmpPred::from_code(u64::from(*pred)).map_or("false", FcmpPred::as_str),
                );
            } else {
                out.push_str("icmp ");
                out.push_str(IcmpPred::from_code(u64::from(*pred)).map_or("eq", IcmpPred::as_str));
            }
            out.push_str(" (");
            tasks.push(ConstantTask::Char(')'));
            tasks.push(ConstantTask::TypedOperand(rhs.ty, *rhs));
            tasks.push(ConstantTask::Text(", "));
            tasks.push(ConstantTask::TypedOperand(lhs.ty, *lhs));
        }
        ConstExpr::Cast { op, value } => {
            out.push_str(op.as_str());
            out.push_str(" (");
            tasks.push(ConstantTask::Char(')'));
            tasks.push(ConstantTask::Type(result_ty));
            tasks.push(ConstantTask::Text(" to "));
            tasks.push(ConstantTask::TypedOperand(value.ty, *value));
        }
        ConstExpr::DsoLocalEquivalent { value } => {
            out.push_str("dso_local_equivalent ");
            tasks.push(ConstantTask::Operand(*value));
        }
        ConstExpr::NoCfi { value } => {
            out.push_str("no_cfi ");
            tasks.push(ConstantTask::Operand(*value));
        }
        ConstExpr::InsertElement {
            vector,
            value,
            index,
        } => {
            out.push_str("insertelement (");
            tasks.push(ConstantTask::Char(')'));
            tasks.push(ConstantTask::TypedOperand(index.ty, *index));
            tasks.push(ConstantTask::Text(", "));
            tasks.push(ConstantTask::TypedOperand(value.ty, *value));
            tasks.push(ConstantTask::Text(", "));
            tasks.push(ConstantTask::TypedOperand(vector.ty, *vector));
        }
        ConstExpr::ExtractElement { vector, index } => {
            out.push_str("extractelement (");
            tasks.push(ConstantTask::Char(')'));
            tasks.push(ConstantTask::TypedOperand(index.ty, *index));
            tasks.push(ConstantTask::Text(", "));
            tasks.push(ConstantTask::TypedOperand(vector.ty, *vector));
        }
        ConstExpr::ShuffleVector { lhs, rhs, mask } => {
            if let Some((value_ty, value)) =
                scalable_splat_value(module, result_ty, *lhs, *rhs, *mask)
            {
                out.push_str("splat (");
                write_type(out, &module.types, value_ty);
                out.push(' ');
                tasks.push(ConstantTask::Char(')'));
                tasks.push(ConstantTask::Constant(value));
                return;
            }
            out.push_str("shufflevector (");
            tasks.push(ConstantTask::Char(')'));
            tasks.push(ConstantTask::TypedOperand(mask.ty, *mask));
            tasks.push(ConstantTask::Text(", "));
            tasks.push(ConstantTask::TypedOperand(rhs.ty, *rhs));
            tasks.push(ConstantTask::Text(", "));
            tasks.push(ConstantTask::TypedOperand(lhs.ty, *lhs));
        }
        ConstExpr::Ptrauth { operands } => {
            out.push_str("ptrauth (");
            let has_deact = operands.len() > 4
                && !operand_is_null(module, operands[4])
                && operand_is_global_value(module, operands[4]);
            let has_addr =
                has_deact || (operands.len() > 3 && !operand_is_null(module, operands[3]));
            let has_disc =
                operands.len() > 2 && (has_addr || !operand_is_zero(module, operands[2]));
            let shown = 2 + usize::from(has_disc) + usize::from(has_addr) + usize::from(has_deact);
            tasks.push(ConstantTask::Char(')'));
            for (index, operand) in operands.iter().take(shown).enumerate().rev() {
                tasks.push(ConstantTask::TypedOperand(operand.ty, *operand));
                if index > 0 {
                    tasks.push(ConstantTask::Text(", "));
                }
            }
        }
        ConstExpr::Binary {
            op,
            lhs,
            rhs,
            flags,
        } => {
            out.push_str(op.as_str());
            if flags & 1 != 0 {
                out.push_str(
                    if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Shl) {
                        " nuw"
                    } else {
                        " exact"
                    },
                );
            }
            if flags & 2 != 0 {
                out.push_str(" nsw");
            }
            out.push_str(" (");
            tasks.push(ConstantTask::Char(')'));
            tasks.push(ConstantTask::TypedOperand(rhs.ty, *rhs));
            tasks.push(ConstantTask::Text(", "));
            tasks.push(ConstantTask::TypedOperand(lhs.ty, *lhs));
        }
    }
}

fn write_constant_cached(module: &Module, id: ConstId, out: &mut Text, cache: &mut ConstantCache) {
    if out.is_full() {
        return;
    }
    let constant: &Constant = module.constant(id);
    match &constant.kind {
        ConstKind::Int(value) => {
            if let Type::Vector { elem, .. } = module.types.get(constant.ty) {
                write_splat_scalar_int(module, *elem, *value, out);
                return;
            }
            write_scalar_int(module, constant.ty, *value, out);
        }
        ConstKind::Float(bits) => {
            if let Type::Vector { elem, .. } = module.types.get(constant.ty) {
                out.push_str("splat (");
                write_type(out, &module.types, *elem);
                out.push(' ');
                write_float(module, *elem, *bits, out);
                out.push(')');
                return;
            }
            write_float(module, constant.ty, *bits, out)
        }
        ConstKind::Float128(bits) => {
            if let Type::Vector { elem, .. } = module.types.get(constant.ty) {
                out.push_str("splat (");
                write_type(out, &module.types, *elem);
                out.push(' ');
                write_float128(module, *elem, *bits, out);
                out.push(')');
                return;
            }
            write_float128(module, constant.ty, *bits, out)
        }
        ConstKind::Null => match module.types.get(constant.ty) {
            Type::Token => out.push_str("none"),
            Type::Vector { elem, .. } => {
                out.push_str("splat (");
                write_type(out, &module.types, *elem);
                out.push_str(" null)");
            }
            _ => out.push_str("null"),
        },
        ConstKind::Undef => out.push_str("undef"),
        ConstKind::Poison => out.push_str("poison"),
        ConstKind::ZeroInitializer => out.push_str("zeroinitializer"),
        ConstKind::String(bytes) => {
            out.push('c');
            write_quoted_bytes(out, bytes);
        }
        ConstKind::Expr(_) => write_constant_iter(module, id, out, cache),
        ConstKind::Global(id) => {
            out.push('@');
            write_global_name(out, module, *id);
        }
        ConstKind::Function(id) => {
            out.push('@');
            write_function_name(out, module, *id);
        }
        ConstKind::BlockAddress { function, block } => {
            out.push_str("blockaddress(@");
            write_function_name(out, module, *function);
            out.push_str(", %");
            if let Some(target) = module.functions.try_get(*function)
                && target.blocks.try_get(*block).is_some()
            {
                let positions = cache
                    .block_slots
                    .entry(*function)
                    .or_insert_with(|| block_slot_numbers(target));
                write_block_label(out, module, target, *block, positions);
            } else {
                out.push_str("<invalid-block>");
            }
            out.push(')');
        }
        ConstKind::InlineAsm(data) => {
            let InlineAsmData {
                asm,
                constraints,
                sideeffect,
                alignstack,
                inteldialect,
                unwind,
                ..
            } = &**data;
            out.push_str("asm");
            if *sideeffect {
                out.push_str(" sideeffect");
            }
            if *alignstack {
                out.push_str(" alignstack");
            }
            if *inteldialect {
                out.push_str(" inteldialect");
            }
            if *unwind {
                out.push_str(" unwind");
            }
            out.push(' ');
            write_quoted_bytes(out, asm);
            out.push_str(", ");
            write_quoted_bytes(out, constraints);
        }
        ConstKind::Aggregate(_) => write_constant_iter(module, id, out, cache),
    }
}

fn operand_is_zero(module: &Module, operand: Operand) -> bool {
    matches!(
        operand.kind(),
        OperandKind::Const(id) if matches!(module.constant(id).kind, ConstKind::Int(0))
    )
}

fn operand_is_global_value(module: &Module, operand: Operand) -> bool {
    matches!(
        operand.kind(),
        OperandKind::Global(_) | OperandKind::Function(_)
    ) || matches!(
        operand.kind(),
        OperandKind::Const(id)
            if matches!(
                module.constant(id).kind,
                crate::constant::ConstKind::Global(_) | crate::constant::ConstKind::Function(_)
            )
    )
}

fn operand_is_null(module: &Module, operand: Operand) -> bool {
    matches!(
        operand.kind(),
        OperandKind::Const(id) if matches!(module.constant(id).kind, ConstKind::Null)
    )
}

fn scalable_splat_value(
    module: &Module,
    result_ty: TypeId,
    lhs: Operand,
    rhs: Operand,
    mask: Operand,
) -> Option<(TypeId, ConstId)> {
    if !matches!(
        module.types.get(result_ty),
        Type::Vector { scalable: true, .. }
    ) {
        return None;
    }
    let Type::Vector { elem, .. } = module.types.get(result_ty) else {
        return None;
    };
    // LLVM only folds scalable splats back for non-pointer element types.
    if matches!(module.types.get(*elem), Type::Pointer(_)) {
        return None;
    }
    let OperandKind::Const(lhs_id) = lhs.kind() else {
        return None;
    };
    let (vector, value, index) = match &module.constant(lhs_id).kind {
        ConstKind::Expr(ConstExpr::InsertElement {
            vector,
            value,
            index,
        }) => (*vector, *value, *index),
        _ => return None,
    };
    let OperandKind::Const(vector_id) = vector.kind() else {
        return None;
    };
    if !matches!(module.constant(vector_id).kind, ConstKind::Poison) {
        return None;
    }
    let OperandKind::Const(index_id) = index.kind() else {
        return None;
    };
    if !matches!(
        module.constant(index_id).kind,
        ConstKind::Int(0) | ConstKind::ZeroInitializer
    ) {
        return None;
    }
    let OperandKind::Const(rhs_id) = rhs.kind() else {
        return None;
    };
    if !matches!(module.constant(rhs_id).kind, ConstKind::Poison) {
        return None;
    }
    let OperandKind::Const(mask_id) = mask.kind() else {
        return None;
    };
    let mask_is_zero = match &module.constant(mask_id).kind {
        ConstKind::ZeroInitializer => true,
        ConstKind::Aggregate(elements) => elements
            .iter()
            .all(|element| matches!(module.constant(*element).kind, ConstKind::Int(0))),
        _ => false,
    };
    if !mask_is_zero {
        return None;
    }
    let OperandKind::Const(value_id) = value.kind() else {
        return None;
    };
    // LLVM writes only a splat of a number like this.
    let value = module.constant(value_id);
    matches!(
        value.kind,
        ConstKind::Int(_) | ConstKind::Float(_) | ConstKind::Float128(_)
    )
    .then_some((value.ty, value_id))
}

/// Whether a constant that is not an aggregate is zero.
fn is_zero_scalar(module: &Module, id: ConstId) -> bool {
    matches!(
        module.constant(id).kind,
        ConstKind::Int(0)
            | ConstKind::Null
            | ConstKind::ZeroInitializer
            | ConstKind::Float(0)
            | ConstKind::Float128(0)
    )
}

fn byte_array_bytes(module: &Module, elems: &[ConstId]) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(elems.len());
    for elem in elems {
        let ConstKind::Int(value) = module.constant(*elem).kind else {
            return None;
        };
        bytes.push(u8::try_from(value).ok()?);
    }
    Some(bytes)
}

fn write_scalar_int(module: &Module, ty: TypeId, value: u128, out: &mut Text) {
    let bits = module.types.get(ty).int_bits().unwrap_or(32);
    if matches!(module.types.get(ty), Type::Int(1)) {
        out.push_str(if value & 1 == 1 { "true" } else { "false" });
    } else {
        let masked = if bits >= 128 {
            value
        } else {
            value & ((1u128 << bits) - 1)
        };
        let signed = if bits >= 128 {
            masked as i128
        } else {
            let shift = 128 - bits;
            ((masked << shift) as i128) >> shift
        };
        write_i128(out, signed);
    }
}

fn write_splat_scalar_int(module: &Module, elem: TypeId, value: u128, out: &mut Text) {
    out.push_str("splat (");
    write_type(out, &module.types, elem);
    out.push(' ');
    write_scalar_int(module, elem, value, out);
    out.push(')');
}

fn write_float(module: &Module, ty: TypeId, bits: u64, out: &mut Text) {
    let kind = match module.types.get(ty) {
        Type::Float(kind) => *kind,
        _ => FloatKind::Double,
    };
    if let Some(text) = crate::float::format_special(u128::from(bits), kind) {
        out.push_str(&text);
        return;
    }
    // Decimal when the text reads back as the same value, as in C++. Six
    // digits always read back as the same half or bfloat.
    let decimal = |bits: u64| crate::float::decimal_text(u128::from(bits), kind);
    match kind {
        FloatKind::Half | FloatKind::BFloat => {
            let bits = bits & 0xffff;
            if let Some(text) = decimal(bits) {
                out.push_str(&text);
            } else {
                let _ = write!(out, "f0x{:04X}", bits);
            }
        }
        FloatKind::Float => {
            let bits = bits as u32;
            if let Some(text) = decimal(u64::from(bits))
                && text
                    .parse::<f32>()
                    .is_ok_and(|value| value.to_bits() == bits)
            {
                out.push_str(&text);
            } else {
                let _ = write!(out, "f0x{bits:08X}");
            }
        }
        FloatKind::Double => {
            if let Some(text) = decimal(bits)
                && text
                    .parse::<f64>()
                    .is_ok_and(|value| value.to_bits() == bits)
            {
                out.push_str(&text);
            } else {
                let _ = write!(out, "f0x{bits:016X}");
            }
        }
        FloatKind::X86Fp80 => {
            let _ = write!(out, "f0x{:020X}", bits);
        }
        FloatKind::Fp128 => {
            let _ = write!(out, "f0x{:032X}", bits);
        }
        FloatKind::PpcFp128 => {
            let _ = write!(out, "f0x{:032X}", bits);
        }
    }
}

fn write_float128(module: &Module, ty: TypeId, bits: u128, out: &mut Text) {
    let kind = match module.types.get(ty) {
        Type::Float(kind) => *kind,
        _ => FloatKind::Fp128,
    };
    if let Some(text) = crate::float::format_special(bits, kind) {
        out.push_str(&text);
        return;
    }
    if let Some(text) = crate::float::decimal_text(bits, kind)
        && crate::parser::parse_float_bits(&text, kind) == Some(bits)
    {
        out.push_str(&text);
        return;
    }
    match kind {
        FloatKind::X86Fp80 => {
            let _ = write!(out, "f0x{bits:020X}");
        }
        FloatKind::PpcFp128 => {
            let low = bits as u64;
            let high = (bits >> 64) as u64;
            let _ = write!(out, "f0x{low:016X}{high:016X}");
        }
        _ => {
            let _ = write!(out, "f0x{bits:032X}");
        }
    }
}

fn write_int_flags(flags: IntFlags, out: &mut Text) {
    if flags.nuw {
        out.push_str(" nuw");
    }
    if flags.nsw {
        out.push_str(" nsw");
    }
    if flags.exact {
        out.push_str(" exact");
    }
    if flags.disjoint {
        out.push_str(" disjoint");
    }
}

fn write_fastmath(flags: FastMath, out: &mut Text) {
    if flags.fast() {
        out.push_str(" fast");
        return;
    }
    if flags.reassoc() {
        out.push_str(" reassoc");
    }
    if flags.nnan() {
        out.push_str(" nnan");
    }
    if flags.ninf() {
        out.push_str(" ninf");
    }
    if flags.nsz() {
        out.push_str(" nsz");
    }
    if flags.arcp() {
        out.push_str(" arcp");
    }
    if flags.contract() {
        out.push_str(" contract");
    }
    if flags.afn() {
        out.push_str(" afn");
    }
}

#[cfg(test)]
mod tests {
    use super::{group_body_text, print_module, print_module_chunks};
    use crate::module::Module;
    use crate::parse_module;
    use crate::summary::{
        GlobalSummary, ModuleSummary, SummaryFlags, SummaryKind, SummaryModule, ValueSummary, guid,
    };

    #[test]
    fn prints_module_summary() {
        let mut module = Module::new();
        let foo = module.intern("foo");
        let bar = module.intern("bar");
        module.summary = Some(ModuleSummary {
            modules: vec![SummaryModule {
                path: "x.bc".to_string(),
                hash: [0; 5],
            }],
            flags: 0,
            block_count: 0,
            entries: vec![
                GlobalSummary {
                    guid: guid(b"foo"),
                    name: Some(foo),
                    summaries: vec![ValueSummary {
                        module: 0,
                        flags: SummaryFlags::default(),
                        kind: SummaryKind::Function { insts: 1 },
                        refs: Vec::new(),
                        func_flags: 0,
                        calls: Vec::new(),
                        type_tests: Vec::new(),
                        type_test_assume_vcalls: Vec::new(),
                        type_checked_load_vcalls: Vec::new(),
                        type_test_assume_const_vcalls: Vec::new(),
                        type_checked_load_const_vcalls: Vec::new(),
                        allocs: Vec::new(),
                        callsites: Vec::new(),
                    }],
                },
                GlobalSummary {
                    guid: guid(b"bar"),
                    name: Some(bar),
                    summaries: vec![ValueSummary {
                        module: 0,
                        flags: SummaryFlags::default(),
                        kind: SummaryKind::Variable {
                            readonly: false,
                            writeonly: false,
                            constant: false,
                            vcall_visibility: 0,
                            vtable_funcs: Vec::new(),
                        },
                        refs: Vec::new(),
                        func_flags: 0,
                        calls: Vec::new(),
                        type_tests: Vec::new(),
                        type_test_assume_vcalls: Vec::new(),
                        type_checked_load_vcalls: Vec::new(),
                        type_test_assume_const_vcalls: Vec::new(),
                        type_checked_load_const_vcalls: Vec::new(),
                        allocs: Vec::new(),
                        callsites: Vec::new(),
                    }],
                },
            ],
            type_ids: Vec::new(),
            type_id_vtables: Vec::new(),
            combined: false,
        });
        let text = print_module(&module);
        assert!(text.contains("^0 = module: (path: \"x.bc\", hash: (0, 0, 0, 0, 0))"));
        assert!(text.contains(
            "^1 = gv: (name: \"foo\", summaries: (function: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0), insts: 1))) ; guid = 6699318081062747564"
        ));
        assert!(text.contains(
            "^2 = gv: (name: \"bar\", summaries: (variable: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0), varFlags: (readonly: 0, writeonly: 0, constant: 0)))) ; guid = 16434608426314478903"
        ));
        assert!(text.contains("^3 = blockcount: 0"));
    }

    #[test]
    fn prints_summary_type_id_info_and_memprof() {
        use crate::summary::{
            AllocInfo, CallsiteInfo, MibInfo, TypeIdSummary, WpdByArg, WpdResolution,
        };

        let mut module = Module::new();
        let foo = module.intern("foo");
        module.summary = Some(ModuleSummary {
            modules: vec![SummaryModule {
                path: "x.bc".to_string(),
                hash: [0; 5],
            }],
            flags: 0,
            block_count: 0,
            entries: vec![GlobalSummary {
                guid: guid(b"foo"),
                name: Some(foo),
                summaries: vec![ValueSummary {
                    module: 0,
                    flags: SummaryFlags::default(),
                    kind: SummaryKind::Function { insts: 1 },
                    refs: Vec::new(),
                    func_flags: 0,
                    calls: Vec::new(),
                    type_tests: vec![123],
                    type_test_assume_vcalls: vec![(123, 16)],
                    type_checked_load_vcalls: Vec::new(),
                    type_test_assume_const_vcalls: Vec::new(),
                    type_checked_load_const_vcalls: Vec::new(),
                    allocs: vec![AllocInfo {
                        versions: vec![0],
                        mibs: vec![MibInfo {
                            alloc_type: 1,
                            stack_ids: vec![7],
                        }],
                    }],
                    callsites: vec![CallsiteInfo {
                        callee: None,
                        clones: vec![0],
                        stack_ids: vec![9],
                    }],
                }],
            }],
            type_ids: vec![TypeIdSummary {
                guid: 123,
                name: "_ZTS1A".to_string(),
                kind: 3,
                size_m1_bit_width: 64,
                align_log2: 0,
                size_m1: 0,
                bit_mask: 0,
                inline_bits: 0,
                wpd: vec![WpdResolution {
                    offset: 16,
                    kind: 1,
                    single_impl_name: Some("A".to_string()),
                    by_arg: vec![WpdByArg {
                        args: vec![1, 2],
                        kind: 0,
                        info: 0,
                        byte: 2,
                        bit: 3,
                    }],
                }],
            }],
            type_id_vtables: Vec::new(),
            combined: false,
        });
        let text = print_module(&module);
        assert!(text.contains(
            "typeIdInfo: (typeTests: (^2), typeTestAssumeVCalls: (vFuncId: (^2, offset: 16)))"
        ));
        assert!(
            text.contains(
                "allocs: ((versions: (none), memProf: ((type: notcold, stackIds: (7)))))"
            )
        );
        assert!(text.contains("callsites: ((callee: null, clones: (0), stackIds: (9)))"));
        assert!(text.contains(
            "^2 = typeid: (name: \"_ZTS1A\", summary: (typeTestRes: (kind: single, sizeM1BitWidth: 64), wpdResolutions: ((offset: 16, wpdRes: (kind: singleImpl, singleImplName: \"A\", resByArg: (args: (1, 2), byArg: (kind: indir, byte: 2, bit: 3))))))) ; guid = 123"
        ));
    }

    #[test]
    fn group_body_sorts_string_attributes() {
        assert_eq!(
            group_body_text("\"b\"=\"2\" \"a\"=\"1\""),
            "\"a\"=\"1\" \"b\"=\"2\""
        );
        assert_eq!(
            group_body_text("nounwind \"a\"=\"1\""),
            "nounwind \"a\"=\"1\""
        );
    }

    #[test]
    fn chunked_output_matches_full() {
        let source = "define i32 @f(i32 %a) {\nentry:\n  %x = add i32 %a, 1\n  ret i32 %x\n}\n\ndefine i32 @g() {\nentry:\n  ret i32 0\n}\n";
        let module = parse_module(source).unwrap();
        let full = print_module(&module);
        let mut chunked = String::new();
        print_module_chunks(&module, source.len(), &mut |chunk| {
            chunked.push_str(chunk);
            Ok(())
        })
        .unwrap();
        assert_eq!(full, chunked);
    }
}
