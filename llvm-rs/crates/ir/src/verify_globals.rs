//! `Verifier::visitGlobalVariable`: the variables LLVM gives a meaning
//! (`llvm.global_ctors`, `llvm.global_dtors`, `llvm.used` and
//! `llvm.compiler.used`), and the types and sizes a variable may have.

use llvm_rust_support::{Error, FastHashMap, FastHashSet};

use crate::constant::{ConstExpr, ConstId, ConstKind};
use crate::function::FuncId;
use crate::linkage::{Linkage, Visibility};
use crate::module::{
    DllStorageClass, Global, GlobalId, GlobalKind, Module, for_each_const_expr_operand,
    for_each_operand,
};
use crate::ty::{Type, TypeId};
use crate::value::OperandKind;
use crate::verify::{Dump, VerifyError, is_first_class_type, push_dumps, without_dump};
use crate::verify_amdgpu::target_is_amdgpu;
use crate::verify_attrs::TypeMeasures;
use crate::verify_global_metadata::{
    GlobalMetadataChecks, GlobalObject, ObjectSite, stripped_once,
};

/// Checks the variables, then the aliases and the ifuncs.
pub(crate) fn verify_globals(module: &Module, errors: &mut Vec<VerifyError>) {
    let mut metadata = GlobalMetadataChecks::default();
    verify_global_variables(module, &mut metadata, errors);
    verify_aliases(module, &mut metadata, errors);
}

/// Checks every global variable. Like C++'s `Check`, the first failure ends
/// the checks of a variable.
fn verify_global_variables(
    module: &Module,
    metadata: &mut GlobalMetadataChecks,
    errors: &mut Vec<VerifyError>,
) {
    let special: FastHashSet<GlobalId> = module
        .globals
        .iter()
        .filter(|(_, global)| {
            global.kind == GlobalKind::Variable && is_special_name(module.name(global.name))
        })
        .map(|(id, _)| id)
        .collect();
    let used = if special.is_empty() {
        FastHashSet::default()
    } else {
        used_globals(module, &special)
    };
    let mut types = TypeMeasures::default();
    let mut address_bits = FastHashMap::default();
    let is_amdgpu = target_is_amdgpu(module);
    for (id, global) in module.globals.iter() {
        if global.kind != GlobalKind::Variable {
            continue;
        }
        if !module.types.is_valid(global.ty) {
            if module.function_named(global.name).is_none() {
                errors.push(Error::verify(format!(
                    "global @{} is referenced but never defined",
                    module.name(global.name)
                )));
            }
            continue;
        }
        if is_amdgpu && global.addrspace == 13 {
            let message = "global variable on amdgpu must not be in addrspace(13)";
            errors.push(on_global(id, message));
        }
        if let Err(error) = verify_initializer(module, id, global) {
            errors.push(error);
            continue;
        }
        let result = if special.contains(&id) {
            let name = module.name(global.name);
            verify_special(module, id, global, name, used.contains(&id))
        } else {
            Ok(())
        };
        let result = result.and_then(|()| {
            // Any address space holds a scalar.
            if matches!(
                module.types.get(global.ty),
                Type::Int(..=128) | Type::Float(_) | Type::Pointer(_)
            ) {
                return Ok(());
            }
            let bits = *address_bits
                .entry(global.addrspace)
                .or_insert_with(|| module.address_bits(global.addrspace));
            verify_type(module, id, global, bits, &mut types)
        });
        match result {
            Ok(()) => verify_global_value(module, id, global, metadata, errors),
            Err(error) => errors.push(error),
        }
    }
}

