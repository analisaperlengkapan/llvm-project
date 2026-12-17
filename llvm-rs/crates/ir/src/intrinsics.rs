//! Intrinsic name recognition.
//!
//! GENERIC_INTRINSICS is generated from `llvm/include/llvm/IR/Intrinsics.td`
//! (definitions whose name does not carry a target prefix). Target-specific
//! intrinsics are accepted by namespace because their full overload sets are
//! not enumerated here.

use std::sync::OnceLock;

use llvm_rust_support::FastHashMap;

/// A sorted table of names stored as one byte string and the end offset of
/// each name. A `&[&str]` table keeps a pointer per name, and in a
/// position-independent binary every pointer is a relocation that the
/// loader writes at each start: the 16,000 intrinsic names alone kept
/// 0.9 MB of `.rela.dyn` and `.data.rel.ro` resident before any input was
/// read. C++ keeps intrinsic names in one string table for the same reason.
/// [`name_table!`] builds one; a test checks that each is sorted.
pub(crate) struct NameTable {
    pub(crate) bytes: &'static [u8],
    /// Where each name starts, then where the last one ends.
    pub(crate) offsets: &'static [u32],
}

/// Builds a [`NameTable`] from sorted string literals. `concat!` joins
/// them while the macro expands, so the const evaluator only adds up
/// lengths: copying the bytes in a `const fn` took it seconds.
macro_rules! name_table {
    ($($name:literal),* $(,)?) => {
        $crate::intrinsics::NameTable {
            bytes: concat!($($name),*).as_bytes(),
            offsets: &{
            const LENGTHS: &[usize] = &[$($name.len()),*];
            let mut offsets = [0u32; LENGTHS.len() + 1];
            let mut end = 0;
            let mut index = 0;
            while index < LENGTHS.len() {
                end += LENGTHS[index];
                assert!(end <= u32::MAX as usize, "name table too large");
                offsets[index + 1] = end as u32;
                index += 1;
            }
            offsets
        }}
    };
}
pub(crate) use name_table;

impl NameTable {
    pub(crate) fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    pub(crate) fn name(&self, index: usize) -> &'static [u8] {
        match self.offsets.get(index..index + 2) {
            Some(&[start, end]) => self
                .bytes
                .get(start as usize..end as usize)
                .unwrap_or_default(),
            _ => &[],
        }
    }

    /// The index of `name`, by binary search.
    pub(crate) fn find(&self, name: &str) -> Option<usize> {
        let name = name.as_bytes();
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let middle = low + (high - low) / 2;
            match self.name(middle).cmp(name) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return Some(middle),
            }
        }
        None
    }
}

