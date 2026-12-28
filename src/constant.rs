use crate::value::Value;
use crate::{
    env::env_file_line,
    instance_variables::SymbolTable,
    lexical_scope,
    module_object::{assign_module_owner, define_method_name},
    nat_rust_visit_cell, nat_rust_visit_value, read_outcome, read_value_outcome, write_value_outcome, RubyResult, Status,
};
use alloc::boxed::Box;
use core::cell::{Cell, OnceCell};
use core::ffi::{c_char, c_void};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicU64, Ordering};

// The module owns this pointer and holds the collector lock for table access.
// Table nodes borrow constant cells owned by the Ruby heap.
pub(crate) type Constants = SymbolTable<ConstantRef>;

// Keep these tags in sync with the native constant mutation bridge.
#[allow(dead_code)]
#[repr(u32)]
#[derive(Clone, Copy)]
pub(crate) enum ConstantMutation {
    Remove,
    Private,
    Public,
    Deprecate,
}

// Match Object::ConstLookupSearchMode and Object::ConstLookupFailureMode.
#[allow(dead_code)]
#[derive(Clone, Copy)]
#[repr(i32)]
pub(crate) enum LookupMode {
    Lexical,
    Qualified,
    Own,
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
#[repr(i32)]
pub(crate) enum MissingConstant {
    Ignore,
    Raise,
    CallHook,
}

#[repr(C)]
pub(crate) struct ConstantSnapshot {
    value: Value,
    has_value: bool,
    is_private: bool,
    is_deprecated: bool,
}

// Compiled reads share the current thread's dispatch cache. A lexical
// lookup depends on the full scope chain, not just its innermost module.
// A lexical read can also cache a private constant because a qualified
// read uses a distinct key. Hooks, deprecations and pending autoloads
// must always go through normal lookup.
#[derive(Clone, Copy, PartialEq)]
enum LookupScope {
    Lexical(Option<lexical_scope::ScopeRef>),
    Qualified(crate::module_object::ModuleRef),
    Own(crate::module_object::ModuleRef),
}

impl LookupScope {
    fn owner(self) -> *mut c_void {
        match self {
            Self::Lexical(scope) => crate::gc::cell_ptr(scope),
            Self::Qualified(module) | Self::Own(module) => module.as_void(),
        }
    }
}

#[derive(Clone, Copy)]
struct CachedConstant {
    scope: LookupScope,
    name: crate::symbol_object::SymbolRef,
    value: Value,
}

type ConstantSlot = Cell<Option<CachedConstant>>;
const SMALL_CACHE_SIZE: usize = 16;
const CACHE_SIZE: usize = 512;
const BUCKET_SIZE: usize = 4;
static CONSTANT_VERSION: AtomicU64 = AtomicU64::new(1);

pub(crate) fn invalidate_cache() {
    CONSTANT_VERSION.fetch_add(1, Ordering::Release);
}

pub(crate) struct ConstantCache {
    version: Cell<u64>,
    small: [ConstantSlot; SMALL_CACHE_SIZE],
    full: OnceCell<Box<[ConstantSlot; CACHE_SIZE]>>,
    stores: Cell<usize>,
}

impl ConstantCache {
    pub(crate) fn new() -> Self {
        Self { version: Cell::new(0), small: [const { Cell::new(None) }; SMALL_CACHE_SIZE], full: OnceCell::new(), stores: Cell::new(0) }
    }

    fn entries(&self) -> &[ConstantSlot] {
        match self.full.get() {
            Some(full) => &full[..],
            None => &self.small,
        }
    }

    fn slots(&self, scope: LookupScope, name: crate::symbol_object::SymbolRef) -> &[ConstantSlot] {
        let key = (scope.owner() as u64).rotate_left(32) ^ name.as_void() as u64 ^ u64::from(matches!(scope, LookupScope::Own(_)));
        let entries = self.entries();
        // Keep colliding constant reads from repeatedly taking the collector lock.
        let start = crate::value::identity_hash(key) & (entries.len() - BUCKET_SIZE);
        &entries[start..start + BUCKET_SIZE]
    }

    fn get(&self, scope: LookupScope, name: crate::symbol_object::SymbolRef) -> Option<Value> {
        if self.version.get() != CONSTANT_VERSION.load(Ordering::Acquire) {
            return None;
        }
        for slot in self.slots(scope, name) {
            let entry = slot.get()?;
            if entry.scope == scope && entry.name == name {
                return Some(entry.value);
            }
        }
        None
    }

    fn insert(&self, entry: CachedConstant) {
        let slots = self.slots(entry.scope, entry.name);
        for slot in slots {
            if slot.get().is_none_or(|old| old.scope == entry.scope && old.name == entry.name) {
                slot.set(Some(entry));
                return;
            }
        }
        slots[0].set(Some(entry));
    }

    fn store(&self, lock: &crate::gc::GcLock, entry: CachedConstant) {
        let version = CONSTANT_VERSION.load(Ordering::Relaxed);
        if self.version.get() != version {
            for slot in self.entries() {
                slot.set(None);
            }
            self.version.set(version);
        }
        if self.full.get().is_none() {
            self.stores.set(self.stores.get() + 1);
            if self.stores.get() == SMALL_CACHE_SIZE {
                self.grow(lock);
            }
        }
        self.insert(entry);
    }

    // Count misses so colliding constants can trigger growth too.
    // Hits stay read-only.
    #[cold]
    #[inline(never)]
    fn grow(&self, _lock: &crate::gc::GcLock) {
        self.full.get_or_init(|| Box::new([const { Cell::new(None) }; CACHE_SIZE]));
        for entry in self.small.iter().filter_map(Cell::take) {
            self.insert(entry);
        }
    }