/// The start of `visitGlobalVariable`.
fn verify_initializer(module: &Module, id: GlobalId, global: &Global) -> Result<(), VerifyError> {
    let Some(init) = global.init else {
        return if is_first_class_type(module, global.ty) {
            Ok(())
        } else {
            Err(on_global(id, "invalid type for global variable"))
        };
    };
    let init = module.constant(init);
    let message = if init.ty != global.ty {
        "Global variable initializer type does not match global variable type!"
    } else if !module.is_sized_type(global.ty) {
        "Global variable initializer must be sized"
    } else if global.linkage != Linkage::Common {
        return Ok(());
    } else if !is_null_value(&init.kind) {
        "'common' global must have a zero initializer!"
    } else if global.is_const {
        "'common' global may not be marked constant!"
    } else if global.comdat.is_some() {
        "'common' global may not be in a Comdat!"
    } else {
        return Ok(());
    };
    Err(on_global(id, message))
}

/// `Constant::isNullValue`. An aggregate of zeros is a `ZeroInitializer`.
fn is_null_value(constant: &ConstKind) -> bool {
    matches!(
        constant,
        ConstKind::Int(0)
            | ConstKind::Float(0)
            | ConstKind::Float128(0)
            | ConstKind::Null
            | ConstKind::ZeroInitializer
    )
}

/// What `Verifier::visitGlobalValue` looks at.
pub(crate) struct GlobalValue {
    pub linkage: Linkage,
    pub visibility: Visibility,
    pub dll_storage: DllStorageClass,
    pub is_dso_local: bool,
    pub is_declaration: bool,
    pub has_comdat: bool,
}

impl GlobalValue {
    /// The first message of `visitGlobalValue`, before its metadata checks.
    pub fn declaration_error(&self) -> Option<String> {
        let is_external = matches!(self.linkage, Linkage::External | Linkage::ExternWeak);
        (self.is_declaration && !is_external).then(|| {
            format!(
                "Global declaration has '{}' linkage. A declaration must have 'external' or \
                 'extern_weak' linkage.",
                self.linkage.as_str()
            )
        })
    }

    /// The first message after the metadata checks, but for those about
    /// appending linkage.
    pub fn error(&self) -> Option<&'static str> {
        let is_available = self.linkage == Linkage::AvailableExternally;
        Some(
            if self.has_comdat && (self.is_declaration || is_available) {
                "Declaration may not be in a Comdat!"
            } else if self.dll_storage == DllStorageClass::Export
                && self.visibility == Visibility::Hidden
            {
                "dllexport GlobalValue must have default or protected visibility"
            } else if self.dll_storage != DllStorageClass::Import {
                return None;
            } else if self.visibility != Visibility::Default {
                "dllimport GlobalValue must have default visibility"
            } else if self.is_dso_local {
                "GlobalValue with DLLImport Storage is dso_local!"
            } else if !(self.is_declaration || is_available) {
                "Global is marked as dllimport, but not external"
            } else {
                return None;
            },
        )
    }
}

/// `visitGlobalValue` for a variable, an alias or an ifunc.
fn verify_global_value(
    module: &Module,
    id: GlobalId,
    global: &Global,
    metadata: &mut GlobalMetadataChecks,
    errors: &mut Vec<VerifyError>,
) {
    let value = GlobalValue {
        linkage: global.linkage,
        visibility: global.visibility,
        dll_storage: global.dll_storage,
        is_dso_local: global.dso_local,
        is_declaration: global.init.is_none(),
        has_comdat: global.comdat.is_some(),
    };
    if let Some(message) = value.declaration_error() {
        errors.push(on_global(id, &message));
        return;
    }
    if global.kind != GlobalKind::Alias {
        let site = ObjectSite {
            object: GlobalObject::Global(id),
            address_space: global.addrspace,
            is_declaration: global.init.is_none(),
            metadata: global.metadata(),
        };
        if !metadata.visit(module, &site, errors) {
            return;
        }
    }
    let message = if global.linkage != Linkage::Appending || global.init.is_none() {
        value.error()
    } else if global.kind.is_alias() {
        Some("Only global variables can have appending linkage!")
    } else if !matches!(module.types.get(global.ty), Type::Array { .. }) {
        Some("Only global arrays can have appending linkage!")
    } else {
        value.error()
    };
    errors.extend(message.map(|message| on_global(id, message)));
}

