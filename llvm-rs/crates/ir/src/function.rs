//! Functions, parameters, basic blocks, and local value slots.

use core::num::NonZeroU32;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use llvm_rust_support::{Arena, FastHashMap, Idx, Symbol};

use crate::inst::{Attribute, InstId, Instruction};
use crate::linkage::{Linkage, Visibility};
use crate::ty::TypeId;
use crate::value::Operand;

/// Handle to a function in the module arena.
pub type FuncId = Idx<Function>;

/// Handle to a basic block in a function arena.
pub type BlockId = Idx<Block>;

/// Index into [`Function::locals`].
pub type LocalId = u32;

/// A parameter or instruction result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    name: Option<NonZeroU32>,
    pub ty: TypeId,
    def_and_param: u32,
}

const PARAM_FLAG: u32 = 1 << 31;
const NO_DEF: u32 = PARAM_FLAG - 1;
const NO_RESULT: u32 = u32::MAX;

impl Local {
    fn new(name: Option<Symbol>, ty: TypeId) -> Self {
        Self {
            name: encode_local_name(name),
            ty,
            def_and_param: NO_DEF,
        }
    }

    /// Returns the local's name.
    #[inline]
    pub fn name(&self) -> Option<Symbol> {
        self.name.map(|name| Symbol::from_raw(name.get() - 1))
    }

    /// Renames the local.
    #[inline]
    pub fn set_name(&mut self, name: Option<Symbol>) {
        self.name = encode_local_name(name);
    }

    /// Returns the instruction defining this local, if any.
    #[inline]
    pub fn def(&self) -> Option<InstId> {
        let def = self.def_and_param & !PARAM_FLAG;
        (def != NO_DEF).then(|| InstId::from_raw(def))
    }

    /// Sets the defining instruction.
    #[inline]
    pub fn set_def(&mut self, def: Option<InstId>) {
        let def = def.map_or(NO_DEF, InstId::raw);
        debug_assert!(def < PARAM_FLAG, "instruction index is too large");
        self.def_and_param = (self.def_and_param & PARAM_FLAG) | def;
    }

    /// Returns true for function parameters.
    #[inline]
    pub fn is_param(&self) -> bool {
        self.def_and_param & PARAM_FLAG != 0
    }

    fn mark_param(&mut self) {
        self.def_and_param |= PARAM_FLAG;
    }
}

fn encode_local_name(name: Option<Symbol>) -> Option<NonZeroU32> {
    name.map(|name| {
        NonZeroU32::new(name.raw().checked_add(1).expect("symbol index exhausted"))
            .expect("symbol index overflow")
    })
}

/// A function parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: Option<Symbol>,
    pub ty: TypeId,
    pub attrs: Arc<Vec<Attribute>>,
}

/// A basic block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub name: Option<Symbol>,
    pub name_is_slot: bool,
    pub insts: Vec<InstId>,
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
    pub align: Option<u64>,
    pub comdat: Option<Symbol>,
    pub section: Option<Rc<str>>,
    pub gc: Option<String>,
    pub calling_conv: u32,
    pub addrspace: u32,
    pub is_declaration: bool,
    /// True when the parser inferred this function from a forward reference.
    pub is_placeholder: bool,
    pub ret_attrs: Arc<Vec<Attribute>>,
    pub attrs: Arc<Vec<Attribute>>,
    pub attr_group: Option<u32>,
    pub personality: Option<Operand>,
    pub prefix: Option<Operand>,
    pub prologue: Option<Operand>,
    pub params: Vec<Param>,
    pub locals: Vec<Local>,
    pub blocks: Arena<Block>,
    pub insts: Arena<Instruction>,
    inst_results: Vec<u32>,
    pub entry: Option<BlockId>,
    block_order: Vec<BlockId>,
    block_names: FastHashMap<Symbol, BlockId>,
    block_inst_capacity: usize,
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

