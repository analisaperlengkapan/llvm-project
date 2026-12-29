//! Functions, parameters, basic blocks, and local value slots.

use std::sync::{Arc, OnceLock};

use llvm_rust_support::{Arena, FastHashMap, FastHashSet, Idx, Symbol};

use crate::inst::{Attribute, InstId, InstKind, InstMetadata, Instruction, MetadataAttachment};
use crate::linkage::{Linkage, Visibility};
use crate::module::{DllStorageClass, Replacement};
use crate::ty::{INVALID_TYPE, TypeId};
use crate::value::{Operand, OperandKind};

/// Handle to a function in the module arena.
pub type FuncId = Idx<Function>;

/// Handle to a basic block in a function arena.
pub type BlockId = Idx<Block>;

/// Index into [`Function::locals`].
pub type LocalId = u32;

/// Marks a local symbol as an unnamed numbered slot rather than a quoted name.
///
/// LLVM distinguishes `%0` from `%"0"`; both intern as the text `0` otherwise.
pub const LOCAL_SLOT_PREFIX: char = '\u{1}';

/// A parameter or instruction result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    def_and_param: u32,
    name_and_ty: u32,
}

// def_and_param packs the parameter flag, the slot flag, and the def index.
const PARAM_FLAG: u32 = 1 << 31;
const LOCAL_SLOT_FLAG: u32 = 1 << 30;
const LOCAL_FLAGS: u32 = PARAM_FLAG | LOCAL_SLOT_FLAG;
const NO_DEF: u32 = LOCAL_SLOT_FLAG - 1;
const NO_RESULT: u16 = u16::MAX;
const NO_ENTRY: u32 = u32::MAX;

const LOCAL_TYPE_BITS: u32 = 12;
const LOCAL_TYPE_MASK: u32 = (1 << LOCAL_TYPE_BITS) - 1;
const LOCAL_TYPE_OVERFLOW: u32 = LOCAL_TYPE_MASK;
const LOCAL_NAME_MASK: u32 = (1 << (32 - LOCAL_TYPE_BITS)) - 1;
const LOCAL_OVERFLOW: u32 = (LOCAL_NAME_MASK << LOCAL_TYPE_BITS) | LOCAL_TYPE_OVERFLOW;

impl Local {
    fn pack_common(name: Option<Symbol>, ty: TypeId) -> Option<u32> {
        let ty = if ty == INVALID_TYPE {
            LOCAL_TYPE_OVERFLOW
        } else {
            if ty >= LOCAL_TYPE_OVERFLOW {
                return None;
            }
            ty
        };
        let name = match name {
            Some(name) => {
                let name = name.raw().checked_add(1)?;
                if name >= LOCAL_NAME_MASK {
                    return None;
                }
                name
            }
            None => 0,
        };
        Some((name << LOCAL_TYPE_BITS) | ty)
    }

    fn from_packed(name_and_ty: u32) -> Self {
        Self {
            def_and_param: NO_DEF,
            name_and_ty,
        }
    }

    #[inline(always)]
    fn is_overflow(&self) -> bool {
        self.name_and_ty == LOCAL_OVERFLOW
    }

    #[inline(always)]
    fn common_name(&self) -> Option<Symbol> {
        if self.is_overflow() {
            return None;
        }
        let name = self.name_and_ty >> LOCAL_TYPE_BITS;
        (name != 0).then(|| Symbol::from_raw(name - 1))
    }

    #[inline(always)]
    fn common_type(&self) -> TypeId {
        let ty = self.name_and_ty & LOCAL_TYPE_MASK;
        if ty == LOCAL_TYPE_OVERFLOW {
            INVALID_TYPE
        } else {
            ty
        }
    }

    /// Returns the local's name when it is stored inline.
    #[inline]
    pub fn name(&self) -> Option<Symbol> {
        self.common_name()
    }

    /// Returns the instruction defining this local, if any.
    #[inline]
    pub fn def(&self) -> Option<InstId> {
        let def = self.def_and_param & !LOCAL_FLAGS;
        (def != NO_DEF).then(|| InstId::from_raw(def))
    }

    /// Sets the defining instruction.
    ///
    /// Instruction indices at or above [`NO_DEF`] cannot be represented and
    /// would read back as parameters or as a missing definition.
    #[inline]
    pub fn set_def(&mut self, def: Option<InstId>) {
        let def = def.map_or(NO_DEF, InstId::raw);
        debug_assert!(def < NO_DEF, "instruction index collides with the sentinel");
        self.def_and_param = (self.def_and_param & LOCAL_FLAGS) | def;
    }

    /// Returns true for function parameters.
    #[inline]
    pub fn is_param(&self) -> bool {
        self.def_and_param & PARAM_FLAG != 0
    }

    /// Returns true when the local is an unnamed numbered slot.
    #[inline]
    pub fn name_is_slot(&self) -> bool {
        self.def_and_param & LOCAL_SLOT_FLAG != 0
    }

    /// Marks the local as an unnamed numbered slot.
    #[inline]
    pub fn set_name_is_slot(&mut self, is_slot: bool) {
        if is_slot {
            self.def_and_param |= LOCAL_SLOT_FLAG;
        } else {
            self.def_and_param &= !LOCAL_SLOT_FLAG;
        }
    }

    fn mark_param(&mut self) {
        self.def_and_param |= PARAM_FLAG;
    }
}

const BLOCK_NAME_MASK: u32 = u32::MAX >> 1;
const BLOCK_SLOT_BIT: u32 = 1 << 31;
const BLOCK_ORDER_UNDEFINED: u32 = u32::MAX;

/// A basic block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    name_and_slot: u32,
    order: u32,
    pub insts: Vec<InstId>,
}

impl Block {
    /// Returns the block label.
    #[inline]
    pub fn name(&self) -> Option<Symbol> {
        let name = self.name_and_slot & BLOCK_NAME_MASK;
        (name != 0).then(|| Symbol::from_raw(name - 1))
    }

    /// Sets the block label without updating the function name index.
    #[inline]
    pub fn set_name(&mut self, name: Option<Symbol>) {
        let slot = self.name_and_slot & BLOCK_SLOT_BIT;
        let name = match name {
            Some(name) => {
                let raw = name.raw().checked_add(1).expect("symbol index exhausted");
                assert!(
                    raw <= BLOCK_NAME_MASK,
                    "symbol index exceeds block encoding"
                );
                raw
            }
            None => 0,
        };
        self.name_and_slot = slot | name;
    }

    /// Returns true when the block label is an unnamed slot.
    #[inline]
    pub fn name_is_slot(&self) -> bool {
        self.name_and_slot & BLOCK_SLOT_BIT != 0
    }

    /// Marks the block label as an unnamed slot.
    #[inline]
    pub fn set_name_is_slot(&mut self, is_slot: bool) {
        if is_slot {
            self.name_and_slot |= BLOCK_SLOT_BIT;
        } else {
            self.name_and_slot &= BLOCK_NAME_MASK;
        }
    }

    #[inline]
    pub(crate) fn is_defined(&self) -> bool {
        self.order != BLOCK_ORDER_UNDEFINED
    }
}

/// Rare function fields kept out of the hot `Function` layout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FunctionExtras {
    local_overflow: Vec<Option<(Option<Symbol>, TypeId)>>,
    param_attrs: Vec<Option<Arc<Vec<Attribute>>>>,
    inst_result_overflow: Vec<u32>,
    block_order: Vec<BlockId>,
    align: Option<u64>,
    comdat: Option<Symbol>,
    dll_storage: Option<DllStorageClass>,
    section: Option<Arc<str>>,
    partition: Option<Arc<str>>,
    preferred_align: Option<u64>,
    gc: Option<String>,
    attr_group: Option<u32>,
    personality: Option<Operand>,
    prefix: Option<Operand>,
    prologue: Option<Operand>,
    /// Instructions an upgrade pass replaces with several others. Rebuilt
    /// once per block, so replacing n calls in one block stays linear.
    pending_inst_replacements:
        Option<Box<FastHashMap<BlockId, (usize, FastHashMap<InstId, Vec<InstId>>)>>>,
    /// Printer-only slot numbers, present only in the printer read mode.
    local_slots: Option<Vec<u32>>,
}