    /// # Safety
    /// All mutators are stopped and `visitor` belongs to this collection.
    pub(crate) unsafe fn trace(&self, visitor: *mut c_void) {
        for entry in self.entries().iter().filter_map(Cell::get) {
            unsafe {
                nat_rust_visit_cell(visitor, entry.scope.owner());
                nat_rust_visit_value(visitor, entry.value);
            }
        }
    }
}

// A constant `scope` lacks: raises NameError, or calls `const_missing`.
fn handle_missing_constant(env: crate::env::EnvRef, scope: *mut c_void, name: Value, failure: MissingConstant) -> RubyResult<Value> {
    use crate::errors::Part;
    match failure {
        MissingConstant::Ignore => Ok(Value::NIL),
        MissingConstant::Raise => {
            let object = crate::global_env::global_env().class(crate::object::BuiltinClass::Object);
            if scope == object {
                crate::errors::raise_name_error(env, name, &[Part::Text(b"uninitialized constant "), Part::Display(name)])
            } else {
                let parts = [
                    Part::Text(b"uninitialized constant "),
                    Part::Inspect(Value::from_bits(scope as u64)),
                    Part::Text(b"::"),
                    Part::Display(name),
                ];
                crate::errors::raise_name_error(env, name, &parts)
            }
        }
        MissingConstant::CallHook => crate::send_with_arguments(env, Value::from_bits(scope as u64), c"const_missing", &[name]),
    }
}

// A constant a lookup found, with its pending autoload (loader and name).
struct Found {
    constant: ConstantRef,
    owner: crate::module_object::ModuleRef,
    pending: Option<(crate::block::BlockRef, *mut c_void)>,
}

impl Found {
    fn new(lock: &crate::gc::GcLock, (constant, owner): (ConstantRef, crate::module_object::ModuleRef)) -> Self {
        let pending = with_data(lock, constant, |data| data.pending_autoload().map(|(loader, _)| (loader, data.name)));
        Self { constant, owner, pending }
    }
}

fn resolve_autoload(env: crate::env::EnvRef, mut probe: impl FnMut() -> RubyResult<Option<Found>>) -> RubyResult<Option<ConstantRef>> {
    loop {
        let Some(found) = probe()? else { return Ok(None) };
        let Some((loader, name)) = found.pending else { return Ok(Some(found.constant)) };
        if run_constant_autoload(env, found.owner, found.constant, crate::symbol_object::SymbolRef::expect_ptr(name), loader)? {
            return probe().map(|found| found.map(|found| found.constant));
        }
    }
}

// A module pointer from the native side as a handle; null and non-modules
// are None.
fn module_handle(module: *mut c_void) -> Option<crate::module_object::ModuleRef> {
    crate::module_object::ModuleRef::from_value(Value::from_bits(module as u64))
}

fn probe_compiled_constant(
    lock: &crate::gc::GcLock,
    scope: Option<crate::module_object::ModuleRef>,
    mut lexical: Option<crate::lexical_scope::ScopeRef>,
    name: crate::symbol_object::SymbolRef,
    mode: LookupMode,
    object: Option<crate::module_object::ModuleRef>,
    basic_object: Option<crate::module_object::ModuleRef>,
) -> Option<(ConstantRef, crate::module_object::ModuleRef)> {
    if matches!(mode, LookupMode::Lexical) {
        while let Some(current) = lexical {
            let (parent, module) = lexical_scope::links(current);
            if let Some(found) = module_handle(module).and_then(|module| module.probe_constant(lock, name)) {
                return Some(found);
            }
            lexical = parent;
        }
    }

    let found = match scope {
        None => None,
        Some(scope) if matches!(mode, LookupMode::Own) => scope.probe_constant(lock, name),
        Some(scope) => {
            let boundaries = if matches!(mode, LookupMode::Qualified) && (Some(scope) == object || Some(scope) == basic_object) {
                (None, None)
            } else {
                (object, basic_object)
            };
            crate::module_object::find_in_constant_hierarchy(lock, Some(scope), name, boundaries.0, boundaries.1)
        }
    };
    if found.is_none() && matches!(mode, LookupMode::Lexical) {
        return crate::module_object::find_in_constant_hierarchy(lock, object, name, None, None);
    }
    found
}

// What a lookup reports about the constant it found.
fn snapshot_of(lock: &crate::gc::GcLock, constant: ConstantRef) -> ConstantSnapshot {
    with_data(lock, constant, |data| {
        let (value, has_value) = match data.entry {
            ConstantEntry::Value(value) => (value, true),
            ConstantEntry::Autoload { .. } => (Value::NIL, false),
        };
        ConstantSnapshot { value, has_value, is_private: data.is_private, is_deprecated: data.is_deprecated }
    })
}

pub(crate) fn nat_rust_read_compiled_constant(
    env: crate::env::EnvRef,
    namespace: Value,
    lexical: Option<crate::lexical_scope::ScopeRef>,
    name: *mut c_void,
    mode: LookupMode,
    failure: MissingConstant,
    autoload: bool,
    object: *mut c_void,
    basic_object: *mut c_void,
    present: &mut bool,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        let scope = if matches!(mode, LookupMode::Lexical) {
            lexical.map_or(null_mut(), |lexical| lexical_scope::links(lexical).1)
        } else {
            let module = nat_rust_constant_module(namespace);
            if !module.is_null() {
                module
            } else if matches!(mode, LookupMode::Own) {
                crate::object::constant_namespace_class(namespace)
            } else {
                return invalid_constant_namespace(env, namespace).map(Some);
            }
        };
        let cache_scope = match mode {
            LookupMode::Lexical => Some(LookupScope::Lexical(lexical)),
            LookupMode::Qualified => module_handle(scope).map(LookupScope::Qualified),
            LookupMode::Own => None,
        };
        let symbol = crate::symbol_object::SymbolRef::expect_ptr(name);
        if let Some(value) = cache_scope.and_then(|key| crate::thread_object::with_constant_cache(|cache| cache.get(key, symbol)).flatten())
        {
            return Ok(Some(value));
        }
        let diagnostic_scope = if scope.is_null() { object } else { scope };
        let mut snapshot = ConstantSnapshot { value: Value::NIL, has_value: false, is_private: false, is_deprecated: false };
        let mut probe = || {
            let found = {
                let lock = crate::gc::GcLock::new();
                let found = probe_compiled_constant(
                    &lock,
                    module_handle(scope),
                    lexical,
                    symbol,
                    mode,
                    module_handle(object),
                    module_handle(basic_object),
                )
                .map(|hit| Found::new(&lock, hit));
                if let Some(found) = &found {
                    snapshot = snapshot_of(&lock, found.constant);
                    if let Some(scope) = cache_scope {
                        let visible = !snapshot.is_private || matches!(scope, LookupScope::Lexical(_));
                        if snapshot.has_value && visible && !snapshot.is_deprecated {
                            crate::thread_object::with_constant_cache(|cache| {
                                cache.store(&lock, CachedConstant { scope, name: symbol, value: snapshot.value })
                            });
                        }
                    }
                }
                found
            };
            if found.is_some() {
                if matches!(mode, LookupMode::Qualified) && snapshot.is_private {
                    nat_rust_raise_private_constant(env, diagnostic_scope, name)?;
                }
            }
            Ok(found)
        };
        let constant = if autoload { resolve_autoload(env, probe)? } else { probe()?.map(|found| found.constant) };
        if constant.is_none() {
            if matches!(failure, MissingConstant::Ignore) {
                return Ok(None);
            }
            return handle_missing_constant(env, diagnostic_scope, Value::from_bits(name as u64), failure).map(Some);
        }

        if snapshot.is_deprecated {
            nat_rust_warn_deprecated_constant(env, Value::from_bits(diagnostic_scope as u64), name)?;
        }
        Ok(snapshot.has_value.then_some(snapshot.value))
    })();
    {
        write_value_outcome(
            outcome.map(|value| {
                *present = value.is_some();
                value.unwrap_or(Value::NIL)
            }),
            payload,
        )
    }
}