/// Checks the aliases, then the ifuncs.
fn verify_aliases(
    module: &Module,
    metadata: &mut GlobalMetadataChecks,
    errors: &mut Vec<VerifyError>,
) {
    let count = module.globals.iter();
    let count = count.filter(|(_, global)| global.kind.is_alias()).count();
    if count == 0 {
        return;
    }
    let mut checks = AliasChecks {
        count: count as u64,
        steps: 64 * count + (1 << 20),
        ..AliasChecks::default()
    };
    for kind in [GlobalKind::Alias, GlobalKind::IFunc] {
        for (id, global) in module.globals.iter() {
            let Some(target) = global.init.filter(|_| global.kind == kind) else {
                continue;
            };
            if kind == GlobalKind::Alias {
                checks.verify_alias(module, id, target, errors);
                verify_global_value(module, id, global, metadata, errors);
            } else {
                verify_global_value(module, id, global, metadata, errors);
                errors.extend(
                    checks
                        .ifunc_error(module, global, target)
                        .map(|message| on_global(id, message)),
                );
            }
        }
    }
}

/// What the aliases that were checked so far showed.
#[derive(Default)]
struct AliasChecks {
    /// The number of aliases and ifuncs.
    count: u64,
    /// How many steps are left to visit values as C++ LLVM does.
    steps: usize,
    /// What is below each value, for an alias that is `available_externally`
    /// and for another one.
    below: [FastHashMap<AliaseeValue, Below>; 2],
    /// The function that an alias stands for as the resolver of an ifunc.
    resolvers: FastHashMap<GlobalId, Option<FuncId>>,
}

/// A value in an aliasee that has operands.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum AliaseeValue {
    Alias(GlobalId),
    Constant(ConstId),
}

/// What `Verifier::visitAliaseeSubExpr` meets from a value on.
#[derive(Clone, Copy, Default)]
struct Below {
    /// The first error, but for an alias that is met twice without a cycle.
    error: Option<&'static str>,
    /// How many times it meets an alias.
    aliases: u64,
    /// Whether it can meet an alias twice: it meets aliases in more than one
    /// operand of a value, and no visit showed that they are different ones.
    branches: bool,
}

const CYCLE: &str = "Aliases cannot form a cycle";

impl AliasChecks {
    /// `Verifier::visitGlobalAlias`, but for `visitGlobalValue`.
    fn verify_alias(
        &mut self,
        module: &Module,
        id: GlobalId,
        aliasee: ConstId,
        errors: &mut Vec<VerifyError>,
    ) {
        // The other expressions are no `ConstantExpr`.
        let is_valid = match &module.constant(aliasee).kind {
            ConstKind::Global(_) | ConstKind::Function(_) => true,
            ConstKind::Expr(expression) => !matches!(
                expression,
                ConstExpr::NoCfi { .. }
                    | ConstExpr::DsoLocalEquivalent { .. }
                    | ConstExpr::Ptrauth { .. }
            ),
            _ => false,
        };
        if !is_valid {
            let message = "Aliasee should be either GlobalValue or ConstantExpr";
            errors.push(on_global(id, message));
            return;
        }
        let below = self.below(module, id, aliasee);
        if below.error.is_none() && !below.branches {
            return;
        }
        let before = errors.len();
        if self.visit_aliasee(module, id, aliasee, errors).is_none() {
            errors.truncate(before);
            // There are not so many aliases, so it meets one twice.
            let meets_twice = (below.aliases > self.count).then_some(CYCLE);
            errors.extend(
                below
                    .error
                    .or(meets_twice)
                    .map(|message| on_global(id, message)),
            );
        }
    }