impl FunctionExtras {
    #[inline]
    fn is_empty(&self) -> bool {
        self.local_overflow.is_empty()
            && self.param_attrs.is_empty()
            && self.inst_result_overflow.is_empty()
            && self.block_order.is_empty()
            && self.align.is_none()
            && self.comdat.is_none()
            && self.dll_storage.is_none()
            && self.section.is_none()
            && self.partition.is_none()
            && self.preferred_align.is_none()
            && self.gc.is_none()
            && self.attr_group.is_none()
            && self.personality.is_none()
            && self.prefix.is_none()
            && self.prologue.is_none()
            && self.pending_inst_replacements.is_none()
            && self.local_slots.is_none()
    }
}

/// One LLVM function or declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub name: Symbol,
    pub ty: TypeId,
    pub linkage: Linkage,
    pub visibility: Visibility,
    pub dso_local: bool,
    pub unnamed_addr: bool,
    pub local_unnamed_addr: bool,
    pub calling_conv: u32,
    pub addrspace: u32,
    pub is_declaration: bool,
    /// True when the parser inferred this function from a forward reference.
    pub is_placeholder: bool,
    pub ret_attrs: Arc<Vec<Attribute>>,
    pub attrs: Arc<Vec<Attribute>>,
    /// Attachments kept out of the extras box: most functions with metadata
    /// have nothing else, so allocating the full box per function is waste.
    /// Boxed so a function without attachments pays 8 bytes, not 24: every
    /// reserved arena slot carries this field. A `Box<[_]>` would be 16
    /// bytes, and pushing one attachment at a time would copy it each time.
    #[allow(clippy::box_collection)]
    metadata: Option<Box<Vec<MetadataAttachment>>>,
    extras: Option<Box<FunctionExtras>>,
    pub locals: Vec<Local>,
    param_count: u32,
    pub blocks: Arena<Block>,
    pub insts: Arena<Instruction>,
    /// The attachments and debug records of the instructions.
    pub inst_metadata: InstMetadata,
    inst_results: Vec<u16>,
    entry: u32,
    defined_blocks: u32,
    blocks_reordered: bool,
    block_inst_capacity: u32,
}

/// Returns a shared empty attribute list.
pub fn empty_attributes() -> Arc<Vec<Attribute>> {
    static EMPTY: OnceLock<Arc<Vec<Attribute>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new())))
}

/// Converts an attribute list, reusing the shared empty list when possible.
pub fn into_attributes(attrs: Vec<Attribute>) -> Arc<Vec<Attribute>> {
    if attrs.is_empty() {
        empty_attributes()
    } else {
        Arc::new(attrs)
    }
}

/// Iterator over defined blocks in source order.
pub struct BlocksInOrder<'a> {
    function: &'a Function,
    index: usize,
}

impl<'a> Iterator for BlocksInOrder<'a> {
    type Item = (BlockId, &'a Block);

    fn next(&mut self) -> Option<Self::Item> {
        let id = self.function.block_at(self.index)?;
        self.index += 1;
        Some((id, &self.function.blocks[id]))
    }
}

impl Function {
    #[inline]
    fn extras_mut(&mut self) -> &mut FunctionExtras {
        self.extras
            .get_or_insert_with(|| Box::new(FunctionExtras::default()))
    }

    #[inline]
    fn drop_empty_extras(&mut self) {
        if self.extras.as_ref().is_some_and(|extras| extras.is_empty()) {
            self.extras = None;
        }
    }

    #[inline]
    fn extra<T: Copy>(&self, slot: impl FnOnce(&FunctionExtras) -> Option<T>) -> Option<T> {
        self.extras.as_deref().and_then(slot)
    }

    #[inline]
    fn set_extra<T>(
        &mut self,
        value: Option<T>,
        slot: impl FnOnce(&mut FunctionExtras) -> &mut Option<T>,
    ) {
        if let Some(value) = value {
            *slot(self.extras_mut()) = Some(value);
        } else if let Some(extras) = self.extras.as_mut() {
            *slot(extras) = None;
            self.drop_empty_extras();
        }
    }

    /// Returns the function alignment.
    #[inline]
    pub fn align(&self) -> Option<u64> {
        self.extra(|extras| extras.align)
    }

    /// Sets the function alignment.
    #[inline]
    pub fn set_align(&mut self, align: Option<u64>) {
        self.set_extra(align, |extras| &mut extras.align);
    }

    /// Returns the COMDAT symbol.
    #[inline]
    pub fn comdat(&self) -> Option<Symbol> {
        self.extra(|extras| extras.comdat)
    }

    /// Sets the COMDAT symbol.
    #[inline]
    pub fn set_comdat(&mut self, comdat: Option<Symbol>) {
        self.set_extra(comdat, |extras| &mut extras.comdat);
    }

    /// Returns the section name.
    #[inline]
    pub fn section(&self) -> Option<&Arc<str>> {
        self.extras
            .as_ref()
            .and_then(|extras| extras.section.as_ref())
    }

    /// Sets the section name.
    #[inline]
    pub fn set_section(&mut self, section: Option<Arc<str>>) {
        self.set_extra(section, |extras| &mut extras.section);
    }

    /// Returns the partition name.
    #[inline]
    pub fn partition(&self) -> Option<&Arc<str>> {
        self.extras
            .as_ref()
            .and_then(|extras| extras.partition.as_ref())
    }

    /// Sets the partition name.
    #[inline]
    pub fn set_partition(&mut self, partition: Option<Arc<str>>) {
        self.set_extra(partition, |extras| &mut extras.partition);
    }

    /// Returns the preferred alignment.
    #[inline]
    pub fn preferred_align(&self) -> Option<u64> {
        self.extra(|extras| extras.preferred_align)
    }

    /// Sets the preferred alignment.
    #[inline]
    pub fn set_preferred_align(&mut self, align: Option<u64>) {
        self.set_extra(align, |extras| &mut extras.preferred_align);
    }

    /// Returns the DLL storage class.
    #[inline]
    pub fn dll_storage(&self) -> DllStorageClass {
        self.extra(|extras| extras.dll_storage)
            .unwrap_or(DllStorageClass::None)
    }

    /// Sets the DLL storage class.
    #[inline]
    pub fn set_dll_storage(&mut self, storage: DllStorageClass) {
        self.set_extra(
            (storage != DllStorageClass::None).then_some(storage),
            |extras| &mut extras.dll_storage,
        );
    }

    /// Returns the GC name.
    #[inline]
    pub fn gc(&self) -> Option<&String> {
        self.extras.as_ref().and_then(|extras| extras.gc.as_ref())
    }

    /// Sets the GC name.
    #[inline]
    pub fn set_gc(&mut self, gc: Option<String>) {
        self.set_extra(gc, |extras| &mut extras.gc);
    }

    /// Returns the attribute group number.
    #[inline]
    pub fn attr_group(&self) -> Option<u32> {
        self.extra(|extras| extras.attr_group)
    }

    /// Sets the attribute group number.
    #[inline]
    pub fn set_attr_group(&mut self, attr_group: Option<u32>) {
        self.set_extra(attr_group, |extras| &mut extras.attr_group);
    }

    /// Returns the personality operand.
    #[inline]
    pub fn personality(&self) -> Option<Operand> {
        self.extra(|extras| extras.personality)
    }