// One component of a constant path, looked up in `scope` (and its
// ancestors when `inherit`). The caller holds the lookup lock.
fn find_constant_path_member(
    lock: &crate::gc::GcLock,
    scope: Option<crate::module_object::ModuleRef>,
    name: crate::symbol_object::SymbolRef,
    object: Option<crate::module_object::ModuleRef>,
    basic_object: Option<crate::module_object::ModuleRef>,
    inherit: bool,
    first: bool,
    is_module: bool,
) -> Option<(ConstantRef, crate::module_object::ModuleRef)> {
    if !inherit {
        return scope?.probe_constant(lock, name);
    }
    let include_object = first || scope == object || scope == basic_object;
    let (object_boundary, basic_boundary) = if include_object { (None, None) } else { (object, basic_object) };
    let constant = crate::module_object::find_in_constant_hierarchy(lock, scope, name, object_boundary, basic_boundary);
    if constant.is_none() && first && is_module {
        return crate::module_object::find_in_constant_hierarchy(lock, object, name, None, None);
    }
    constant
}

// The offset of the first `::` in `path`.
fn path_separator(path: &[u8]) -> Option<usize> {
    path.windows(2).position(|pair| pair == b"::")
}

/// Looks up `path` (`A::B::C`, or a Symbol's single name) from `receiver`.
/// `path` is a private copy, so callbacks can't change it.
pub(crate) fn nat_rust_query_constant_path(
    env: crate::env::EnvRef,
    receiver: Value,
    name: Value,
    mut path: &[u8],
    is_symbol: bool,
    encoding: *mut c_void,
    inherit: bool,
    defined_only: bool,
    object: *mut c_void,
    basic_object: *mut c_void,
) -> RubyResult<Value> {
    let outcome = (|| {
        let mut value = receiver;
        let mut first = true;
        if !is_symbol && path.starts_with(b"::") {
            value = Value::from_bits(object as u64);
            path = &path[2..];
        }
        loop {
            let separator = if is_symbol { None } else { path_separator(path) };
            // An empty component or a trailing separator invalidates the path
            // before lookup of the current component, even if it is absent.
            let length = if !is_symbol
                && !path.is_empty()
                && (path[0] == b':' || separator.is_some_and(|index| index.wrapping_add(2) == path.len()))
            {
                0
            } else {
                separator.unwrap_or(path.len())
            };
            let mut result = 0;
            let symbol = nat_rust_intern_constant_component(env, name, path, length, is_symbol, encoding)? as *mut c_void;
            let mut is_module = false;
            let scope = nat_rust_constant_path_scope(env, value, name, &mut is_module)? as *mut c_void;
            let probe = || {
                let lock = crate::gc::GcLock::new();
                Ok(find_constant_path_member(
                    &lock,
                    module_handle(scope),
                    crate::symbol_object::SymbolRef::expect_ptr(symbol),
                    module_handle(object),
                    module_handle(basic_object),
                    inherit,
                    first,
                    is_module,
                )
                .map(|hit| Found::new(&lock, hit)))
            };

            if defined_only && separator.is_none() {
                return Ok(Value::from_bool(probe()?.is_some()));
            }

            let constant = resolve_autoload(env, probe)?;
            if defined_only {
                let Some(constant) = constant else {
                    return Ok(Value::from_bool(false));
                };
                let (entry, is_deprecated) = with_data(&crate::gc::GcLock::new(), constant, |data| (data.entry, data.is_deprecated));
                let ConstantEntry::Value(intermediate) = entry else {
                    return Ok(Value::from_bool(false));
                };
                if is_deprecated {
                    nat_rust_warn_deprecated_constant(env, Value::from_bits(scope as u64), symbol)?;
                }
                value = intermediate;
            } else {
                let status = { nat_rust_read_constant_path_value(env, scope, symbol, constant, &mut result) };
                value = read_value_outcome(status, result)?;
            }
            let Some(separator) = separator else { return Ok(value) };
            let consumed = separator.wrapping_add(2);
            path = path.get(consumed..).unwrap_or(&[]);
            first = false;
        }
    })();
    outcome
}

// Kernel's autoload methods use the enclosing lexical module, or Object at top level.
fn autoload_scope(env: crate::env::EnvRef) -> Value {
    let module = crate::env::caller_lexical_scope(env)
        .map(|scope| lexical_scope::links(scope).1)
        .unwrap_or_else(|| crate::global_env::global_env().class(crate::object::BuiltinClass::Object));
    Value::from_bits(module as u64)
}

crate::rust_method::rust_method!(nat_rust_kernel_autoload_p, |env, _, args, _, _| {
    nat_rust_query_autoload(env, autoload_scope(env), args.get(0), args.len() < 2 || args.get(1).is_truthy())
});