    /// `Verifier::visitAliaseeSubExpr`: an error for each value that has one,
    /// or `None` when there are no steps left.
    ///
    /// C++ LLVM visits a constant again for each of its uses, which takes
    /// exponential time in the depth: divergence D-0048.
    fn visit_aliasee(
        &mut self,
        module: &Module,
        id: GlobalId,
        aliasee: ConstId,
        errors: &mut Vec<VerifyError>,
    ) -> Option<()> {
        let is_available = module.globals[id].linkage == Linkage::AvailableExternally;
        let known = &mut self.below[usize::from(is_available)];
        let before = errors.len();
        let mut branching = Vec::new();
        let mut visited = FastHashSet::default();
        visited.insert(id);
        let mut stack = vec![OperandKind::Const(aliasee)];
        while let Some(value) = stack.pop() {
            self.steps = self.steps.checked_sub(1)?;
            let value = AliaseeUse::new(module, value);
            let message = value.error(is_available).or_else(|| {
                let alias = value.alias()?;
                if visited.insert(alias) {
                    interposable_error(module, alias)
                } else {
                    Some(CYCLE)
                }
            });
            if let Some(message) = message {
                errors.push(on_global(id, message));
                continue;
            }
            let below = value.value.and_then(|value| known.get(&value));
            let nothing_below =
                below.is_some_and(|below| below.error.is_none() && below.aliases == 0);
            if !nothing_below {
                if below.is_some_and(|below| below.branches) {
                    branching.extend(value.value);
                }
                let first = stack.len();
                value.for_each_operand(module, |operand| stack.push(operand));
                stack[first..].reverse();
            }
        }
        // It met no alias twice, so none of these values does.
        if errors.len() == before {
            for value in branching {
                if let Some(below) = known.get_mut(&value) {
                    below.branches = false;
                }
            }
        }
        Some(())
    }

    /// What is below an alias. It takes linear time for all aliases together.
    fn below(&mut self, module: &Module, id: GlobalId, aliasee: ConstId) -> Below {
        let is_available = module.globals[id].linkage == Linkage::AvailableExternally;
        let known = &mut self.below[usize::from(is_available)];
        let with_error = |error| Below {
            error,
            ..Below::default()
        };
        let root = AliaseeUse::new(module, OperandKind::Const(aliasee));
        let error = root.error(is_available);
        let Some(root) = root.value.filter(|_| error.is_none()) else {
            return with_error(error);
        };
        // Each value with what is below it so far, and its operands, of which
        // the last is the next.
        let mut stack: Vec<(AliaseeValue, Below, Vec<OperandKind>)> = Vec::new();
        let mut next = Some(root);
        loop {
            if let Some(value) = next.take()
                && !known.contains_key(&value)
            {
                let mut below = Below::default();
                if let AliaseeValue::Alias(alias) = value {
                    below.aliases = 1;
                    below.error = interposable_error(module, alias);
                }
                if below.error.is_some() {
                    known.insert(value, below);
                } else {
                    let mut operands = Vec::new();
                    value.for_each_operand(module, |operand| operands.push(operand));
                    operands.reverse();
                    stack.push((value, below, operands));
                    // While it is on the stack, it is part of a cycle.
                    known.insert(value, with_error(Some(CYCLE)));
                }
            }
            let Some((value, below, operands)) = stack.last_mut() else {
                return known[&root];
            };
            let Some(&operand) = operands.last() else {
                known.insert(*value, *below);
                stack.pop();
                continue;
            };
            let operand = AliaseeUse::new(module, operand);
            let mut found = with_error(operand.error(is_available));
            if let Some(operand) = operand.value.filter(|_| found.error.is_none()) {
                match known.get(&operand) {
                    Some(&below) => found = below,
                    None => {
                        next = Some(operand);
                        continue;
                    }
                }
            }
            operands.pop();
            let is_alias = u64::from(matches!(value, AliaseeValue::Alias(_)));
            below.error = found.error;
            below.branches |= found.branches || found.aliases > 0 && below.aliases > is_alias;
            below.aliases = below.aliases.saturating_add(found.aliases);
            if below.error.is_some() {
                known.insert(*value, *below);
                stack.pop();
            }
        }
    }