impl Function {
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
        function.params = Vec::with_capacity(params);
        function.locals = Vec::with_capacity(locals);
        function.blocks = Arena::with_capacity(blocks);
        function.insts = Arena::with_capacity(insts);
        function.inst_results = Vec::with_capacity(insts);
        function.block_order = Vec::with_capacity(blocks);
        function.block_names = FastHashMap::with_capacity_and_hasher(blocks, Default::default());
        // A dense function must not reserve its per-block average for every
        // short block in the next function.
        function.block_inst_capacity = insts.div_ceil(blocks.max(1)).clamp(4, 64);
        function
    }

    /// Releases speculative capacity after the body has been parsed.
    pub fn shrink_to_fit(&mut self) {
        self.params.shrink_to_fit();
        self.locals.shrink_to_fit();
        self.blocks.shrink_to_fit();
        self.insts.shrink_to_fit();
        self.inst_results.shrink_to_fit();
        self.block_order.shrink_to_fit();
        self.block_names.shrink_to_fit();
        for block in self.blocks.values_mut() {
            block.insts.shrink_to_fit();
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
            align: None,
            comdat: None,
            section: None,
            gc: None,
            calling_conv: 0,
            addrspace: 0,
            is_declaration: true,
            is_placeholder: false,
            ret_attrs: empty_attributes(),
            attrs: empty_attributes(),
            attr_group: None,
            personality: None,
            prefix: None,
            prologue: None,
            params: Vec::new(),
            locals: Vec::new(),
            blocks: Arena::new(),
            insts: Arena::new(),
            inst_results: Vec::new(),
            entry: None,
            block_order: Vec::new(),
            block_names: FastHashMap::default(),
            block_inst_capacity: 16,
        }
    }

    fn block_insts(&self) -> Vec<InstId> {
        Vec::with_capacity(self.block_inst_capacity)
    }

    /// Adds a parameter and its local slot.
    pub fn add_param(
        &mut self,
        name: Option<Symbol>,
        ty: TypeId,
        attrs: impl Into<Arc<Vec<Attribute>>>,
    ) -> LocalId {
        let id = u32::try_from(self.locals.len()).expect("too many locals");
        let mut local = Local::new(name, ty);
        local.mark_param();
        self.locals.push(local);
        self.params.push(Param {
            name,
            ty,
            attrs: attrs.into(),
        });
        id
    }

    /// Adds an instruction result slot.
    pub fn add_local(&mut self, name: Option<Symbol>, ty: TypeId, def: InstId) -> LocalId {
        let id = u32::try_from(self.locals.len()).expect("too many locals");
        let mut local = Local::new(name, ty);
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
        self.locals.push(Local::new(name, ty));
        id
    }

    /// Defines a previously reserved local slot.
    pub fn define_local(&mut self, id: LocalId, ty: TypeId, def: InstId) {
        let local = &mut self.locals[id as usize];
        local.ty = ty;
        local.set_def(Some(def));
    }

    /// Returns a local slot.
    pub fn local(&self, id: LocalId) -> &Local {
        &self.locals[id as usize]
    }

    /// Returns the type of a local slot.
    pub fn local_type(&self, id: LocalId) -> TypeId {
        self.locals[id as usize].ty
    }

    /// Returns the name of a local slot.
    pub fn local_name(&self, id: LocalId) -> Option<Symbol> {
        self.locals[id as usize].name()
    }

    /// Adds a basic block with an optional name.
    #[inline]
    pub fn add_block(&mut self, name: Option<Symbol>) -> BlockId {
        let id = self.blocks.alloc(Block {
            name,
            name_is_slot: false,
            insts: self.block_insts(),
        });
        if let Some(name) = name {
            self.block_names.insert(name, id);
        }
        if self.entry.is_none() {
            self.entry = Some(id);
        }
        self.block_order.push(id);
        id
    }

    /// Returns the block with `name`, creating a placeholder when needed.
    ///
    /// Forward branches are resolved by this placeholder and filled in when
    /// the label is parsed.
    #[inline]
    pub fn block_or_insert(&mut self, name: Symbol) -> BlockId {
        if let Some(&id) = self.block_names.get(&name) {
            return id;
        }
        let id = self.blocks.alloc(Block {
            name: Some(name),
            name_is_slot: false,
            insts: self.block_insts(),
        });
        self.block_names.insert(name, id);
        if self.entry.is_none() {
            self.entry = Some(id);
        }
        id
    }

    /// Records that a block was defined in the function body.
    pub fn mark_block_defined(&mut self, id: BlockId) {
        if !self.block_order.contains(&id) {
            self.block_order.push(id);
        }
    }

    /// Returns the blocks in source/definition order.
    pub fn block_order(&self) -> &[BlockId] {
        &self.block_order
    }

    /// Iterates over blocks in definition order.
    pub fn blocks_in_order(&self) -> impl Iterator<Item = (BlockId, &Block)> {
        self.block_order
            .iter()
            .map(move |id| (*id, &self.blocks[*id]))
    }

    /// Looks up an existing block by name.
    pub fn block_named(&self, name: Symbol) -> Option<BlockId> {
        self.block_names.get(&name).copied()
    }

    /// Sets a block name and keeps the name index in sync.
    pub fn set_block_name(&mut self, id: BlockId, name: Symbol) {
        if let Some(old) = self.blocks[id].name {
            self.block_names.remove(&old);
        }
        self.blocks[id].name = Some(name);
        self.block_names.insert(name, id);
    }

    /// Adds an instruction to a block and returns its handle.
    #[inline]
    pub fn add_inst(&mut self, block: BlockId, instruction: Instruction) -> InstId {
        let id = self.insts.alloc(instruction);
        self.inst_results.push(NO_RESULT);
        self.blocks[block].insts.push(id);
        id
    }

    /// Reserves room for instruction bodies and their result slots.
    pub fn reserve_insts(&mut self, additional: usize) {
        self.insts.reserve(additional);
        self.inst_results.reserve(additional);
    }

    /// Returns the local slot defined by an instruction.
    #[inline]
    pub fn inst_result(&self, id: InstId) -> Option<LocalId> {
        let raw = self.inst_results[id.index()];
        (raw != NO_RESULT).then_some(raw)
    }

    /// Sets the local slot defined by an instruction.
    #[inline]
    pub fn set_inst_result(&mut self, id: InstId, result: Option<LocalId>) {
        self.inst_results[id.index()] = result.unwrap_or(NO_RESULT);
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
    fn locals_and_blocks_are_stable() {
        let mut function = Function::new(Symbol::default(), 0);
        let param = function.add_param(None, 1, Vec::new());
        assert_eq!(param, 0);
        let entry = function.add_block(Some(Symbol::default()));
        let inst = function.add_inst(
            entry,
            Instruction {
                kind: InstKind::Unreachable,
            },
        );
        let local = function.add_local(None, 2, inst);
        function.set_inst_result(inst, Some(local));
        assert_eq!(function.inst_result(inst), Some(local));
        assert_eq!(function.local_type(local), 2);
        assert_eq!(function.block_count(), 1);
        assert_eq!(core::mem::size_of::<Local>(), 12);
    }

    #[test]
    fn local_slots_keep_name_def_and_param() {
        let mut function = Function::new(Symbol::default(), 0);
        let name = Symbol::from_raw(7);
        let param = function.add_param(Some(name), 1, Vec::new());
        assert_eq!(function.local(param).name(), Some(name));
        assert!(function.local(param).is_param());
        assert_eq!(function.local(param).def(), None);

        let entry = function.add_block(None);
        let inst = function.add_inst(
            entry,
            Instruction {
                kind: InstKind::Unreachable,
            },
        );
        let local = function.add_local(None, 2, inst);
        assert_eq!(function.inst_result(inst), None);
        assert_eq!(function.local(local).name(), None);
        assert!(!function.local(local).is_param());
        assert_eq!(function.local(local).def(), Some(inst));

        function.locals[local as usize].set_name(Some(name));
        assert_eq!(function.local(local).name(), Some(name));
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
}