crate::rust_method::rust_method!(nat_rust_kernel_autoload_relative, |env, _, args, _, block| {
    autoload_relative(env, autoload_scope(env), args.get(0), args.get(1), block.cell())
});

crate::rust_method::rust_method!(nat_rust_module_autoload_relative, |env, owner, args, _, block| {
    autoload_relative(env, owner, args.get(0), args.get(1), block.cell())
});

fn autoload_relative(
    env: crate::env::EnvRef,
    owner: Value,
    name: Value,
    file: Value,
    loader: Option<crate::block::BlockRef>,
) -> RubyResult<Value> {
    let name = crate::module_object::symbol_argument(env, name)?;
    let file = crate::dir_object::path_argument(env, file)?;
    let path = crate::file_object::relative_feature_path(env, file)?;
    nat_rust_validate_constant_name(env, name.to_bits() as *mut c_void)?;
    let owner = crate::module_object::ModuleRef::from_value(owner).unwrap_or_else(|| crate::abort());
    // An absent feature fails on lookup, never at registration.
    let loader = loader.unwrap_or_else(|| crate::block::native_block(owner.value(), missing_autoload, path, 0));
    let lock = crate::gc::GcLock::new();
    register_autoload(&lock, env, owner, crate::symbol_object::SymbolRef::expect(name), loader, path)
}

unsafe extern "C" fn missing_autoload(env: crate::env::EnvRef, _: Value, path: Value, payload: &mut u64) -> Status {
    use crate::errors::Part;
    write_value_outcome(crate::errors::raise(env, c"LoadError", &[Part::Text(b"cannot load such file -- "), Part::Display(path)]), payload)
}

pub(crate) fn register_autoload(
    lock: &crate::gc::GcLock,
    env: crate::env::EnvRef,
    owner: crate::module_object::ModuleRef,
    name: crate::symbol_object::SymbolRef,
    block: crate::block::BlockRef,
    path: Value,
) -> RubyResult<Value> {
    if owner.constant(lock, name).is_some_and(|constant| constant_has_value(lock, constant)) {
        return Ok(Value::NIL);
    }
    crate::module_object::check_module_mutable(env, owner.value())?;
    let constant = create_autoload_cell(name, block, path)?;
    owner.set_constant(lock, name, constant);
    Ok(Value::NIL)
}

/// The pending autoload path for `name` in the owner or, when requested, its ancestors.
pub(crate) fn find_autoload(
    lock: &crate::gc::GcLock,
    owner: Option<crate::module_object::ModuleRef>,
    name: crate::symbol_object::SymbolRef,
    inherit: bool,
) -> Option<Value> {
    let mut current = owner;
    while let Some(module) = current {
        if let Some((constant, _)) = module.probe_constant(lock, name) {
            if let Some((_, path)) = with_data(lock, constant, |data| data.pending_autoload()) {
                return Some(Value::from_bits(path as u64));
            }
        }
        if !inherit {
            break;
        }
        current = module.next_ancestor();
    }
    None
}

pub(crate) fn nat_rust_query_autoload(env: crate::env::EnvRef, owner: Value, name: Value, inherit: bool) -> RubyResult<Value> {
    let outcome = (|| {
        let name = crate::module_object::symbol_ref_argument(env, name)?;
        let lock = crate::gc::GcLock::new();
        Ok(find_autoload(&lock, module_handle(owner.to_bits() as *mut c_void), name, inherit).unwrap_or(Value::NIL))
    })();
    outcome
}

/// # Safety
///
/// The caller holds the GC lock and supplies live cells, an interned name, the
/// owner's table slot.
pub(crate) unsafe fn nat_rust_install_constant(
    lock: &crate::gc::GcLock,
    env: Option<crate::env::EnvRef>,
    owner_module: crate::module_object::ModuleRef,
    root: *mut c_void,
    name_symbol: crate::symbol_object::SymbolRef,
    value: Value,
) -> RubyResult<Value> {
    let (owner, name) = (owner_module.as_void(), name_symbol.as_void());
    let outcome = (|| {
        let constant = create_constant_cell(name, value);
        if let Some(env) = env {
            let site = env_file_line(env);
            with_data(lock, constant, |data| (data.file, data.line) = site);
        }
        if let Some(previous) = owner_module.constant(lock, name_symbol) {
            let (is_private, is_deprecated, entry, file, line) =
                with_data(lock, previous, |data| (data.is_private, data.is_deprecated, data.entry, data.file, data.line));
            with_data(lock, constant, |data| (data.is_private, data.is_deprecated) = (is_private, is_deprecated));
            if let Some(env) = env.filter(|_| matches!(entry, ConstantEntry::Value(_))) {
                // Definition sites are NUL-terminated strings from compiled code.
                let file = (!file.is_null()).then(|| unsafe { core::ffi::CStr::from_ptr(file) });
                nat_rust_warn_constant_redefined(env, owner, name, file, line)?;
            }
        }
        owner_module.set_constant(lock, name_symbol, constant);

        let module = nat_rust_constant_module(value);
        if module.is_null() {
            return Ok(value);
        }
        if let Some(cyclic_owner) = assign_module_owner(module, owner, root) {
            nat_rust_assign_constant_name(module, name, null_mut(), cyclic_owner)?;
            let mut attached = module;
            let mut singleton = nat_rust_constant_module_singleton(module);
            while !singleton.is_null() {
                nat_rust_assign_constant_name(singleton, name, attached, null_mut())?;
                attached = singleton;
                singleton = nat_rust_constant_module_singleton(singleton);
            }
        }
        Ok(value)
    })();
    outcome
}

pub(crate) fn nat_rust_assign_compiled_constant(
    env: crate::env::EnvRef,
    namespace: Value,
    name: *mut c_void,
    value: Value,
    strict: bool,
    scope: Option<crate::lexical_scope::ScopeRef>,
    root: Value,
    main: Value,
    payload: &mut u64,
) -> Status {
    let owner = if strict && namespace.to_bits() != main.to_bits() {
        if nat_rust_constant_module(namespace).is_null() {
            return crate::write_value_outcome(invalid_constant_namespace(env, namespace), payload);
        }
        namespace
    } else if let (false, Some(scope)) = (strict, scope) {
        let (_, module) = lexical_scope::links(scope);
        Value::from_bits(module as u64)
    } else {
        root
    };
    crate::write_value_outcome(nat_rust_assign_constant_locked(Some(env), owner, name, value), payload)
}