    /// `Verifier::visitGlobalIFunc`: the error in the resolver.
    fn ifunc_error(
        &mut self,
        module: &Module,
        ifunc: &Global,
        resolver: ConstId,
    ) -> Option<&'static str> {
        if !ifunc.linkage.is_valid_for_alias() || ifunc.linkage == Linkage::AvailableExternally {
            return Some(
                "IFunc should have private, internal, linkonce, weak, linkonce_odr, weak_odr, \
                 or external linkage!",
            );
        }
        let function = self
            .resolver_function(module, resolver)
            .and_then(|id| module.functions.try_get(id))
            // A name that nothing defines, which the parser rejects.
            .filter(|function| module.types.is_valid(function.ty));
        let Some(function) = function else {
            return Some("IFunc must have a Function resolver");
        };
        if function.is_declaration || function.linkage == Linkage::AvailableExternally {
            return Some("IFunc resolver must be a definition");
        }
        let returns_pointer = match module.types.get(function.ty) {
            Type::Function { ret, .. } => matches!(module.types.get(*ret), Type::Pointer(_)),
            _ => false,
        };
        (!returns_pointer).then_some("IFunc resolver must return a pointer")
    }

    /// `GlobalIFunc::getResolverFunction`: the function behind casts and
    /// aliases.
    fn resolver_function(&mut self, module: &Module, resolver: ConstId) -> Option<FuncId> {
        let mut aliases = Vec::new();
        let mut next = OperandKind::Const(resolver);
        let function = loop {
            let value = AliaseeUse::new(module, next);
            next = match (value.value, value.kind) {
                (Some(AliaseeValue::Alias(alias)), _) => {
                    if let Some(&function) = self.resolvers.get(&alias) {
                        break function;
                    }
                    // A cycle of aliases ends here.
                    self.resolvers.insert(alias, None);
                    aliases.push(alias);
                    match module.globals[alias].init {
                        Some(aliasee) => OperandKind::Const(aliasee),
                        None => break None,
                    }
                }
                (Some(AliaseeValue::Constant(id)), _) => match &module.constant(id).kind {
                    ConstKind::Expr(ConstExpr::Cast { value, .. }) => value.kind(),
                    _ => break None,
                },
                (None, Some(OperandKind::Function(id))) => break Some(id),
                (None, _) => break None,
            };
        };
        let aliases = aliases.into_iter();
        self.resolvers
            .extend(aliases.map(|alias| (alias, function)));
        function
    }
}

fn interposable_error(module: &Module, alias: GlobalId) -> Option<&'static str> {
    module.globals[alias]
        .linkage
        .is_interposable()
        .then_some("Alias cannot point to an interposable alias")
}

/// A constant that `Verifier::visitAliaseeSubExpr` visits.
#[derive(Clone, Copy, Default)]
struct AliaseeUse {
    /// The value itself, if it has operands to visit.
    value: Option<AliaseeValue>,
    /// The global value that it is.
    kind: Option<OperandKind>,
    linkage: Option<Linkage>,
    is_declaration: bool,
}

impl AliaseeUse {
    fn new(module: &Module, operand: OperandKind) -> Self {
        let kind = match operand {
            OperandKind::Const(id) => match &module.constant(id).kind {
                ConstKind::Function(id) => OperandKind::Function(*id),
                ConstKind::Global(id) => OperandKind::Global(*id),
                ConstKind::Expr(_) | ConstKind::Aggregate(_) => {
                    return Self {
                        value: Some(AliaseeValue::Constant(id)),
                        ..Self::default()
                    };
                }
                _ => return Self::default(),
            },
            kind => kind,
        };
        match kind {
            OperandKind::Function(id) => {
                module
                    .functions
                    .try_get(id)
                    .map_or(Self::default(), |function| Self {
                        value: None,
                        kind: Some(kind),
                        linkage: Some(function.linkage),
                        is_declaration: function.is_declaration,
                    })
            }
            OperandKind::Global(id) => {
                module
                    .globals
                    .try_get(id)
                    .map_or(Self::default(), |global| Self {
                        value: (global.kind == GlobalKind::Alias && global.init.is_some())
                            .then_some(AliaseeValue::Alias(id)),
                        kind: Some(kind),
                        linkage: Some(global.linkage),
                        is_declaration: global.init.is_none(),
                    })
            }
            _ => Self::default(),
        }
    }