    /// Returns mutable access to the personality operand.
    #[inline]
    pub fn personality_mut(&mut self) -> Option<&mut Operand> {
        self.extras
            .as_mut()
            .and_then(|extras| extras.personality.as_mut())
    }

    /// Sets the personality operand.
    #[inline]
    pub fn set_personality(&mut self, personality: Option<Operand>) {
        self.set_extra(personality, |extras| &mut extras.personality);
    }

    /// Returns the prefix operand.
    #[inline]
    pub fn prefix(&self) -> Option<Operand> {
        self.extra(|extras| extras.prefix)
    }

    /// Returns mutable access to the prefix operand.
    #[inline]
    pub fn prefix_mut(&mut self) -> Option<&mut Operand> {
        self.extras
            .as_mut()
            .and_then(|extras| extras.prefix.as_mut())
    }

    /// Sets the prefix operand.
    #[inline]
    pub fn set_prefix(&mut self, prefix: Option<Operand>) {
        self.set_extra(prefix, |extras| &mut extras.prefix);
    }

    /// Returns the prologue operand.
    #[inline]
    pub fn prologue(&self) -> Option<Operand> {
        self.extra(|extras| extras.prologue)
    }

    /// Returns mutable access to the prologue operand.
    #[inline]
    pub fn prologue_mut(&mut self) -> Option<&mut Operand> {
        self.extras
            .as_mut()
            .and_then(|extras| extras.prologue.as_mut())
    }

    /// Sets the prologue operand.
    #[inline]
    pub fn set_prologue(&mut self, prologue: Option<Operand>) {
        self.set_extra(prologue, |extras| &mut extras.prologue);
    }

    /// Returns metadata attachments on this function.
    #[inline]
    pub fn metadata(&self) -> &[MetadataAttachment] {
        self.metadata.as_deref().map_or(&[], Vec::as_slice)
    }

    /// Replaces metadata attachments on this function.
    #[inline]
    pub fn set_metadata(&mut self, mut attachments: Vec<MetadataAttachment>) {
        if attachments.is_empty() {
            self.metadata = None;
        } else {
            attachments.shrink_to_fit();
            self.metadata = Some(Box::new(attachments));
        }
    }

    /// Appends a metadata attachment, keeping any earlier one of the same
    /// kind, as `GlobalObject::addMetadata` does.
    pub fn push_metadata(&mut self, attachment: MetadataAttachment) {
        self.metadata
            .get_or_insert_with(Box::default)
            .push(attachment);
    }

    /// Creates an empty function with room for a typical body.
    pub fn with_capacity(
        name: Symbol,
        ty: TypeId,
        params: usize,
        locals: usize,
        blocks: usize,
        insts: usize,
    ) -> Self {
        let mut function = Self::new(name, ty);
        function.locals = Vec::with_capacity(locals.max(params));
        function.blocks = Arena::with_capacity(blocks);
        function.insts = Arena::with_capacity(insts);
        function.inst_metadata.expect(insts);
        function.inst_results = Vec::with_capacity(insts);
        // A dense function must not reserve its per-block average for every
        // short block in the next function.
        function.block_inst_capacity = insts.div_ceil(blocks.max(1)).clamp(4, 64) as u32;
        function
    }

    /// Releases speculative capacity after the body has been parsed.
    pub fn shrink_to_fit(&mut self) {
        self.locals.shrink_to_fit();
        self.blocks.shrink_to_fit();
        self.insts.shrink_to_fit();
        self.inst_metadata.shrink_to_fit();
        self.inst_results.shrink_to_fit();
        for block in self.blocks.values_mut() {
            block.insts.shrink_to_fit();
        }
        if let Some(extras) = &mut self.extras {
            extras.local_overflow.shrink_to_fit();
            extras.param_attrs.shrink_to_fit();
            extras.inst_result_overflow.shrink_to_fit();
            extras.block_order.shrink_to_fit();
        }
    }

    /// Creates an empty function.
    pub fn new(name: Symbol, ty: TypeId) -> Self {
        Self {
            name,
            ty,
            linkage: Linkage::External,
            visibility: Visibility::Default,
            dso_local: false,
            unnamed_addr: false,
            local_unnamed_addr: false,
            calling_conv: 0,
            addrspace: 0,
            is_declaration: true,
            is_placeholder: false,
            ret_attrs: empty_attributes(),
            attrs: empty_attributes(),
            metadata: None,
            extras: None,
            locals: Vec::new(),
            param_count: 0,
            blocks: Arena::new(),
            insts: Arena::new(),
            inst_metadata: InstMetadata::default(),
            inst_results: Vec::new(),
            entry: NO_ENTRY,
            defined_blocks: 0,
            blocks_reordered: false,
            block_inst_capacity: 16,
        }
    }

    fn block_insts(&self) -> Vec<InstId> {
        Vec::with_capacity(self.block_inst_capacity as usize)
    }

    /// Adds a parameter and its local slot.
    pub fn add_param(
        &mut self,
        name: Option<Symbol>,
        ty: TypeId,
        attrs: impl Into<Arc<Vec<Attribute>>>,
    ) -> LocalId {
        let id = u32::try_from(self.locals.len()).expect("too many locals");
        let mut local = self.make_local(id, name, ty);
        local.mark_param();
        self.locals.push(local);
        self.param_count += 1;
        let attrs = attrs.into();
        if !attrs.is_empty() {
            let param_attrs = &mut self.extras.get_or_insert_with(Default::default).param_attrs;
            let index = id as usize;
            if param_attrs.len() <= index {
                param_attrs.resize_with(index + 1, || None);
            }
            param_attrs[index] = Some(attrs);
        }
        id
    }

    /// Returns the number of function parameters.
    #[inline]
    pub fn param_count(&self) -> usize {
        self.param_count as usize
    }

    /// Replaces this function's signature with a more complete declaration's.
    pub fn copy_signature_from(&mut self, other: &Function) {
        self.ty = other.ty;
        self.param_count = other.param_count;
        self.locals = other.locals.clone();
        self.calling_conv = other.calling_conv;
        self.ret_attrs = Arc::clone(&other.ret_attrs);
        self.attrs = Arc::clone(&other.attrs);
        if let Some(other_extras) = &other.extras {
            self.extras_mut().param_attrs = other_extras.param_attrs.clone();
        }
    }

    /// Replaces this function's signature and parameter locals.
    pub fn replace_signature(&mut self, ty: TypeId, params: &[(Option<Symbol>, TypeId)]) {
        self.ty = ty;
        self.param_count = 0;
        self.locals.clear();
        if let Some(extras) = &mut self.extras {
            extras.param_attrs.clear();
        }
        for (name, ty) in params {
            self.add_param(*name, *ty, empty_attributes());
        }
    }

    /// Returns the attributes of parameter `index`.
    pub fn param_attrs(&self, index: usize) -> &[Attribute] {
        self.param_attrs_arc(index).map_or(&[], |attrs| attrs)
    }

    /// Returns the shared attribute list of parameter `index`.
    pub fn param_attrs_arc(&self, index: usize) -> Option<&Arc<Vec<Attribute>>> {
        let index = u32::try_from(index).ok()?;
        self.extras
            .as_ref()
            .and_then(|extras| extras.param_attrs.get(index as usize))
            .and_then(Option::as_ref)
    }

    /// Replaces the attributes of parameter `index`.
    pub fn set_param_attrs(&mut self, index: usize, attrs: Arc<Vec<Attribute>>) {
        let index = u32::try_from(index).expect("parameter index exceeds u32");
        assert!(index < self.param_count, "parameter index out of range");
        if attrs.is_empty() {
            if let Some(extras) = &mut self.extras
                && let Some(slot) = extras.param_attrs.get_mut(index as usize)
            {
                *slot = None;
            }
            return;
        }
        let param_attrs = &mut self.extras.get_or_insert_with(Default::default).param_attrs;
        let position = index as usize;
        if param_attrs.len() <= position {
            param_attrs.resize_with(position + 1, || None);
        }
        param_attrs[position] = Some(attrs);
    }