pub(crate) fn nat_rust_assign_reflected_constant(env: crate::env::EnvRef, owner: Value, name: Value, value: Value) -> RubyResult<Value> {
    let outcome = (|| {
        let name = define_method_name(env, name)?.to_bits() as *mut c_void;
        nat_rust_validate_constant_name(env, name)?;
        nat_rust_assign_constant_locked(Some(env), owner, name, value)
    })();
    outcome
}

/// Removes, hides, shows, or deprecates the constant `name` in `module`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn nat_rust_apply_constant_mutation(
    lock: &crate::gc::GcLock,
    env: crate::env::EnvRef,
    owner: Value,
    module: crate::module_object::ModuleRef,
    name: crate::symbol_object::SymbolRef,
    operation: ConstantMutation,
    deprecated: &mut bool,
    payload: &mut u64,
) -> Status {
    let constant =
        if matches!(operation, ConstantMutation::Remove) { module.take_constant(lock, name) } else { module.constant(lock, name) };
    let Some(constant) = constant else {
        return crate::write_value_outcome(constant_not_defined(env, owner, name.as_void()), payload);
    };
    let value = with_data(lock, constant, |data| match operation {
        ConstantMutation::Remove => {
            *deprecated = data.is_deprecated;
            match data.entry {
                ConstantEntry::Value(value) => value,
                ConstantEntry::Autoload { .. } => Value::NIL,
            }
        }
        ConstantMutation::Private | ConstantMutation::Public => {
            data.is_private = matches!(operation, ConstantMutation::Private);
            invalidate_cache();
            Value::NIL
        }
        ConstantMutation::Deprecate => {
            data.is_deprecated = true;
            invalidate_cache();
            Value::NIL
        }
    });
    write_value_outcome(Ok(value), payload)
}

pub(crate) fn nat_rust_mutate_constants(
    env: crate::env::EnvRef,
    owner: Value,
    args: crate::rust_method::MethodArgs,
    count: usize,
    operation: ConstantMutation,
) -> RubyResult<Value> {
    let outcome = (|| {
        let mut result = 0;
        let removing = matches!(operation, ConstantMutation::Remove);
        if !removing {
            crate::module_object::check_module_mutable(env, owner)?;
        }
        let mut index = 0usize;
        while index < count {
            let name = args.get(index);
            let name = crate::module_object::symbol_ref_argument(env, name)?;
            if removing {
                nat_rust_validate_constant_name(env, name.as_void())?;
                crate::module_object::check_module_mutable(env, owner)?;
            }
            let mut deprecated = false;
            let status = nat_rust_apply_constant_mutation_locked(env, owner, name, operation, &mut deprecated, &mut result);
            let value = read_value_outcome(status, result)?;
            if removing {
                if deprecated {
                    nat_rust_warn_deprecated_constant(env, owner, name.as_void())?;
                }
                return Ok(value);
            }
            index = index.wrapping_add(1);
        }
        Ok(owner)
    })();
    outcome
}

/// The names of the public constants in `table`.
pub(crate) fn public_constant_names(lock: &crate::gc::GcLock, table: Option<&Constants>) -> alloc::vec::Vec<*mut c_void> {
    let Some(table) = table else { return alloc::vec::Vec::new() };
    table.entries().filter(|entry| !with_data(lock, entry.value, |data| data.is_private)).map(|entry| entry.name).collect()
}

/// # Safety
///
/// `visitor` comes from the collector.
pub(crate) unsafe fn nat_rust_trace_constant_table(table: &Constants, visitor: *mut c_void) {
    for entry in table.entries() {
        let (name, constant) = ((*entry).name, (*entry).value);
        unsafe { nat_rust_visit_cell(visitor, name) };
        unsafe { nat_rust_visit_cell(visitor, constant.as_void()) };
    }
}

#[derive(Clone, Copy)]
enum ConstantEntry {
    Value(Value),
    Autoload { loader: crate::block::BlockRef, path: *mut c_void },
}

// C++ provides inline storage and the collector's Cell header.
pub(crate) struct ConstantData {
    name: *mut c_void,
    entry: ConstantEntry,
    is_private: bool,
    is_deprecated: bool,
    // Where Ruby code assigned the constant, for redefinition warnings.
    file: *const c_char,
    line: usize,
}

const _: () = assert!(core::mem::size_of::<ConstantData>() <= 64);
const _: () = assert!(core::mem::align_of::<ConstantData>() <= 8);

impl ConstantData {
    fn new(name: *mut c_void, entry: ConstantEntry) -> Self {
        Self { name, entry, is_private: false, is_deprecated: false, file: core::ptr::null(), line: 0 }
    }

    fn pending_autoload(&self) -> Option<(crate::block::BlockRef, *mut c_void)> {
        let ConstantEntry::Autoload { loader, path } = self.entry else { return None };
        Some((loader, path))
    }
}

fn constant_has_value(lock: &crate::gc::GcLock, constant: ConstantRef) -> bool {
    with_data(lock, constant, |data| matches!(data.entry, ConstantEntry::Value(_)))
}

const _: () = assert!(!core::mem::needs_drop::<ConstantData>());

// During an autoload the loading thread sees the real table, including
// provisional definitions. Other threads must see the registration until
// the whole file has finished, even after a class body starts executing.
#[derive(Clone, Copy)]
struct Autoload {
    owner: crate::module_object::ModuleRef,
    name: crate::symbol_object::SymbolRef,
    registration: ConstantRef,
    thread: Value,
}

static LOADING: crate::gc::GcCell<alloc::vec::Vec<Autoload>> = crate::gc::GcCell::new(alloc::vec::Vec::new());