    fn alias(self) -> Option<GlobalId> {
        match self.value? {
            AliaseeValue::Alias(id) => Some(id),
            AliaseeValue::Constant(_) => None,
        }
    }

    /// The error of a value below an alias that is `available_externally`, or
    /// below another one.
    fn error(self, is_available: bool) -> Option<&'static str> {
        let is_available_value = self.linkage == Some(Linkage::AvailableExternally);
        if is_available {
            return (!is_available_value).then_some(
                "available_externally alias must point to available_externally global value",
            );
        }
        (self.is_declaration || is_available_value).then_some("Alias must point to a definition")
    }

    fn for_each_operand(self, module: &Module, visit: impl FnMut(OperandKind)) {
        if let Some(value) = self.value {
            value.for_each_operand(module, visit);
        }
    }
}

impl AliaseeValue {
    /// The constants to visit after this one: of an alias that is an operand,
    /// only its aliasee.
    fn for_each_operand(self, module: &Module, mut visit: impl FnMut(OperandKind)) {
        let mut visit = |operand: OperandKind| {
            let alias = AliaseeUse::new(module, operand).alias();
            let aliasee = alias.and_then(|id| module.globals[id].init);
            visit(aliasee.map_or(operand, OperandKind::Const));
        };
        match self {
            Self::Alias(id) => {
                if let Some(aliasee) = module.globals[id].init {
                    visit(OperandKind::Const(aliasee));
                }
            }
            Self::Constant(id) => match &module.constant(id).kind {
                ConstKind::Expr(expression) => {
                    for_each_const_expr_operand(expression, |operand| visit(operand.kind()));
                }
                ConstKind::Aggregate(elements) => {
                    for &element in elements {
                        visit(OperandKind::Const(element));
                    }
                }
                _ => {}
            },
        }
    }
}

fn on_global(id: GlobalId, message: &str) -> VerifyError {
    let mut error = Error::verify(message);
    push_dumps(&mut error, &[Dump::Global(id)]);
    error
}

/// Whether `visitGlobalVariable` knows the name.
fn is_special_name(name: &str) -> bool {
    matches!(
        name,
        "llvm.global_ctors" | "llvm.global_dtors" | "llvm.used" | "llvm.compiler.used"
    )
}

fn verify_special(
    module: &Module,
    id: GlobalId,
    global: &Global,
    name: &str,
    used: bool,
) -> Result<(), VerifyError> {
    if global.init.is_some() && global.linkage != Linkage::Appending {
        return Err(on_global(
            id,
            "invalid linkage for intrinsic global variable",
        ));
    }
    if used {
        return Err(on_global(id, "invalid uses of intrinsic global variable"));
    }
    // The appending linkage of anything else than an array is an error of
    // its own.
    let Type::Array { elem, .. } = module.types.get(global.ty) else {
        return Ok(());
    };
    let wrong_type = || on_global(id, "wrong type for intrinsic global variable");
    if !name.ends_with("used") {
        return verify_structors(module, *elem, wrong_type);
    }
    if !matches!(module.types.get(*elem), Type::Pointer(_)) {
        return Err(wrong_type());
    }
    let Some(init) = global.init else {
        return Ok(());
    };
    let ConstKind::Aggregate(members) = &module.constant(init).kind else {
        let mut error = Error::verify("wrong initializer for intrinsic global variable");
        push_dumps(&mut error, &[Dump::Constant(init)]);
        return Err(error);
    };
    for &member in members {
        let value = strip_pointer_casts(module, OperandKind::Const(member));
        let (is_symbol, is_named, dump) = match value {
            OperandKind::Global(target) => (
                true,
                !module.is_unnamed_global(target),
                Dump::Global(target),
            ),
            OperandKind::Function(target) => (
                true,
                !module.is_unnamed_function(target),
                Dump::Function(target),
            ),
            OperandKind::Const(id) => (false, false, Dump::Constant(id)),
            _ => continue,
        };
        if is_symbol && is_named {
            continue;
        }
        let mut error = Error::verify(if is_symbol {
            format!("members of {name} must be named")
        } else {
            format!("invalid {name} member")
        });
        push_dumps(&mut error, &[dump]);
        return Err(error);
    }
    Ok(())
}