    /// Adds an instruction result slot.
    pub fn add_local(&mut self, name: Option<Symbol>, ty: TypeId, def: InstId) -> LocalId {
        let id = u32::try_from(self.locals.len()).expect("too many locals");
        let mut local = self.make_local(id, name, ty);
        local.set_def(Some(def));
        self.locals.push(local);
        id
    }

    /// Reserves a local slot for a value that may be referenced before its
    /// definition, as in a phi node.
    pub fn forward_local(&mut self, name: Symbol, ty: TypeId) -> LocalId {
        self.reserve_local(Some(name), ty)
    }
    /// Reserves a local slot without a name.
    pub fn reserve_local(&mut self, name: Option<Symbol>, ty: TypeId) -> LocalId {
        let id = u32::try_from(self.locals.len()).expect("too many locals");
        let local = self.make_local(id, name, ty);
        self.locals.push(local);
        id
    }

    /// Defines a previously reserved local slot.
    pub fn define_local(&mut self, id: LocalId, ty: TypeId, def: InstId) {
        self.set_local_type(id, ty);
        self.locals[id as usize].set_def(Some(def));
    }

    fn make_local(&mut self, id: LocalId, name: Option<Symbol>, ty: TypeId) -> Local {
        match Local::pack_common(name, ty) {
            Some(packed) => Local::from_packed(packed),
            None => {
                let overflow = &mut self
                    .extras
                    .get_or_insert_with(Default::default)
                    .local_overflow;
                let index = id as usize;
                if overflow.len() <= index {
                    overflow.resize(index + 1, None);
                }
                overflow[index] = Some((name, ty));
                Local::from_packed(LOCAL_OVERFLOW)
            }
        }
    }

    /// Replaces the type of a local slot.
    #[inline]
    pub fn set_local_type(&mut self, id: LocalId, ty: TypeId) {
        let local = &mut self.locals[id as usize];
        if !local.is_overflow()
            && let Some(packed) = Local::pack_common(local.common_name(), ty)
        {
            local.name_and_ty = packed;
            return;
        }
        self.set_local_type_slow(id, ty);
    }

    #[cold]
    fn set_local_type_slow(&mut self, id: LocalId, ty: TypeId) {
        if self.locals[id as usize].is_overflow() {
            self.extras
                .as_mut()
                .expect("overflow local without extras")
                .local_overflow[id as usize]
                .as_mut()
                .expect("missing overflow local")
                .1 = ty;
            return;
        }
        let name = self.locals[id as usize].common_name();
        let overflow = &mut self
            .extras
            .get_or_insert_with(Default::default)
            .local_overflow;
        let index = id as usize;
        if overflow.len() <= index {
            overflow.resize(index + 1, None);
        }
        overflow[index] = Some((name, ty));
        self.locals[id as usize].name_and_ty = LOCAL_OVERFLOW;
    }

    /// Replaces the name of a local slot.
    #[inline]
    pub fn set_local_name(&mut self, id: LocalId, name: Option<Symbol>) {
        let local = &mut self.locals[id as usize];
        if !local.is_overflow()
            && let Some(packed) = Local::pack_common(name, local.common_type())
        {
            local.name_and_ty = packed;
            return;
        }
        self.set_local_name_slow(id, name);
    }

    #[cold]
    fn set_local_name_slow(&mut self, id: LocalId, name: Option<Symbol>) {
        if self.locals[id as usize].is_overflow() {
            self.extras
                .as_mut()
                .expect("overflow local without extras")
                .local_overflow[id as usize]
                .as_mut()
                .expect("missing overflow local")
                .0 = name;
            return;
        }
        let ty = self.locals[id as usize].common_type();
        let overflow = &mut self
            .extras
            .get_or_insert_with(Default::default)
            .local_overflow;
        let index = id as usize;
        if overflow.len() <= index {
            overflow.resize(index + 1, None);
        }
        overflow[index] = Some((name, ty));
        self.locals[id as usize].name_and_ty = LOCAL_OVERFLOW;
    }

    /// Returns a local slot.
    pub fn local(&self, id: LocalId) -> &Local {
        &self.locals[id as usize]
    }

    /// Returns the type of a local slot.
    #[inline(always)]
    pub fn local_type(&self, id: LocalId) -> TypeId {
        let local = &self.locals[id as usize];
        if !local.is_overflow() {
            return local.common_type();
        }
        self.local_type_slow(id)
    }

    #[cold]
    fn local_type_slow(&self, id: LocalId) -> TypeId {
        self.extras
            .as_ref()
            .expect("overflow local without extras")
            .local_overflow[id as usize]
            .as_ref()
            .expect("missing overflow local")
            .1
    }

    /// Returns true when a local is an unnamed numbered slot.
    #[inline]
    pub fn local_name_is_slot(&self, id: LocalId) -> bool {
        self.locals[id as usize].name_is_slot()
    }

    /// Returns a printer-only slot number for `id`, if one was assigned.
    #[inline]
    pub fn local_slot(&self, id: LocalId) -> Option<u32> {
        match self.extras.as_ref()?.local_slots.as_ref()?.get(id as usize) {
            Some(&slot) if slot != u32::MAX => Some(slot),
            _ => None,
        }
    }

    /// Largest printer-only slot assigned, if any.
    pub fn local_slots_max(&self) -> Option<u32> {
        self.extras
            .as_ref()?
            .local_slots
            .as_ref()?
            .iter()
            .copied()
            .filter(|slot| *slot != u32::MAX)
            .max()
    }
    /// Records a printer-only slot number for `id`.
    pub fn set_local_slot(&mut self, id: LocalId, slot: u32) {
        let id = id as usize;
        let slots = self.extras_mut().local_slots.get_or_insert_with(Vec::new);
        if slots.len() <= id {
            slots.resize(id + 1, u32::MAX);
        }
        slots[id] = slot;
    }

    /// Marks a local as an unnamed numbered slot, independently of its text.
    #[inline]
    pub fn set_local_name_is_slot(&mut self, id: LocalId, is_slot: bool) {
        self.locals[id as usize].set_name_is_slot(is_slot);
    }

    /// Returns the name of a local slot.
    #[inline(always)]
    pub fn local_name(&self, id: LocalId) -> Option<Symbol> {
        let local = &self.locals[id as usize];
        if !local.is_overflow() {
            return local.common_name();
        }
        self.local_name_slow(id)
    }

    #[cold]
    fn local_name_slow(&self, id: LocalId) -> Option<Symbol> {
        self.extras
            .as_ref()
            .expect("overflow local without extras")
            .local_overflow[id as usize]
            .as_ref()
            .expect("missing overflow local")
            .0
    }

    /// Returns the entry block.
    #[inline]
    pub fn entry(&self) -> Option<BlockId> {
        (self.entry != NO_ENTRY).then(|| BlockId::from_raw(self.entry))
    }

    /// Sets the entry block.
    #[inline]
    pub fn set_entry(&mut self, entry: Option<BlockId>) {
        self.entry = entry.map_or(NO_ENTRY, BlockId::raw);
    }

    /// Adds a basic block with an optional name.
    #[inline]
    pub fn add_block(&mut self, name: Option<Symbol>) -> BlockId {
        let capacity = self.block_inst_capacity as usize;
        self.add_block_with_capacity(name, capacity)
    }

    /// Like [`Function::add_block`], with room for exactly `capacity`
    /// instructions, for a reader that knows the block's size.
    pub fn add_block_with_capacity(&mut self, name: Option<Symbol>, capacity: usize) -> BlockId {
        let mut block = Block {
            name_and_slot: 0,
            order: BLOCK_ORDER_UNDEFINED,
            insts: Vec::with_capacity(capacity),
        };
        block.set_name(name);
        let id = self.blocks.alloc(block);
        if self.entry == NO_ENTRY {
            self.entry = id.raw();
        }
        self.define_block(id);
        id
    }