static GENERIC_INTRINSICS: NameTable = name_table![
    "llvm.abs",
    "llvm.acos",
    "llvm.addressofreturnaddress",
    "llvm.adjust.trampoline",
    "llvm.alloc.token.id",
    "llvm.allow.runtime.check",
    "llvm.allow.sanitize.address",
    "llvm.allow.sanitize.hwaddress",
    "llvm.allow.sanitize.memory",
    "llvm.allow.sanitize.thread",
    "llvm.allow.ubsan.check",
    "llvm.annotation",
    "llvm.arithmetic.fence",
    "llvm.asan.check.memaccess",
    "llvm.asin",
    "llvm.assume",
    "llvm.atan",
    "llvm.atan2",
    "llvm.bitreverse",
    "llvm.bswap",
    "llvm.call.preallocated.arg",
    "llvm.call.preallocated.setup",
    "llvm.call.preallocated.teardown",
    "llvm.callbr.landingpad",
    "llvm.canonicalize",
    "llvm.ceil",
    "llvm.clear_cache",
    "llvm.clmul",
    "llvm.codeview.annotation",
    "llvm.cond.loop",
    "llvm.convert.from.arbitrary.fp",
    "llvm.convert.to.arbitrary.fp",
    "llvm.copysign",
    "llvm.coro.align",
    "llvm.coro.alloc",
    "llvm.coro.alloca.alloc",
    "llvm.coro.alloca.free",
    "llvm.coro.alloca.get",
    "llvm.coro.async.context.alloc",
    "llvm.coro.async.context.dealloc",
    "llvm.coro.async.resume",
    "llvm.coro.async.size.replace",
    "llvm.coro.await.suspend.bool",
    "llvm.coro.await.suspend.handle",
    "llvm.coro.await.suspend.void",
    "llvm.coro.begin",
    "llvm.coro.begin.custom.abi",
    "llvm.coro.dead",
    "llvm.coro.destroy",
    "llvm.coro.done",
    "llvm.coro.end",
    "llvm.coro.end.async",
    "llvm.coro.end.results",
    "llvm.coro.frame",
    "llvm.coro.free",
    "llvm.coro.id",
    "llvm.coro.id.async",
    "llvm.coro.id.retcon",
    "llvm.coro.id.retcon.once",
    "llvm.coro.is_in_ramp",
    "llvm.coro.noop",
    "llvm.coro.prepare.async",
    "llvm.coro.prepare.retcon",
    "llvm.coro.promise",
    "llvm.coro.resume",
    "llvm.coro.save",
    "llvm.coro.size",
    "llvm.coro.subfn.addr",
    "llvm.coro.suspend",
    "llvm.coro.suspend.async",
    "llvm.coro.suspend.retcon",
    "llvm.cos",
    "llvm.cosh",
    "llvm.ctlz",
    "llvm.ctpop",
    "llvm.cttz",
    "llvm.dbg.addr",
    "llvm.dbg.assign",
    "llvm.dbg.declare",
    "llvm.dbg.label",
    "llvm.dbg.value",
    "llvm.debugtrap",
    "llvm.donothing",
    "llvm.eh.dwarf.cfa",
    "llvm.eh.exceptioncode",
    "llvm.eh.exceptionpointer",
    "llvm.eh.recoverfp",
    "llvm.eh.return.i32",
    "llvm.eh.return.i64",
    "llvm.eh.sjlj.callsite",
    "llvm.eh.sjlj.functioncontext",
    "llvm.eh.sjlj.longjmp",
    "llvm.eh.sjlj.lsda",
    "llvm.eh.sjlj.setjmp",
    "llvm.eh.sjlj.setup.dispatch",
    "llvm.eh.typeid.for",
    "llvm.eh.unwind.init",
    "llvm.exp",
    "llvm.exp10",
    "llvm.exp2",
    "llvm.expect",
    "llvm.expect.with.probability",
    "llvm.experimental.constrained.acos",
    "llvm.experimental.constrained.asin",
    "llvm.experimental.constrained.atan",
    "llvm.experimental.constrained.atan2",
    "llvm.experimental.constrained.ceil",
    "llvm.experimental.constrained.cos",
    "llvm.experimental.constrained.cosh",
    "llvm.experimental.constrained.exp",
    "llvm.experimental.constrained.exp2",
    "llvm.experimental.constrained.fadd",
    "llvm.experimental.constrained.fcmp",
    "llvm.experimental.constrained.fcmps",
    "llvm.experimental.constrained.fdiv",
    "llvm.experimental.constrained.floor",
    "llvm.experimental.constrained.fma",
    "llvm.experimental.constrained.fmul",
    "llvm.experimental.constrained.fmuladd",
    "llvm.experimental.constrained.fpext",
    "llvm.experimental.constrained.fptosi",
    "llvm.experimental.constrained.fptoui",
    "llvm.experimental.constrained.fptrunc",
    "llvm.experimental.constrained.frem",
    "llvm.experimental.constrained.fsub",
    "llvm.experimental.constrained.ldexp",
    "llvm.experimental.constrained.llrint",
    "llvm.experimental.constrained.llround",
    "llvm.experimental.constrained.log",
    "llvm.experimental.constrained.log10",
    "llvm.experimental.constrained.log2",
    "llvm.experimental.constrained.lrint",
    "llvm.experimental.constrained.lround",
    "llvm.experimental.constrained.maximum",
    "llvm.experimental.constrained.maxnum",
    "llvm.experimental.constrained.minimum",
    "llvm.experimental.constrained.minnum",
    "llvm.experimental.constrained.nearbyint",
    "llvm.experimental.constrained.pow",
    "llvm.experimental.constrained.powi",
    "llvm.experimental.constrained.rint",
    "llvm.experimental.constrained.round",
    "llvm.experimental.constrained.roundeven",
    "llvm.experimental.constrained.sin",
    "llvm.experimental.constrained.sinh",
    "llvm.experimental.constrained.sitofp",
    "llvm.experimental.constrained.sqrt",
    "llvm.experimental.constrained.tan",
    "llvm.experimental.constrained.tanh",
    "llvm.experimental.constrained.trunc",
    "llvm.experimental.constrained.uitofp",
    "llvm.experimental.convergence.anchor",
    "llvm.experimental.convergence.entry",
    "llvm.experimental.convergence.loop",
    "llvm.experimental.cttz.elts",
    "llvm.experimental.deoptimize",
    "llvm.experimental.gc.get.pointer.base",
    "llvm.experimental.gc.get.pointer.offset",
    "llvm.experimental.gc.relocate",
    "llvm.experimental.gc.result",
    "llvm.experimental.gc.statepoint",
    "llvm.experimental.get.vector.length",
    "llvm.experimental.guard",
    "llvm.experimental.memset.pattern",
    "llvm.experimental.noalias.scope.decl",
    "llvm.experimental.patchpoint",
    "llvm.experimental.patchpoint.void",
    "llvm.experimental.stackmap",
    "llvm.experimental.vector.compress",
    "llvm.experimental.vector.extract.last.active",
    "llvm.experimental.vector.histogram.add",
    "llvm.experimental.vector.histogram.uadd.sat",
    "llvm.experimental.vector.histogram.umax",
    "llvm.experimental.vector.histogram.umin",
    "llvm.experimental.vector.match",
    "llvm.experimental.vp.reverse",
    "llvm.experimental.vp.splice",
    "llvm.experimental.vp.strided.load",
    "llvm.experimental.vp.strided.store",
    "llvm.experimental.widenable.condition",
    "llvm.fabs",
    "llvm.fake.use",
    "llvm.floor",
    "llvm.fma",
    "llvm.fmuladd",
    "llvm.fptosi.sat",
    "llvm.fptoui.sat",
    "llvm.fptrunc.round",
    "llvm.frameaddress",
    "llvm.frexp",
    "llvm.fshl",
    "llvm.fshr",
    "llvm.gcread",
    "llvm.gcroot",
    "llvm.gcwrite",
    "llvm.get.active.lane.mask",
    "llvm.get.dynamic.area.offset",
    "llvm.get.fpenv",
    "llvm.get.fpmode",
    "llvm.get.rounding",
    "llvm.hwasan.check.memaccess",
    "llvm.hwasan.check.memaccess.fixedshadow",
    "llvm.hwasan.check.memaccess.shortgranules",
    "llvm.hwasan.check.memaccess.shortgranules.fixedshadow",
    "llvm.icall.branch.funnel",
    "llvm.init.trampoline",
    "llvm.instrprof.callsite",
    "llvm.instrprof.cover",
    "llvm.instrprof.increment",
    "llvm.instrprof.increment.step",
    "llvm.instrprof.mcdc.parameters",
    "llvm.instrprof.mcdc.tvbitmap.update",
    "llvm.instrprof.timestamp",
    "llvm.instrprof.value.profile",
    "llvm.invariant.end",
    "llvm.invariant.start",
    "llvm.is.constant",
    "llvm.is.fpclass",
    "llvm.launder.invariant.group",
    "llvm.ldexp",
    "llvm.lifetime.end",
    "llvm.lifetime.start",
    "llvm.llrint",
    "llvm.llround",
    "llvm.load.relative",
    "llvm.localaddress",
    "llvm.localescape",
    "llvm.localrecover",
    "llvm.log",
    "llvm.log10",
    "llvm.log2",
    "llvm.loop.decrement",
    "llvm.loop.decrement.reg",
    "llvm.loop.dependence.raw.mask",
    "llvm.loop.dependence.war.mask",
    "llvm.looptrap",
    "llvm.lrint",
    "llvm.lround",
    "llvm.masked.compressstore",
    "llvm.masked.expandload",
    "llvm.masked.gather",
    "llvm.masked.load",
    "llvm.masked.scatter",
    "llvm.masked.sdiv",
    "llvm.masked.srem",
    "llvm.masked.store",
    "llvm.masked.udiv",
    "llvm.masked.urem",
    "llvm.matrix.column.major.load",
    "llvm.matrix.column.major.store",
    "llvm.matrix.multiply",
    "llvm.matrix.transpose",
    "llvm.maximum",
    "llvm.maximumnum",
    "llvm.maxnum",
    "llvm.memcpy",
    "llvm.memcpy.element.unordered.atomic",
    "llvm.memcpy.inline",
    "llvm.memmove",
    "llvm.memmove.element.unordered.atomic",
    "llvm.memset",
    "llvm.memset.element.unordered.atomic",
    "llvm.memset.inline",
    "llvm.minimum",
    "llvm.minimumnum",
    "llvm.minnum",
    "llvm.modf",
    "llvm.nearbyint",
    "llvm.objc.arc.annotation.bottomup.bbend",
    "llvm.objc.arc.annotation.bottomup.bbstart",
    "llvm.objc.arc.annotation.topdown.bbend",
    "llvm.objc.arc.annotation.topdown.bbstart",
    "llvm.objc.autorelease",
    "llvm.objc.autoreleasePoolPop",
    "llvm.objc.autoreleasePoolPush",
    "llvm.objc.autoreleaseReturnValue",
    "llvm.objc.claimAutoreleasedReturnValue",
    "llvm.objc.clang.arc.noop.use",
    "llvm.objc.clang.arc.use",
    "llvm.objc.copyWeak",
    "llvm.objc.destroyWeak",
    "llvm.objc.initWeak",
    "llvm.objc.loadWeak",
    "llvm.objc.loadWeakRetained",
    "llvm.objc.moveWeak",
    "llvm.objc.release",
    "llvm.objc.retain",
    "llvm.objc.retain.autorelease",
    "llvm.objc.retainAutorelease",
    "llvm.objc.retainAutoreleaseReturnValue",
    "llvm.objc.retainAutoreleasedReturnValue",
    "llvm.objc.retainBlock",
    "llvm.objc.retainedObject",
    "llvm.objc.storeStrong",
    "llvm.objc.storeWeak",
    "llvm.objc.sync.enter",
    "llvm.objc.sync.exit",
    "llvm.objc.unretainedObject",
    "llvm.objc.unretainedPointer",
    "llvm.objc.unsafeClaimAutoreleasedReturnValue",
    "llvm.objectsize",
    "llvm.pcmarker",
    "llvm.pdep",
    "llvm.pext",
    "llvm.pow",
    "llvm.powi",
    "llvm.prefetch",
    "llvm.preserve.array.access.index",
    "llvm.preserve.static.offset",
    "llvm.preserve.struct.access.index",
    "llvm.preserve.union.access.index",
    "llvm.protected.field.ptr",
    "llvm.pseudoprobe",
    "llvm.ptr.annotation",
    "llvm.ptrauth.auth",
    "llvm.ptrauth.auth.with.pc.and.resign",
    "llvm.ptrauth.blend",
    "llvm.ptrauth.resign",
    "llvm.ptrauth.resign.load.relative",
    "llvm.ptrauth.sign",
    "llvm.ptrauth.sign.generic",
    "llvm.ptrauth.strip",
    "llvm.ptrmask",
    "llvm.public.type.test",
    "llvm.read_register",
    "llvm.read_volatile_register",
    "llvm.readcyclecounter",
    "llvm.readsteadycounter",
    "llvm.reloc.none",
    "llvm.reset.fpenv",
    "llvm.reset.fpmode",
    "llvm.returnaddress",
    "llvm.rint",
    "llvm.round",
    "llvm.roundeven",
    "llvm.sadd.sat",
    "llvm.sadd.with.overflow",
    "llvm.scmp",
    "llvm.sdiv.fix",
    "llvm.sdiv.fix.sat",
    "llvm.seh.scope.begin",
    "llvm.seh.scope.end",
    "llvm.seh.try.begin",
    "llvm.seh.try.end",
    "llvm.set.fpenv",
    "llvm.set.fpmode",
    "llvm.set.loop.iterations",
    "llvm.set.rounding",
    "llvm.sideeffect",
    "llvm.sin",
    "llvm.sincos",
    "llvm.sincospi",
    "llvm.sinh",
    "llvm.smax",
    "llvm.smin",
    "llvm.smul.fix",
    "llvm.smul.fix.sat",
    "llvm.smul.with.overflow",
    "llvm.sponentry",
    "llvm.sqrt",
    "llvm.ssa.copy",
    "llvm.sshl.sat",
    "llvm.ssub.sat",
    "llvm.ssub.with.overflow",
    "llvm.stackaddress",
    "llvm.stackguard",
    "llvm.stackprotector",
    "llvm.stackrestore",
    "llvm.stacksave",
    "llvm.start.loop.iterations",
    "llvm.stepvector",
    "llvm.strip.invariant.group",
    "llvm.structured.alloca",
    "llvm.structured.gep",
    "llvm.swift.async.context.addr",
    "llvm.tan",
    "llvm.tanh",
    "llvm.test.set.loop.iterations",
    "llvm.test.start.loop.iterations",
    "llvm.thread.pointer",
    "llvm.threadlocal.address",
    "llvm.trap",
    "llvm.trunc",
    "llvm.type.checked.load",
    "llvm.type.checked.load.relative",
    "llvm.type.test",
    "llvm.uadd.sat",
    "llvm.uadd.with.overflow",
    "llvm.ubsantrap",
    "llvm.ucmp",
    "llvm.udiv.fix",
    "llvm.udiv.fix.sat",
    "llvm.umax",
    "llvm.umin",
    "llvm.umul.fix",
    "llvm.umul.fix.sat",
    "llvm.umul.with.overflow",
    "llvm.ushl.sat",
    "llvm.usub.sat",
    "llvm.usub.with.overflow",
    "llvm.va_copy",
    "llvm.va_end",
    "llvm.va_start",
    "llvm.var.annotation",
    "llvm.vector.deinterleave2",
    "llvm.vector.extract",
    "llvm.vector.insert",
    "llvm.vector.interleave2",
    "llvm.vector.partial.reduce.add",
    "llvm.vector.partial.reduce.fadd",
    "llvm.vector.reduce.add",
    "llvm.vector.reduce.and",
    "llvm.vector.reduce.fadd",
    "llvm.vector.reduce.fmax",
    "llvm.vector.reduce.fmaximum",
    "llvm.vector.reduce.fmin",
    "llvm.vector.reduce.fminimum",
    "llvm.vector.reduce.fmul",
    "llvm.vector.reduce.mul",
    "llvm.vector.reduce.or",
    "llvm.vector.reduce.smax",
    "llvm.vector.reduce.smin",
    "llvm.vector.reduce.umax",
    "llvm.vector.reduce.umin",
    "llvm.vector.reduce.xor",
    "llvm.vector.reverse",
    "llvm.vector.splice",
    "llvm.vector.splice.left",
    "llvm.vector.splice.right",
    "llvm.vp.abs",
    "llvm.vp.add",
    "llvm.vp.and",
    "llvm.vp.ashr",
    "llvm.vp.bitreverse",
    "llvm.vp.bswap",
    "llvm.vp.ceil",
    "llvm.vp.copysign",
    "llvm.vp.ctlz",
    "llvm.vp.ctpop",
    "llvm.vp.cttz",
    "llvm.vp.cttz.elts",
    "llvm.vp.fabs",
    "llvm.vp.fadd",
    "llvm.vp.fcmp",
    "llvm.vp.fdiv",
    "llvm.vp.floor",
    "llvm.vp.fma",
    "llvm.vp.fmul",
    "llvm.vp.fmuladd",
    "llvm.vp.fneg",
    "llvm.vp.fpext",
    "llvm.vp.fptosi",
    "llvm.vp.fptoui",
    "llvm.vp.fptrunc",
    "llvm.vp.frem",
    "llvm.vp.fshl",
    "llvm.vp.fshr",
    "llvm.vp.fsub",
    "llvm.vp.gather",
    "llvm.vp.icmp",
    "llvm.vp.inttoptr",
    "llvm.vp.is.fpclass",
    "llvm.vp.llrint",
    "llvm.vp.load",
    "llvm.vp.load.ff",
    "llvm.vp.lrint",
    "llvm.vp.lshr",
    "llvm.vp.maximum",
    "llvm.vp.maxnum",
    "llvm.vp.merge",
    "llvm.vp.minimum",
    "llvm.vp.minnum",
    "llvm.vp.mul",
    "llvm.vp.nearbyint",
    "llvm.vp.or",
    "llvm.vp.ptrtoint",
    "llvm.vp.reduce.add",
    "llvm.vp.reduce.and",
    "llvm.vp.reduce.fadd",
    "llvm.vp.reduce.fmax",
    "llvm.vp.reduce.fmaximum",
    "llvm.vp.reduce.fmin",
    "llvm.vp.reduce.fminimum",
    "llvm.vp.reduce.fmul",
    "llvm.vp.reduce.mul",
    "llvm.vp.reduce.or",
    "llvm.vp.reduce.smax",
    "llvm.vp.reduce.smin",
    "llvm.vp.reduce.umax",
    "llvm.vp.reduce.umin",
    "llvm.vp.reduce.xor",
    "llvm.vp.rint",
    "llvm.vp.round",
    "llvm.vp.roundeven",
    "llvm.vp.roundtozero",
    "llvm.vp.sadd.sat",
    "llvm.vp.scatter",
    "llvm.vp.sdiv",
    "llvm.vp.select",
    "llvm.vp.sext",
    "llvm.vp.shl",
    "llvm.vp.sitofp",
    "llvm.vp.smax",
    "llvm.vp.smin",
    "llvm.vp.sqrt",
    "llvm.vp.srem",
    "llvm.vp.ssub.sat",
    "llvm.vp.store",
    "llvm.vp.sub",
    "llvm.vp.trunc",
    "llvm.vp.uadd.sat",
    "llvm.vp.udiv",
    "llvm.vp.uitofp",
    "llvm.vp.umax",
    "llvm.vp.umin",
    "llvm.vp.urem",
    "llvm.vp.usub.sat",
    "llvm.vp.xor",
    "llvm.vp.zext",
    "llvm.vscale",
    "llvm.write_register",
    "llvm.write_volatile_register",
    "llvm.xray.customevent",
    "llvm.xray.typedevent",
];