pub(crate) fn loading_constant(
    _lock: &crate::gc::GcLock,
    owner: crate::module_object::ModuleRef,
    name: crate::symbol_object::SymbolRef,
) -> Option<ConstantRef> {
    LOADING.with_ref(|loads| {
        loads
            .iter()
            .find(|load| {
                load.owner == owner && load.name == name && load.thread.to_bits() != crate::thread_object::current_thread_value().to_bits()
            })
            .map(|load| load.registration)
    })
}

impl Autoload {
    fn conflicts(&self, lock: &crate::gc::GcLock, other: &Self) -> bool {
        if self.thread.to_bits() == other.thread.to_bits() {
            return false;
        }
        if self.owner == other.owner && self.name == other.name {
            return true;
        }
        // Multiple constants can be registered for the same feature.
        let path = |load: &Self| with_data(lock, load.registration, |data| data.pending_autoload().unwrap_or_else(|| crate::abort()).1);
        crate::string_object::nat_rust_string_eql(path(self), Value::from_bits(path(other) as u64))
    }

    fn restore(&self, lock: &crate::gc::GcLock) {
        // Roll back a provisional value but preserve a new registration.
        if self.owner.constant(lock, self.name).map_or(true, |constant| constant_has_value(lock, constant)) {
            self.owner.set_constant(lock, self.name, self.registration);
        }
    }
}

/// # Safety
///
/// The collector provides a live visitor while all threads are stopped.
pub(crate) unsafe fn trace_autoloads(visitor: *mut c_void) {
    LOADING.with_ref(|loads| {
        for load in loads {
            unsafe {
                nat_rust_visit_cell(visitor, load.owner.as_void());
                nat_rust_visit_cell(visitor, load.registration.as_void());
                nat_rust_visit_value(visitor, load.thread);
            }
        }
    });
}

pub(crate) fn reset_autoloads_after_fork() {
    let thread = crate::thread_object::current_thread_value();
    let lock = crate::gc::GcLock::new();
    while let Some(load) = LOADING.with(|loads| {
        let index = loads.iter().rposition(|load| load.thread.to_bits() != thread.to_bits())?;
        Some(loads.remove(index))
    }) {
        load.restore(&lock);
    }
}

/// # Safety
///
/// The initialized payload and its children stay live during the C++ visitor
/// callbacks. The visitor and outcome slots must be valid.
pub(crate) unsafe fn nat_rust_trace_constant(data: *const ConstantData, visitor: *mut c_void) {
    let data = unsafe { &*data };
    unsafe { nat_rust_visit_cell(visitor, data.name) };
    match data.entry {
        ConstantEntry::Value(value) => unsafe { nat_rust_visit_value(visitor, value) },
        ConstantEntry::Autoload { loader, path } => {
            unsafe { nat_rust_visit_cell(visitor, path) };
            unsafe { nat_rust_visit_cell(visitor, loader.as_void()) };
        }
    }
}

fn run_constant_autoload(
    env: crate::env::EnvRef,
    owner: crate::module_object::ModuleRef,
    constant: ConstantRef,
    name: crate::symbol_object::SymbolRef,
    loader: crate::block::BlockRef,
) -> RubyResult<bool> {
    let load = Autoload { owner, name, registration: constant, thread: crate::thread_object::current_thread_value() };
    {
        let lock = crate::gc::GcLock::new();
        if LOADING.with_ref(|loads| loads.iter().any(|other| load.conflicts(&lock, other))) {
            drop(lock);
            // Stay interruptible and re-probe after waiting. The other
            // thread may have published, replaced or restored this entry.
            let _sleeping = crate::thread_object::Sleeping::start();
            crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::Blocking)?;
            crate::thread_object::pause_briefly();
            return Ok(false);
        }
        if owner.constant(&lock, name) != Some(constant) {
            return Ok(false);
        }
        owner.take_constant(&lock, name);
        LOADING.with(|loads| loads.push(load));
    }

    let mut detail = 0;
    let status = nat_rust_run_autoload_block(env, loader, &mut detail);
    let result = read_outcome(status, detail);
    let lock = crate::gc::GcLock::new();
    LOADING.with(|loads| loads.retain(|other| other.registration != constant));
    if result.is_err() {
        load.restore(&lock);
    }
    result.map(|_| true)
}

fn invalid_constant_namespace(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Inspect(value), Part::Text(b" is not a class/module")]);
    outcome
}

fn constant_not_defined(env: crate::env::EnvRef, owner: Value, name: *mut c_void) -> RubyResult<Value> {
    use crate::errors::Part;
    let outcome = {
        let name = Value::from_bits(name as u64);
        let parts = [Part::Text(b"constant "), Part::Display(owner), Part::Text(b"::"), Part::Display(name), Part::Text(b" not defined")];
        crate::errors::raise_name_error(env, name, &parts)
    };
    outcome
}

// object_layout.cpp checks this offset.
fn constant_data(constant: ConstantRef) -> *mut ConstantData {
    unsafe { core::ptr::addr_of_mut!((*constant.as_ptr()).data) }
}

// Constant cells are shared between threads; the GC lock guards their data.
// `use_data` must not reach another `with_data` on the same cell.
fn with_data<R>(_lock: &crate::gc::GcLock, constant: ConstantRef, use_data: impl FnOnce(&mut ConstantData) -> R) -> R {
    use_data(unsafe { &mut *constant_data(constant) })
}

fn nat_rust_validate_constant_name(env: crate::env::EnvRef, name: *mut c_void) -> RubyResult<u64> {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let outcome: RubyResult<u64> = if crate::symbol_object::is_constant_name(symbol) {
        Ok(0)
    } else {
        crate::errors::raise_name_error(env, symbol, &[Part::Text(b"wrong constant name "), crate::symbol_object::name_part(symbol)])
    };
    outcome
}

// The value as a module, or null.
fn nat_rust_constant_module(value: Value) -> *mut c_void {
    let kind = crate::object::type_of(value);
    if kind == crate::object::MODULE || kind == crate::object::CLASS {
        value.to_bits() as *mut c_void
    } else {
        core::ptr::null_mut()
    }
}