/// The element type of `llvm.global_ctors` and `llvm.global_dtors`:
/// `{ i32, ptr, ptr }`, with the function in the program address space.
fn verify_structors(
    module: &Module,
    elem: TypeId,
    wrong_type: impl Fn() -> VerifyError,
) -> Result<(), VerifyError> {
    let Type::Struct { fields, .. } = module.types.get(elem) else {
        return Err(wrong_type());
    };
    let program = module.program_address_space();
    let (priority, function) = match fields.as_slice() {
        [priority, function] | [priority, function, _] => (*priority, *function),
        _ => return Err(wrong_type()),
    };
    if !matches!(module.types.get(priority), Type::Int(32))
        || !matches!(module.types.get(function), Type::Pointer(space) if *space == program)
    {
        return Err(wrong_type());
    }
    let Some(data) = fields.get(2) else {
        return Err(without_dump(Error::verify(
            "the third field of the element type is mandatory, specify ptr null to migrate \
             from the obsoleted 2-field form",
        )));
    };
    if !matches!(module.types.get(*data), Type::Pointer(_)) {
        return Err(wrong_type());
    }
    // A signed function (`ptrauth`) is an error too, once llvm-rs has them.
    Ok(())
}

fn verify_type(
    module: &Module,
    id: GlobalId,
    global: &Global,
    address_bits: u64,
    types: &mut TypeMeasures,
) -> Result<(), VerifyError> {
    if module.is_scalable_type(global.ty) {
        return Err(on_global(id, "Globals cannot contain scalable types"));
    }
    if module.is_sized_type(global.ty) {
        let size = types.alloc_size(module, global.ty);
        if address_bits < 64 && size >> address_bits != 0 {
            return Err(on_global(
                id,
                "Global variable is too large to fit into the address space",
            ));
        }
    }
    Ok(())
}

/// `Value::stripPointerCasts` for a constant. A global or a function comes
/// back as such, however the module holds it.
pub(crate) fn strip_pointer_casts(module: &Module, mut value: OperandKind) -> OperandKind {
    while let OperandKind::Const(id) = value
        && let Some(next) = stripped_once(module, id)
    {
        value = next;
    }
    value
}

/// Which of the `wanted` variables an initializer, a function or an
/// instruction uses.
fn used_globals(module: &Module, wanted: &FastHashSet<GlobalId>) -> FastHashSet<GlobalId> {
    let mut used = FastHashSet::default();
    let mut visited: FastHashSet<ConstId> = FastHashSet::default();
    let mut stack = Vec::new();
    let mut visit = |value: OperandKind| {
        stack.push(value);
        while let Some(value) = stack.pop() {
            let id = match value {
                OperandKind::Global(global) => {
                    if wanted.contains(&global) {
                        used.insert(global);
                    }
                    continue;
                }
                OperandKind::Const(id) if visited.insert(id) => id,
                _ => continue,
            };
            match &module.constant(id).kind {
                ConstKind::Global(global) => stack.push(OperandKind::Global(*global)),
                ConstKind::Aggregate(elements) => {
                    stack.extend(elements.iter().map(|&element| OperandKind::Const(element)));
                }
                ConstKind::Expr(expr) => {
                    for_each_const_expr_operand(expr, |operand| stack.push(operand.kind()));
                }
                _ => {}
            }
        }
    };
    for (_, global) in module.globals.iter() {
        if let Some(init) = global.init {
            visit(OperandKind::Const(init));
        }
    }
    for (_, function) in module.functions.iter() {
        let values = [
            function.personality(),
            function.prefix(),
            function.prologue(),
        ];
        for value in values.into_iter().flatten() {
            visit(value.kind());
        }
        for (_, inst) in function.insts.iter() {
            for_each_operand(&inst.kind, |operand| visit(operand.kind()));
        }
    }
    used
}