    /// Returns the block with `name`, creating a placeholder when needed.
    ///
    /// Forward branches are resolved by this placeholder and filled in when
    /// the label is parsed.
    ///
    /// This scans every block: a caller that resolves many names (the
    /// parser) keeps its own map and calls `add_block_placeholder`.
    #[inline]
    pub fn block_or_insert(&mut self, name: Symbol) -> BlockId {
        if let Some(id) = self.block_lookup(name) {
            return id;
        }
        self.add_block_placeholder(name)
    }

    /// Adds a named block that is not defined yet, without looking for an
    /// existing block of that name.
    pub fn add_block_placeholder(&mut self, name: Symbol) -> BlockId {
        let mut block = Block {
            name_and_slot: 0,
            order: BLOCK_ORDER_UNDEFINED,
            insts: self.block_insts(),
        };
        block.set_name(Some(name));
        let id = self.blocks.alloc(block);
        if self.entry == NO_ENTRY {
            self.entry = id.raw();
        }
        id
    }

    /// Records that a block was defined in the function body.
    pub fn mark_block_defined(&mut self, id: BlockId) {
        self.define_block(id);
    }

    fn define_block(&mut self, id: BlockId) {
        if self.blocks[id].is_defined() {
            return;
        }
        if self.entry == NO_ENTRY {
            self.entry = id.raw();
        }
        let order = self.defined_blocks;
        self.blocks[id].order = order;
        if !self.blocks_reordered && id.index() != order as usize {
            self.blocks_reordered = true;
            let mut ids: Vec<BlockId> = self
                .blocks
                .iter()
                .filter(|(_, block)| block.is_defined())
                .map(|(id, _)| id)
                .collect();
            ids.sort_unstable_by_key(|id| self.blocks[*id].order);
            self.extras.get_or_insert_with(Default::default).block_order = ids;
        } else if self.blocks_reordered {
            self.extras
                .as_mut()
                .expect("reordered blocks without extras")
                .block_order
                .push(id);
        }
        self.defined_blocks += 1;
    }

    /// Returns the definition-order position of a defined block.
    ///
    /// Each defined block stores its position, which `define_block` and
    /// `move_blocks_before` keep equal to its index in `block_order`.
    pub fn block_position(&self, id: BlockId) -> Option<usize> {
        let block = self.blocks.try_get(id)?;
        block.is_defined().then_some(block.order as usize)
    }

    /// Returns a block by definition-order position.
    pub fn block_at(&self, index: usize) -> Option<BlockId> {
        if let Some(extras) = &self.extras
            && self.blocks_reordered
        {
            return extras.block_order.get(index).copied();
        }
        (index < self.defined_blocks as usize).then(|| BlockId::from_raw(index as u32))
    }

    /// Returns true when a block was defined in the function body.
    pub fn is_block_defined(&self, id: BlockId) -> bool {
        self.blocks.try_get(id).is_some_and(Block::is_defined)
    }

    /// Iterates over blocks in definition order.
    pub fn blocks_in_order(&self) -> BlocksInOrder<'_> {
        BlocksInOrder {
            function: self,
            index: 0,
        }
    }

    /// Looks up an existing block by name.
    pub fn block_named(&self, name: Symbol) -> Option<BlockId> {
        self.block_lookup(name)
    }

    #[inline]
    fn block_lookup(&self, name: Symbol) -> Option<BlockId> {
        self.blocks
            .iter()
            .find(|(_, block)| block.name() == Some(name))
            .map(|(id, _)| id)
    }

    /// Sets a block name.
    pub fn set_block_name(&mut self, id: BlockId, name: Symbol) {
        self.blocks[id].set_name(Some(name));
    }

    /// Moves each `(block, before)` pair's block immediately before `before`
    /// in definition order, as if moved one pair at a time: blocks moved
    /// before the same block keep the order of `moves`, and a block moved
    /// before a block that is not defined goes to the end.
    ///
    /// The order is rebuilt once. Moving each block on its own rebuilt it
    /// per block, which was quadratic.
    pub fn move_blocks_before(&mut self, moves: &[(BlockId, BlockId)]) {
        let mut moved = vec![false; self.blocks.len()];
        let mut unique = 0;
        for &(block, _) in moves {
            if !moved[block.index()] {
                moved[block.index()] = true;
                unique += 1;
            }
        }
        // A block moved twice, or moved before a block that moves too,
        // depends on the order of the moves: apply them one at a time.
        if unique != moves.len() || moves.iter().any(|(_, before)| moved[before.index()]) {
            const NONE: usize = usize::MAX;
            let mut prev = vec![NONE; self.blocks.len()];
            let mut next = vec![NONE; self.blocks.len()];
            let mut linked = vec![false; self.blocks.len()];
            let mut head = NONE;
            let mut tail = NONE;
            for (id, _) in self.blocks_in_order() {
                let slot = id.index();
                prev[slot] = tail;
                if tail == NONE {
                    head = slot;
                } else {
                    next[tail] = slot;
                }
                tail = slot;
                linked[slot] = true;
            }
            for &(block, before) in moves {
                let slot = block.index();
                let target = before.index();
                if linked[slot] {
                    let (before_slot, after_slot) = (prev[slot], next[slot]);
                    if before_slot == NONE {
                        head = after_slot;
                    } else {
                        next[before_slot] = after_slot;
                    }
                    if after_slot == NONE {
                        tail = before_slot;
                    } else {
                        prev[after_slot] = before_slot;
                    }
                    linked[slot] = false;
                }
                if linked[target] {
                    let before_slot = prev[target];
                    prev[slot] = before_slot;
                    next[slot] = target;
                    if before_slot == NONE {
                        head = slot;
                    } else {
                        next[before_slot] = slot;
                    }
                    prev[target] = slot;
                } else {
                    prev[slot] = tail;
                    next[slot] = NONE;
                    if tail == NONE {
                        head = slot;
                    } else {
                        next[tail] = slot;
                    }
                    tail = slot;
                }
                linked[slot] = true;
            }
            let mut order = Vec::with_capacity(self.defined_blocks as usize + moves.len());
            let mut slot = head;
            while slot != NONE {
                order.push(BlockId::from_raw(slot as u32));
                slot = next[slot];
            }
            self.set_block_order(order);
            return;
        }
        if let Some(&(_, before)) = moves.first()
            && moves.iter().all(|(_, target)| *target == before)
        {
            let mut order = Vec::with_capacity(self.defined_blocks as usize + moves.len());
            let mut placed = false;
            for (id, _) in self.blocks_in_order() {
                if id == before {
                    order.extend(moves.iter().map(|(block, _)| *block));
                    placed = true;
                }
                if !moved[id.index()] {
                    order.push(id);
                }
            }
            if !placed {
                order.extend(moves.iter().map(|(block, _)| *block));
            }
            self.set_block_order(order);
            return;
        }
        const NONE: u32 = u32::MAX;
        let mut head = vec![NONE; self.blocks.len()];
        let mut next = vec![NONE; moves.len()];
        for index in (0..moves.len()).rev() {
            let before = moves[index].1.index();
            next[index] = head[before];
            head[before] = index as u32;
        }
        let mut order = Vec::with_capacity(self.defined_blocks as usize + moves.len());
        for (id, _) in self.blocks_in_order() {
            let slot = id.index();
            let mut edge = head[slot];
            if edge != NONE {
                head[slot] = NONE;
                while edge != NONE {
                    order.push(moves[edge as usize].0);
                    edge = next[edge as usize];
                }
            }
            if !moved[slot] {
                order.push(id);
            }
        }
        // Moved before a block that is not in the order: to the end.
        for index in 0..moves.len() {
            let before = moves[index].1.index();
            let mut edge = head[before];
            if edge == NONE {
                continue;
            }
            head[before] = NONE;
            while edge != NONE {
                order.push(moves[edge as usize].0);
                edge = next[edge as usize];
            }
        }
        self.set_block_order(order);
    }