fn nat_rust_raise_private_constant(env: crate::env::EnvRef, scope: *mut c_void, name: *mut c_void) -> RubyResult<u64> {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let object = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object);
    let outcome: RubyResult<u64> = if scope == object {
        crate::errors::raise_name_error(
            env,
            symbol,
            &[Part::Text(b"private constant ::"), crate::symbol_object::name_part(symbol), Part::Text(b" referenced")],
        )
    } else {
        crate::errors::raise_name_error(
            env,
            symbol,
            &[
                Part::Text(b"private constant "),
                Part::Inspect(Value::from_bits(scope as u64)),
                Part::Text(b"::"),
                crate::symbol_object::name_part(symbol),
                Part::Text(b" referenced"),
            ],
        )
    };
    outcome
}

// "constant Owner::NAME is deprecated", or "::NAME" at the top level.
fn nat_rust_warn_deprecated_constant(env: crate::env::EnvRef, owner: Value, name: *mut c_void) -> RubyResult<u64> {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let object = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object);
    let outcome = if owner.to_bits() == object as u64 {
        crate::errors::deprecation_warn(
            env,
            &[Part::Text(b"constant ::"), crate::symbol_object::name_part(symbol), Part::Text(b" is deprecated")],
        )
    } else {
        crate::errors::deprecation_warn(
            env,
            &[
                Part::Text(b"constant "),
                Part::Inspect(owner),
                Part::Text(b"::"),
                crate::symbol_object::name_part(symbol),
                Part::Text(b" is deprecated"),
            ],
        )
    };
    outcome.map(|_| 0)
}

// Interns one component of a constant path, raising NameError when it isn't
// a valid constant name.
fn nat_rust_intern_constant_component(
    env: crate::env::EnvRef,
    name: Value,
    path: &[u8],
    length: usize,
    is_symbol: bool,
    encoding: *mut c_void,
) -> RubyResult<u64> {
    use crate::errors::{raise_name_error, Part};
    let outcome = (|| {
        if !is_symbol && length == 0 {
            return raise_name_error(env, name, &[Part::Text(b"wrong constant name "), Part::Display(name)]);
        }
        let symbol = if is_symbol { name } else { crate::symbol_object::intern_symbol(&path[..length], encoding)? };
        if !crate::symbol_object::is_constant_name(symbol) {
            let subject = if is_symbol { symbol } else { crate::string_object::string_from_slice(path, encoding)? };
            return raise_name_error(env, subject, &[Part::Text(b"wrong constant name "), Part::Text(&path[..length])]);
        }
        Ok(symbol.to_bits())
    })();
    outcome
}

// The module a constant path component names, raising TypeError for any
// other value.
fn nat_rust_constant_path_scope(env: crate::env::EnvRef, value: Value, name: Value, is_module: &mut bool) -> RubyResult<u64> {
    let object_type = crate::object::type_of(value);
    let outcome = if object_type == crate::object::MODULE || object_type == crate::object::CLASS {
        *is_module = object_type == crate::object::MODULE;
        Ok(value.to_bits())
    } else {
        use crate::errors::Part;
        crate::errors::raise(env, c"TypeError", &[Part::Display(name), Part::Text(b" does not refer to class/module")])
    };
    outcome
}

/// A constant's value, warning when it is deprecated, or `scope.const_missing`
/// when there is no value.
fn nat_rust_read_constant_path_value(
    env: crate::env::EnvRef,
    scope: *mut c_void,
    symbol: *mut c_void,
    constant: Option<ConstantRef>,
    payload: &mut u64,
) -> Status {
    if let Some(constant) = constant {
        let (entry, is_deprecated) = with_data(&crate::gc::GcLock::new(), constant, |data| (data.entry, data.is_deprecated));
        if let ConstantEntry::Value(value) = entry {
            if is_deprecated {
                if let Err(exit) = nat_rust_warn_deprecated_constant(env, Value::from_bits(scope as u64), symbol) {
                    return crate::write_outcome(Err(exit), payload);
                }
            }
            *payload = value.to_bits();
            return Status::Ok;
        }
    }
    let outcome = crate::send_with_arguments(env, Value::from_bits(scope as u64), c"const_missing", &[Value::from_bits(symbol as u64)]);
    write_value_outcome(outcome, payload)
}

// With $VERBOSE set, warns that a constant was already initialized and
// where it was first defined.
fn nat_rust_warn_constant_redefined(
    env: crate::env::EnvRef,
    owner: *mut c_void,
    name: *mut c_void,
    file: Option<&core::ffi::CStr>,
    line: usize,
) -> RubyResult<u64> {
    use crate::errors::Part;
    let outcome = (|| {
        if crate::read_global(env, c"$VERBOSE")?.is_nil() {
            return Ok(0);
        }
        let symbol = Value::from_bits(name as u64);
        let object = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object);
        if owner == object {
            crate::errors::warn(env, &[Part::Text(b"already initialized constant "), crate::symbol_object::name_part(symbol)])?;
        } else {
            let owner_name = crate::module_object::module_name(owner, true)?.unwrap_or(Value::NIL);
            crate::errors::warn(
                env,
                &[
                    Part::Text(b"already initialized constant "),
                    Part::Display(owner_name),
                    Part::Text(b"::"),
                    crate::symbol_object::name_part(symbol),
                ],
            )?;
        }
        if let Some(file) = file {
            let message = crate::errors::message(
                env,
                &[
                    Part::CText(file),
                    Part::Text(b":"),
                    Part::Integer(line as i64),
                    Part::Text(b": warning: previous definition of "),
                    crate::symbol_object::name_part(symbol),
                    Part::Text(b" was here"),
                ],
            )?;
            let stderr = crate::read_global(env, c"$stderr")?;
            crate::send_with_arguments(env, stderr, c"puts", &[message])?;
        }
        Ok(0)
    })();
    outcome
}

const CONSTANT_CELL_KIND: u8 = 3;
#[repr(C)]
pub(crate) struct ConstantCell {
    header: crate::gc::CellHeader,
    data: ConstantData,
}

unsafe impl crate::gc::CellType for ConstantCell {
    const KIND: u8 = CONSTANT_CELL_KIND;
}

/// A live constant cell.
pub(crate) type ConstantRef = crate::gc::CellRef<ConstantCell>;