const TARGET_PREFIXES: &[&str] = &[
    "aarch64",
    "amdgcn",
    "arm",
    "avr",
    "bpf",
    "dx",
    "hexagon",
    "loongarch",
    "mips",
    "nvvm",
    "ppc",
    "r600",
    "riscv",
    "s390",
    "spv",
    "ve",
    "wasm",
    "x86",
    "xcore",
];

pub fn is_known_intrinsic(name: &str) -> bool {
    // Removed X86 intrinsics that LLVM now prints as unknown.
    if name.starts_with("llvm.x86.ssse3.palign.r")
        || name.starts_with("llvm.aarch64.sve.tuple.create1")
    {
        return false;
    }
    if let Some(rest) = name.strip_prefix("llvm.") {
        if let Some(target) = rest.split('.').next()
            && TARGET_PREFIXES.binary_search(&target).is_ok()
        {
            return true;
        }
    } else {
        return false;
    }
    let mut candidate = name;
    loop {
        if GENERIC_INTRINSICS.find(candidate).is_some() {
            return true;
        }
        let Some(index) = candidate.rfind('.') else {
            return false;
        };
        candidate = &candidate[..index];
    }
}

use crate::intrinsic_attrs::{
    ARG_ATTRS, ARG_LISTS, ATTR_ORDER, FN_ATTRS, INTRINSIC_ATTR_SETS, INTRINSIC_NAMES,
};