    /// Replaces the definition order, keeping each block's position.
    fn set_block_order(&mut self, order: Vec<BlockId>) {
        for (index, id) in order.iter().enumerate() {
            self.blocks[*id].order = index as u32;
        }
        self.extras_mut().block_order = order;
        self.blocks_reordered = true;
    }

    /// Adds an instruction to a block and returns its handle.
    #[inline]
    pub fn add_inst(&mut self, block: BlockId, instruction: Instruction) -> InstId {
        let id = self.insts.alloc(instruction);
        self.inst_results.push(NO_RESULT);
        self.blocks[block].insts.push(id);
        id
    }

    /// Removes an instruction from its block. The arena slot is retained.
    pub fn remove_inst(&mut self, block: BlockId, inst: InstId) {
        self.blocks[block].insts.retain(|&id| id != inst);
        self.set_inst_result(inst, None);
        self.inst_metadata.clear(inst);
    }

    /// Removes instructions of a block. The debug records in front of each
    /// are in front of the next one then.
    pub(crate) fn remove_insts(&mut self, block: BlockId, removed: &FastHashSet<InstId>) {
        if removed.is_empty() {
            return;
        }
        let insts = std::mem::take(&mut self.blocks[block].insts);
        let mut kept = Vec::with_capacity(insts.len() - removed.len());
        let mut pending = Vec::new();
        for inst in insts {
            if removed.contains(&inst) {
                pending.extend_from_slice(self.inst_metadata.debug_records(inst));
                self.inst_metadata.clear(inst);
                if let Some(result) = self.inst_result(inst) {
                    self.set_local_name(result, None);
                    self.set_inst_result(inst, None);
                }
            } else {
                if !pending.is_empty() {
                    let mut merged = std::mem::take(&mut pending);
                    merged.extend_from_slice(self.inst_metadata.debug_records(inst));
                    self.inst_metadata.set_debug_records(inst, merged);
                }
                kept.push(inst);
            }
        }
        self.blocks[block].insts = kept;
    }

    /// Replaces `old` with `new` when the block is next rebuilt.
    ///
    /// `original_len` is the block's length before the `new` instructions
    /// were appended. Deferring lets an upgrade pass replace many calls in
    /// one block without scanning the block once per call; call
    /// [`Function::flush_inst_replacements`] before anyone reads the block.
    ///
    /// The new instructions take the place in the source from the old one, as
    /// those of an `IRBuilder` do; other metadata is up to the caller.
    pub(crate) fn defer_inst_replacement(
        &mut self,
        block: BlockId,
        original_len: usize,
        old: InstId,
        new: &[InstId],
    ) {
        if let Some(location) = self.inst_metadata.debug_loc(old) {
            for &inst in new {
                if self.inst_metadata.debug_loc(inst).is_none() {
                    self.inst_metadata.set_debug_loc(inst, Some(location));
                }
            }
        }
        if let Some(&first) = new.first()
            && first != old
        {
            let records = self.inst_metadata.debug_records(old).to_vec();
            if !records.is_empty() {
                self.inst_metadata.set_debug_records(old, Vec::new());
                self.inst_metadata.set_debug_records(first, records);
            }
        }
        // The old one may be among the new ones, changed in place.
        if !new.contains(&old) {
            self.inst_metadata.clear(old);
        }
        let extras = self
            .extras
            .get_or_insert_with(|| Box::new(FunctionExtras::default()));
        let pending = extras
            .pending_inst_replacements
            .get_or_insert_with(|| Box::new(FastHashMap::default()));
        pending
            .entry(block)
            .or_insert_with(|| (original_len, FastHashMap::default()))
            .1
            .insert(old, new.to_vec());
    }

    /// Adds the callee of each deferred old call with the callees of the
    /// calls that replace it, in the order of the old calls.
    pub(crate) fn record_callee_replacements(
        &self,
        caller: FuncId,
        replaced: &mut Vec<Replacement>,
    ) {
        let Some(pending) = self
            .extras
            .as_ref()
            .and_then(|extras| extras.pending_inst_replacements.as_ref())
        else {
            return;
        };
        let callee = |inst: InstId| match &self.insts[inst].kind {
            InstKind::Call { data, .. }
            | InstKind::Invoke { data, .. }
            | InstKind::CallBr { data, .. } => match data.callee.kind() {
                OperandKind::Function(callee) => Some(callee),
                _ => None,
            },
            _ => None,
        };
        for (id, block) in self.blocks_in_order() {
            let Some((original_len, replacements)) = pending.get(&id) else {
                continue;
            };
            for &old in &block.insts[..(*original_len).min(block.insts.len())] {
                let Some(new) = replacements.get(&old) else {
                    continue;
                };
                let Some(old) = callee(old) else {
                    continue;
                };
                let call = replaced.len() as u32;
                let new = new.iter().filter_map(|&inst| callee(inst));
                replaced.extend(new.filter(|&new| new != old).map(|new| Replacement {
                    old,
                    new,
                    caller: Some(caller),
                    call,
                }));
            }
        }
    }

    /// Rebuilds every block with deferred replacements, once per block.
    pub(crate) fn flush_inst_replacements(&mut self) {
        let Some(extras) = self.extras.as_mut() else {
            return;
        };
        let Some(pending) = extras.pending_inst_replacements.take() else {
            return;
        };
        for (block, (original_len, replacements)) in *pending {
            let insts = &mut self.blocks[block].insts;
            let end = original_len.min(insts.len());
            let mut rebuilt = Vec::with_capacity(insts.len());
            for &inst in &insts[..end] {
                match replacements.get(&inst) {
                    Some(new) => rebuilt.extend_from_slice(new),
                    None => rebuilt.push(inst),
                }
            }
            *insts = rebuilt;
        }
        self.drop_empty_extras();
    }

    /// Reserves room for exactly `additional` more instructions: their
    /// bodies, their result slots and the locals they may define. Without
    /// it the per-function vectors grow by doubling, and a reader that knows
    /// its instruction count carries up to half of each as slack. `reserve`
    /// would still round a small count up (to 4 for an empty vector). The
    /// metadata side table is sized for the same count when first needed.
    pub fn reserve_insts(&mut self, additional: usize) {
        self.insts.reserve_exact(additional);
        self.inst_metadata.expect(self.insts.capacity());
        self.inst_results.reserve_exact(additional);
        self.locals.reserve_exact(additional);
    }

    /// Returns the local slot defined by an instruction.
    #[inline]
    pub fn inst_result(&self, id: InstId) -> Option<LocalId> {
        let raw = self.inst_results[id.index()];
        if raw != NO_RESULT {
            return Some(u32::from(raw));
        }
        self.extras
            .as_ref()?
            .inst_result_overflow
            .get(id.index())
            .copied()
            .filter(|&result| result != u32::MAX)
    }

    /// Returns true when an instruction defines a local slot.
    #[inline]
    pub fn has_inst_result(&self, id: InstId) -> bool {
        self.inst_result(id).is_some()
    }