const _: () = assert!(core::mem::offset_of!(ConstantCell, data) == 8);
// The C++ handle reserves 64 bytes for ConstantData.
const CONSTANT_CELL_SIZE: usize = core::mem::offset_of!(ConstantCell, data) + 64;

fn allocate_constant_cell(data: ConstantData) -> ConstantRef {
    let cell = crate::gc::nat_rust_heap_allocate(CONSTANT_CELL_SIZE);
    if cell.is_null() {
        crate::abort();
    }
    unsafe {
        cell.write(CONSTANT_CELL_KIND);
        core::ptr::addr_of_mut!((*cell.cast::<ConstantCell>()).data).write(data);
    }
    unsafe { ConstantRef::new_unchecked(cell.cast()) }
}

fn create_constant_cell(name: *mut c_void, value: Value) -> ConstantRef {
    allocate_constant_cell(ConstantData::new(name, ConstantEntry::Value(value)))
}

/// An autoload constant. The path is frozen, copying it first if needed.
fn create_autoload_cell(name: crate::symbol_object::SymbolRef, loader: crate::block::BlockRef, path: Value) -> RubyResult<ConstantRef> {
    let mut pointer = path.to_bits() as *mut c_void;
    if !crate::object::value_is_frozen(path) {
        let copy = crate::string_object::string_from_slice(
            &crate::string_object::string_to_vec(pointer),
            crate::string_object::string_encoding(pointer),
        )?;
        crate::object::nat_rust_freeze_value(copy);
        pointer = copy.to_bits() as *mut c_void;
    }
    Ok(allocate_constant_cell(ConstantData::new(name.as_void(), ConstantEntry::Autoload { loader, path: pointer })))
}

fn nat_rust_constant_module_singleton(module: *mut c_void) -> *mut c_void {
    crate::object::existing_singleton_class(Value::from_bits(module as u64))
        .map_or(core::ptr::null_mut(), |class| class.to_bits() as *mut c_void)
}

// Names a module after the constant it was assigned to: "#<Class:Owner>"
// for a singleton class, "Owner::Name" when its owner can't be named yet,
// otherwise just the constant's name.
fn nat_rust_assign_constant_name(
    module: *mut c_void,
    name: *mut c_void,
    attached: *mut c_void,
    cyclic_owner: *mut c_void,
) -> RubyResult<u64> {
    let outcome = (|| {
        let mut full = crate::byte_buffer::Bytes::new();
        let push_string = |full: &mut crate::byte_buffer::Bytes, string: Value| -> crate::byte_buffer::ByteResult<()> {
            let pointer = string.to_bits() as *mut c_void;
            let bytes_copy = crate::string_object::string_to_vec(pointer);
            let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
            let mut index = 0;
            while index < length {
                full.push(bytes[index])?;
                index = index.wrapping_add(1);
            }
            Ok(())
        };
        let symbol_name = crate::symbol_object::symbol_name(name)?;
        if !attached.is_null() {
            full.extend(b"#<Class:")?;
            push_string(&mut full, crate::module_object::module_name(attached, true)?.unwrap_or(Value::NIL))?;
            full.push(b'>')?;
        } else if !cyclic_owner.is_null() {
            push_string(&mut full, crate::module_object::module_name(cyclic_owner, true)?.unwrap_or(Value::NIL))?;
            full.extend(b"::")?;
            push_string(&mut full, symbol_name)?;
        } else {
            push_string(&mut full, symbol_name)?;
        }
        crate::module_object::set_module_name_bytes(module, &full);
        Ok(0)
    })();
    outcome
}

/// Assigns a constant in `owner`, raising FrozenError first for a frozen
/// owner when `env` is given.
pub(crate) fn nat_rust_assign_constant_locked(
    env: Option<crate::env::EnvRef>,
    owner: Value,
    name: *mut c_void,
    value: Value,
) -> RubyResult<Value> {
    let lock = crate::gc::GcLock::new();
    let module = owner.to_bits() as *mut c_void;
    if let Some(env) = env {
        crate::assert_not_frozen_for(env, owner, owner)?;
    }
    let object = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object);
    unsafe {
        nat_rust_install_constant(
            &lock,
            env,
            crate::module_object::ModuleRef::expect_ptr(module),
            object,
            crate::symbol_object::SymbolRef::expect_ptr(name),
            value,
        )
    }
}

fn nat_rust_apply_constant_mutation_locked(
    env: crate::env::EnvRef,
    owner: Value,
    name: crate::symbol_object::SymbolRef,
    operation: ConstantMutation,
    deprecated: &mut bool,
    payload: &mut u64,
) -> Status {
    let lock = crate::gc::GcLock::new();
    let Some(module) = crate::module_object::ModuleRef::from_value(owner) else { crate::abort() };
    nat_rust_apply_constant_mutation(&lock, env, owner, module, name, operation, deprecated, payload)
}

// Runs an autoload's block with no arguments.
fn nat_rust_run_autoload_block(env: crate::env::EnvRef, block: crate::block::BlockRef, payload: &mut u64) -> Status {
    let args = crate::args::NativeArgs::empty();
    {
        crate::block::nat_rust_run_block_checked(Some(block), env, &args, None, Value::NIL, false, payload)
    }
}

/// The value of a constant defined directly in the owner, excluding autoloads.
pub(crate) fn own_constant_value(owner: Value, name: &[u8]) -> Option<Value> {
    let owner = crate::module_object::ModuleRef::from_value(owner)?;
    let scope = LookupScope::Own(owner);
    let name = crate::symbol_object::SymbolRef::expect(crate::symbol_object::intern_method_name(name).ok()?);
    if let Some(value) = crate::thread_object::with_constant_cache(|cache| cache.get(scope, name)).flatten() {
        return Some(value);
    }
    let lock = crate::gc::GcLock::new();
    let constant = owner.constant(&lock, name)?;
    let ConstantEntry::Value(value) = with_data(&lock, constant, |data| data.entry) else { return None };
    crate::thread_object::with_constant_cache(|cache| cache.store(&lock, CachedConstant { scope, name, value }));
    Some(value)
}