/// Attributes LLVM assigns to an intrinsic declaration.
pub(crate) struct IntrinsicAttrs {
    pub fn_attrs: &'static str,
    pub args: &'static [(u8, u16)],
}

/// Returns the canonical attribute set for an intrinsic base name.
pub(crate) fn attributes_for(name: &str) -> Option<IntrinsicAttrs> {
    static INTRINSIC_INDEX: OnceLock<FastHashMap<&'static [u8], usize>> = OnceLock::new();
    let index = INTRINSIC_INDEX.get_or_init(|| {
        let mut index = FastHashMap::default();
        index.reserve(INTRINSIC_NAMES.len());
        for position in 0..INTRINSIC_NAMES.len() {
            index.insert(INTRINSIC_NAMES.name(position), position);
        }
        index
    });
    let mut candidate = name;
    loop {
        if let Some(&index) = index.get(candidate.as_bytes()) {
            let (fn_attrs, args) = INTRINSIC_ATTR_SETS[index];
            return Some(IntrinsicAttrs {
                fn_attrs: FN_ATTRS[fn_attrs as usize],
                args: ARG_LISTS[args as usize],
            });
        }
        let index = candidate.rfind('.')?;
        candidate = &candidate[..index];
    }
}

/// Returns the text of an entry in an intrinsic argument attribute list.
pub(crate) fn arg_attr_text(index: u16) -> &'static str {
    ARG_ATTRS[index as usize]
}