    /// Sets the local slot defined by an instruction.
    #[inline]
    pub fn set_inst_result(&mut self, id: InstId, result: Option<LocalId>) {
        let index = id.index();
        let Some(result) = result else {
            self.inst_results[index] = NO_RESULT;
            if let Some(extras) = &mut self.extras
                && let Some(slot) = extras.inst_result_overflow.get_mut(index)
            {
                *slot = u32::MAX;
            }
            return;
        };
        if result < u32::from(NO_RESULT) {
            self.inst_results[index] = result as u16;
            return;
        }
        self.inst_results[index] = NO_RESULT;
        let overflow = &mut self
            .extras
            .get_or_insert_with(Default::default)
            .inst_result_overflow;
        if overflow.len() <= index {
            overflow.resize(index + 1, u32::MAX);
        }
        overflow[index] = result;
    }

    /// Returns the number of basic blocks.
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inst::InstKind;

    #[test]
    fn rare_function_fields_allocate_lazily() {
        let mut function = Function::new(Symbol::default(), 0);
        assert!(function.extras.is_none());
        function.set_align(Some(16));
        assert_eq!(function.align(), Some(16));
        assert!(function.extras.is_some());
        function.set_align(None);
        assert_eq!(function.align(), None);
        assert!(function.extras.is_none());
    }

    #[test]
    fn entry_block_can_be_set_explicitly() {
        let mut function = Function::new(Symbol::default(), 0);
        let first = function.add_block(None);
        let second = function.add_block(None);
        assert_eq!(function.entry(), Some(first));
        function.set_entry(Some(second));
        assert_eq!(function.entry(), Some(second));
        function.set_entry(None);
        assert_eq!(function.entry(), None);
    }
    #[test]
    fn instruction_results_use_compact_slots() {
        let mut function = Function::new(Symbol::default(), 0);
        let entry = function.add_block(None);
        let inst = function.add_inst(entry, Instruction::new(InstKind::Unreachable));
        let local = function.add_local(None, 2, inst);
        function.set_inst_result(inst, Some(local));
        assert_eq!(function.inst_result(inst), Some(local));
        let overflow = 100_000;
        function.set_inst_result(inst, Some(overflow));
        assert_eq!(function.inst_result(inst), Some(overflow));
        function.set_inst_result(inst, None);
        assert_eq!(function.inst_result(inst), None);
    }
    #[test]
    fn large_result_slots_use_compact_overflow() {
        let mut function = Function::new(Symbol::default(), 0);
        let entry = function.add_block(None);
        let inst = function.add_inst(entry, Instruction::new(InstKind::Unreachable));
        let local = function.add_local(None, 2, inst);
        let large = u32::from(u16::MAX) + 1;
        function.set_inst_result(inst, Some(large));
        assert_eq!(function.inst_result(inst), Some(large));

        function.set_local_name_is_slot(local, false);
        assert_eq!(function.inst_result(inst), Some(large));
        assert!(function.extras.is_some());
    }

    #[test]
    fn numeric_forward_slot_survives_definition() {
        let mut function = Function::new(Symbol::default(), 0);
        let entry = function.add_block(None);
        let inst = function.add_inst(entry, Instruction::new(InstKind::Unreachable));
        let local = function.forward_local(Symbol::from_raw(7), 2);
        function.set_local_name_is_slot(local, true);
        assert!(function.local_name_is_slot(local));
        assert_eq!(function.local(local).def(), None);
        function.define_local(local, 2, inst);
        assert!(function.local_name_is_slot(local));
        assert_eq!(function.local(local).def(), Some(inst));
        assert_eq!(function.local_name(local), Some(Symbol::from_raw(7)));
    }

    #[test]
    fn local_slot_flag_shares_the_def_word() {
        let mut function = Function::new(Symbol::default(), 0);
        let entry = function.add_block(None);
        let inst = function.add_inst(entry, Instruction::new(InstKind::Unreachable));
        let local = function.add_local(None, 2, inst);
        function.set_local_name_is_slot(local, true);
        assert!(function.local_name_is_slot(local));
        assert_eq!(function.local(local).def(), Some(inst));
        assert!(!function.local(local).is_param());

        let param = function.add_param(None, 1, Vec::new());
        function.set_local_name_is_slot(param, true);
        assert!(function.local_name_is_slot(param));
        assert!(function.local(param).is_param());
        assert_eq!(function.local(param).def(), None);
        function.set_local_name_is_slot(param, false);
        assert!(!function.local_name_is_slot(param));
        assert!(function.local(param).is_param());
    }

    #[test]
    fn locals_and_blocks_are_stable() {
        let mut function = Function::new(Symbol::default(), 0);
        let param = function.add_param(None, 1, Vec::new());
        assert_eq!(param, 0);
        let entry = function.add_block(Some(Symbol::default()));
        let inst = function.add_inst(entry, Instruction::new(InstKind::Unreachable));
        let local = function.add_local(None, 2, inst);
        function.set_inst_result(inst, Some(local));
        assert_eq!(function.inst_result(inst), Some(local));
        assert_eq!(function.local_type(local), 2);
        assert_eq!(function.block_count(), 1);
        assert_eq!(core::mem::size_of::<Local>(), 8);
        assert_eq!(core::mem::size_of::<Block>(), 32);
        // 16 bytes of it are the instruction metadata tables' handle.
        assert_eq!(core::mem::size_of::<Function>(), 184);
    }

    #[test]
    fn invalid_local_type_stays_inline() {
        let mut function = Function::new(Symbol::default(), 0);
        let local = function.reserve_local(Some(Symbol::from_raw(7)), INVALID_TYPE);
        assert_eq!(function.local_type(local), INVALID_TYPE);
        assert_eq!(function.local_name(local), Some(Symbol::from_raw(7)));
        assert!(function.extras.is_none());
    }

    #[test]
    fn local_overflow_preserves_name_and_type() {
        let mut function = Function::new(Symbol::default(), 0);
        let name = Symbol::from_raw((1 << 20) + 7);
        let ty = 5000;
        let local = function.reserve_local(Some(name), ty);
        assert_eq!(function.local_name(local), Some(name));
        assert_eq!(function.local_type(local), ty);
        function.set_local_type(local, 9);
        assert_eq!(function.local_type(local), 9);
        assert_eq!(function.local_name(local), Some(name));
        function.set_local_name(local, None);
        assert_eq!(function.local_name(local), None);
        assert_eq!(function.local_type(local), 9);
    }

    #[test]
    fn block_order_falls_back_when_arena_order_differs() {
        let mut function = Function::new(Symbol::default(), 0);
        let first = function.add_block(Some(Symbol::from_raw(1)));
        let later = function.block_or_insert(Symbol::from_raw(3));
        let middle = function.add_block(Some(Symbol::from_raw(2)));
        function.mark_block_defined(later);
        let order: Vec<_> = function.blocks_in_order().map(|(id, _)| id).collect();
        assert_eq!(order, vec![first, middle, later]);
        assert_eq!(function.block_position(later), Some(2));
        assert_eq!(function.block_at(2), Some(later));
        assert!(function.is_block_defined(later));
    }
    #[test]
    fn block_order_uses_arena_order_without_forward_labels() {
        let mut function = Function::new(Symbol::default(), 0);
        let first = function.add_block(Some(Symbol::from_raw(1)));
        let second = function.add_block(Some(Symbol::from_raw(2)));
        let order: Vec<_> = function.blocks_in_order().map(|(id, _)| id).collect();
        assert_eq!(order, vec![first, second]);
        assert_eq!(function.block_position(second), Some(1));
        assert_eq!(function.block_at(1), Some(second));
    }
    #[test]
    fn block_name_slot_shares_one_word() {
        let mut function = Function::new(Symbol::default(), 0);
        let block = function.add_block(Some(Symbol::from_raw(7)));
        assert_eq!(function.blocks[block].name(), Some(Symbol::from_raw(7)));
        assert!(!function.blocks[block].name_is_slot());
        function.blocks[block].set_name_is_slot(true);
        assert_eq!(function.blocks[block].name(), Some(Symbol::from_raw(7)));
        assert!(function.blocks[block].name_is_slot());
        function.blocks[block].set_name(Some(Symbol::from_raw(9)));
        assert!(function.blocks[block].name_is_slot());
        assert_eq!(function.blocks[block].name(), Some(Symbol::from_raw(9)));
    }
    #[test]
    fn moving_blocks_together_matches_moving_them_one_at_a_time() {
        fn order(function: &Function) -> Vec<u32> {
            function.blocks_in_order().map(|(id, _)| id.raw()).collect()
        }
        let cases: &[&[(u32, u32)]] = &[
            // Edge blocks before their targets, two before the same one.
            &[(6, 2), (7, 4), (8, 2)],
            // A block moved twice, and one moved before a moving block.
            &[(6, 2), (6, 4), (7, 6)],
            // Before a block that is not defined: to the end.
            &[(6, 9), (7, 0)],
        ];
        for moves in cases {
            let build = || {
                let mut function = Function::new(Symbol::default(), 0);
                for _ in 0..9 {
                    function.add_block(None);
                }
                function.block_or_insert(Symbol::from_raw(1));
                function
            };
            let moves: Vec<(BlockId, BlockId)> = moves
                .iter()
                .map(|&(block, before)| (BlockId::from_raw(block), BlockId::from_raw(before)))
                .collect();
            let mut together = build();
            together.move_blocks_before(&moves);
            let mut one_by_one = build();
            for &pair in &moves {
                one_by_one.move_blocks_before(&[pair]);
            }
            assert_eq!(order(&together), order(&one_by_one), "{moves:?}");
            for (position, (id, _)) in together.blocks_in_order().enumerate() {
                assert_eq!(together.block_position(id), Some(position));
                assert_eq!(together.block_at(position), Some(id));
            }
        }
    }

    #[test]
    fn block_lookup_scans_current_names() {
        let mut function = Function::new(Symbol::default(), 0);
        let first = function.add_block(Some(Symbol::from_raw(1)));
        let second = function.add_block(Some(Symbol::from_raw(2)));
        assert_eq!(function.block_named(Symbol::from_raw(1)), Some(first));
        assert_eq!(function.block_named(Symbol::from_raw(2)), Some(second));
        function.set_block_name(first, Symbol::from_raw(3));
        assert_eq!(function.block_named(Symbol::from_raw(1)), None);
        assert_eq!(function.block_named(Symbol::from_raw(3)), Some(first));
    }

    #[test]
    fn parameters_share_local_slots() {
        let mut function = Function::new(Symbol::default(), 0);
        let attrs = Arc::new(vec![Attribute("align 8".to_string())]);
        let param = function.add_param(Some(Symbol::from_raw(5)), 3, Arc::clone(&attrs));
        assert_eq!(param, 0);
        assert_eq!(function.param_count(), 1);
        assert_eq!(function.local_name(param), Some(Symbol::from_raw(5)));
        assert_eq!(function.local_type(param), 3);
        assert_eq!(function.param_attrs(0), attrs.as_slice());
        assert!(Arc::ptr_eq(
            function.param_attrs_arc(0).expect("param attrs"),
            &attrs
        ));
        function.set_param_attrs(0, empty_attributes());
        assert!(function.param_attrs(0).is_empty());
        assert!(function.param_attrs_arc(0).is_none());
    }

    #[test]
    fn local_slots_keep_name_def_and_param() {
        let mut function = Function::new(Symbol::default(), 0);
        let name = Symbol::from_raw(7);
        let param = function.add_param(Some(name), 1, Vec::new());
        assert_eq!(function.local_name(param), Some(name));
        assert!(function.local(param).is_param());
        assert_eq!(function.local(param).def(), None);

        let entry = function.add_block(None);
        let inst = function.add_inst(entry, Instruction::new(InstKind::Unreachable));
        let local = function.add_local(None, 2, inst);
        assert_eq!(function.inst_result(inst), None);
        assert_eq!(function.local_name(local), None);
        assert!(!function.local(local).is_param());
        assert_eq!(function.local(local).def(), Some(inst));

        function.set_local_name(local, Some(name));
        assert_eq!(function.local_name(local), Some(name));
    }
}

macro_rules! calling_convs {
    ($(($id:literal, $name:literal)),* $(,)?) => {
        /// Returns the textual spelling of a calling convention, or `None` for `ccc`.
        pub fn calling_conv_name(id: u32) -> Option<&'static str> {
            match id {
                $( $id => Some($name), )*
                _ => None,
            }
        }

        /// Parses a textual calling convention name.
        pub fn parse_calling_conv(name: &str) -> Option<u32> {
            match name {
                $( $name => Some($id), )*
                _ => None,
            }
        }
    };
}

/// Maps a RISC-V vector-length-specific calling convention VLEN to its LLVM
/// calling-convention number.
pub fn riscv_vls_cc_from_vlen(vlen: u32) -> Option<u32> {
    Some(match vlen {
        32 => 112,
        64 => 113,
        128 => 114,
        256 => 115,
        512 => 116,
        1024 => 117,
        2048 => 118,
        4096 => 119,
        8192 => 120,
        16384 => 121,
        32768 => 122,
        65536 => 123,
        _ => return None,
    })
}

/// Returns the VLEN encoded in a RISC-V VLS calling convention number.
pub fn riscv_vls_cc_vlen(id: u32) -> Option<u32> {
    Some(match id {
        112 => 32,
        113 => 64,
        114 => 128,
        115 => 256,
        116 => 512,
        117 => 1024,
        118 => 2048,
        119 => 4096,
        120 => 8192,
        121 => 16384,
        122 => 32768,
        123 => 65536,
        _ => return None,
    })
}

calling_convs! {
    (8, "fastcc"),
    (9, "coldcc"),
    (10, "ghccc"),
    (13, "anyregcc"),
    (14, "preserve_mostcc"),
    (15, "preserve_allcc"),
    (16, "swiftcc"),
    (17, "cxx_fast_tlscc"),
    (18, "tailcc"),
    (19, "cfguard_checkcc"),
    (20, "swifttailcc"),
    (21, "preserve_nonecc"),
    (64, "x86_stdcallcc"),
    (65, "x86_fastcallcc"),
    (66, "arm_apcscc"),
    (67, "arm_aapcscc"),
    (68, "arm_aapcs_vfpcc"),
    (69, "msp430_intrcc"),
    (70, "x86_thiscallcc"),
    (71, "ptx_kernel"),
    (72, "ptx_device"),
    (75, "spir_func"),
    (76, "spir_kernel"),
    (77, "intel_ocl_bicc"),
    (78, "x86_64_sysvcc"),
    (79, "win64cc"),
    (80, "x86_vectorcallcc"),
    (81, "hhvmcc"),
    (82, "hhvm_ccc"),
    (83, "x86_intrcc"),
    (84, "avr_intrcc"),
    (85, "avr_signalcc"),
    (87, "amdgpu_vs"),
    (88, "amdgpu_gs"),
    (89, "amdgpu_ps"),
    (90, "amdgpu_cs"),
    (91, "amdgpu_kernel"),
    (92, "x86_regcallcc"),
    (93, "amdgpu_hs"),
    (94, "msp430_builtin"),
    (95, "amdgpu_ls"),
    (96, "amdgpu_es"),
    (97, "aarch64_vector_pcs"),
    (98, "aarch64_sve_vector_pcs"),
    (99, "wasm_emscripten_invoke"),
    (100, "amdgpu_gfx"),
    (102, "aarch64_sme_preservemost_from_x0"),
    (103, "aarch64_sme_preservemost_from_x2"),
    (104, "amdgpu_cs_chain"),
    (105, "amdgpu_cs_chain_preserve"),
    (106, "m68k_rtdcc"),
    (107, "graalcc"),
    (110, "riscv_vector_cc"),
    (124, "amdgpu_gfx_whole_wave"),
}