/// Returns the canonical order rank for an attribute name.
pub(crate) fn attr_rank(name: &str) -> u16 {
    ATTR_ORDER
        .iter()
        .find_map(|(text, rank)| (*text == name).then_some(*rank))
        .unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::{GENERIC_INTRINSICS, INTRINSIC_ATTR_SETS, INTRINSIC_NAMES, NameTable};

    /// Binary search needs each table strictly sorted, in `str` order.
    fn check_table(table: &NameTable) {
        assert!(table.len() > 0);
        for index in 0..table.len() {
            let name = std::str::from_utf8(table.name(index)).expect("ASCII name");
            assert!(name.starts_with("llvm."), "{name}");
            if index > 0 {
                assert!(table.name(index - 1) < table.name(index), "{name}");
            }
            assert_eq!(table.find(name), Some(index), "{name}");
        }
        assert_eq!(table.offsets.first().copied(), Some(0));
        assert_eq!(
            table.offsets.last().copied(),
            Some(table.bytes.len() as u32)
        );
        assert_eq!(table.find("llvm."), None);
        assert_eq!(table.find("llvm.zzz"), None);
        assert_eq!(table.find(""), None);
    }

    #[test]
    fn name_tables_are_sorted_and_complete() {
        check_table(&GENERIC_INTRINSICS);
        check_table(&INTRINSIC_NAMES);
        assert_eq!(INTRINSIC_ATTR_SETS.len(), INTRINSIC_NAMES.len());
        assert!(GENERIC_INTRINSICS.find("llvm.abs").is_some());
        assert!(INTRINSIC_NAMES.find("llvm.xray.typedevent").is_some());
    }
}
