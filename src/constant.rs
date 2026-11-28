use crate::{
    args::nat_rust_argument_value,
    env::env_file_line,
    instance_variables::{allocate, SymbolTable},
    lexical_scope,
    module_object::{assign_module_owner, define_method_name, nat_rust_check_module_mutable, nat_rust_find_in_constant_hierarchy, nat_rust_read_ancestor_links, probe_constant},
    nat_rust_append_symbol, nat_rust_visit_cell, nat_rust_visit_value, read_outcome,
    read_value_outcome, write_value_outcome, RubyResult, Status,
};
use crate::value::Value;
use core::ffi::{c_char, c_void};
use core::ptr::null_mut;

// The module owns this pointer and holds the collector lock for table access.
// Table nodes borrow constant cells owned by the Ruby heap.
pub(crate) type Constants = SymbolTable<*mut c_void>;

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


extern "C" {
    fn free(address: *mut c_void);
}

// A constant `scope` lacks: raises NameError, or calls `const_missing`.
fn handle_missing_constant(env: *mut c_void, scope: *mut c_void, name: Value, failure: MissingConstant, native_exception: *mut c_void) -> RubyResult<Value> {
    use crate::errors::Part;
    match failure {
        MissingConstant::Ignore => Ok(Value::NIL),
        MissingConstant::Raise => {
            let object = unsafe { (*crate::global_env::global_env_data()).classes[9] };
            if scope == object {
                crate::errors::raise_name_error(env, name, &[Part::Text(b"uninitialized constant "), Part::Display(name)], native_exception)
            } else {
                let parts = [Part::Text(b"uninitialized constant "), Part::Inspect(Value::from_bits(scope as u64)), Part::Text(b"::"), Part::Display(name)];
                crate::errors::raise_name_error(env, name, &parts, native_exception)
            }
        }
        MissingConstant::CallHook => crate::send_with_arguments(env, Value::from_bits(scope as u64), c"const_missing", &[name], native_exception),
    }
}

unsafe fn resolve_autoload(
    env: *mut c_void,
    receiver: Value,
    native_exception: *mut c_void,
    mut probe: impl FnMut(*mut *mut c_void) -> RubyResult<*mut c_void>,
) -> RubyResult<*mut c_void> {
    loop {
        let mut owner = null_mut();
        let constant = probe(&mut owner)?;
        if constant.is_null() {
            return Ok(constant);
        }
        let data = unsafe { &*constant_data(constant).cast::<ConstantData>() };
        if let Some((loader, _)) = data.pending_autoload() {
            let ran = unsafe {
                run_constant_autoload(env, receiver, owner, constant, data.name, loader, native_exception)
            }?;
            if ran {
                return probe(null_mut());
            }
        } else {
            return Ok(constant);
        }
    }
}

unsafe fn probe_compiled_constant(
    scope: *mut c_void, mut lexical: *mut c_void, name: *mut c_void, mode: LookupMode,
    object: *mut c_void, basic_object: *mut c_void, owner: *mut *mut c_void,
) -> *mut c_void {
    if matches!(mode, LookupMode::Lexical) {
        while !lexical.is_null() {
            let (parent, module) = unsafe { lexical_scope::links(lexical) };
            let found = unsafe { probe_constant(module, name, owner) };
            if !found.is_null() {
                return found;
            }
            lexical = parent;
        }
    }

    let found = if scope.is_null() {
        null_mut()
    } else if matches!(mode, LookupMode::Own) {
        unsafe { probe_constant(scope, name, owner) }
    } else {
        let boundaries = if matches!(mode, LookupMode::Qualified) && (scope == object || scope == basic_object) {
            (null_mut(), null_mut())
        } else {
            (object, basic_object)
        };
        unsafe { nat_rust_find_in_constant_hierarchy(scope, name, boundaries.0, boundaries.1, owner) }
    };
    if found.is_null() && matches!(mode, LookupMode::Lexical) {
        return unsafe { nat_rust_find_in_constant_hierarchy(object, name, null_mut(), null_mut(), owner) };
    }
    found
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies a writable snapshot.
/// The owner output may be null.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_probe_compiled_constant(
    scope: *mut c_void, lexical: *mut c_void, name: *mut c_void, mode: LookupMode,
    object: *mut c_void, basic_object: *mut c_void, owner: *mut *mut c_void,
    snapshot: *mut ConstantSnapshot,
) -> *mut c_void {
    let constant = unsafe { probe_compiled_constant(scope, lexical, name, mode, object, basic_object, owner) };
    if !constant.is_null() {
        let data = unsafe { &*constant_data(constant).cast::<ConstantData>() };
        let (value, has_value) = match data.entry {
            ConstantEntry::Value(value) => (value, true),
            ConstantEntry::Autoload { .. } => (Value::NIL, false),
        };
        unsafe { snapshot.write(ConstantSnapshot {
            value, has_value, is_private: data.is_private, is_deprecated: data.is_deprecated,
        }) };
    }
    constant
}

/// # Safety
///
/// The environment, lookup inputs and lexical chain must stay live across
/// loader callbacks. The result flag and both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_read_compiled_constant(
    env: *mut c_void, namespace: Value, receiver: Value, lexical: *mut c_void,
    name: *mut c_void, mode: LookupMode, failure: MissingConstant, autoload: bool,
    object: *mut c_void, basic_object: *mut c_void, present: *mut bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let scope = if matches!(mode, LookupMode::Lexical) {
            if lexical.is_null() { null_mut() } else { unsafe { lexical_scope::links(lexical) }.1 }
        } else {
            let module = unsafe { nat_rust_constant_module(namespace) };
            if !module.is_null() {
                module
            } else if matches!(mode, LookupMode::Own) {
                crate::object::constant_namespace_class(namespace)
            } else {
                let status = unsafe {
                    invalid_constant_namespace(env, namespace, native_exception, &mut result)
                };
                return read_value_outcome(status, result).map(Some);
            }
        };
        let diagnostic_scope = if scope.is_null() { object } else { scope };
        let mut snapshot = ConstantSnapshot {
            value: Value::NIL, has_value: false, is_private: false, is_deprecated: false,
        };
        let mut probe = |owner| {
            let mut result = 0;
            let status = unsafe {
                nat_rust_probe_compiled_constant_locked(
                    scope, lexical, name, mode, object, basic_object, owner, &mut snapshot,
                    native_exception, &mut result,
                )
            };
            let constant = read_outcome(status, result)? as *mut c_void;
            if !constant.is_null() && matches!(mode, LookupMode::Qualified) && snapshot.is_private {
                let status = unsafe {
                    nat_rust_raise_private_constant(env, diagnostic_scope, name, native_exception, &mut result)
                };
                read_outcome(status, result)?;
            }
            Ok(constant)
        };
        let constant = if autoload {
            unsafe { resolve_autoload(env, receiver, native_exception, probe) }?
        } else {
            probe(null_mut())?
        };
        if constant.is_null() {
            if matches!(failure, MissingConstant::Ignore) {
                return Ok(None);
            }
            return handle_missing_constant(env, diagnostic_scope, Value::from_bits(name as u64), failure, native_exception).map(Some);
        }

        if snapshot.is_deprecated {
            let status = unsafe {
                nat_rust_warn_deprecated_constant(env, Value::from_bits(diagnostic_scope as u64), name, native_exception, &mut result)
            };
            read_outcome(status, result)?;
        }
        Ok(snapshot.has_value.then_some(snapshot.value))
    })();
    unsafe {
        write_value_outcome(outcome.map(|value| {
            present.write(value.is_some());
            value.unwrap_or(Value::NIL)
        }), payload)
    }
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies live scopes and
/// an interned name. The owner slot is writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_constant_path_member(
    scope: *mut c_void,
    name: *mut c_void,
    object: *mut c_void,
    basic_object: *mut c_void,
    inherit: bool,
    first: bool,
    is_module: bool,
    owner: *mut *mut c_void,
) -> *mut c_void {
    if !inherit {
        return unsafe { probe_constant(scope, name, owner) };
    }
    let include_object = first || scope == object || scope == basic_object;
    let (object_boundary, basic_boundary) =
        if include_object { (null_mut(), null_mut()) } else { (object, basic_object) };
    let constant = unsafe {
        nat_rust_find_in_constant_hierarchy(scope, name, object_boundary, basic_boundary, owner)
    };
    if constant.is_null() && first && is_module {
        return unsafe {
            nat_rust_find_in_constant_hierarchy(object, name, null_mut(), null_mut(), owner)
        };
    }
    constant
}

unsafe fn path_separator(path: *const u8, len: usize) -> Option<usize> {
    let mut index = 0usize;
    while index.wrapping_add(1) < len {
        if unsafe { path.add(index).read() == b':' && path.add(index.wrapping_add(1)).read() == b':' } {
            return Some(index);
        }
        index = index.wrapping_add(1);
    }
    None
}

/// # Safety
///
/// The path bytes come from a stable native snapshot that outlives callbacks.
/// The environment, Ruby values, module handles and outcome slots are live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_query_constant_path(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    mut path: *const u8,
    mut remaining: usize,
    is_symbol: bool,
    encoding: *mut c_void,
    inherit: bool,
    defined_only: bool,
    object: *mut c_void,
    basic_object: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut value = receiver;
        let mut first = true;
        if !is_symbol && remaining >= 2 && unsafe { path.read() == b':' && path.add(1).read() == b':' } {
            value = Value::from_bits(object as u64);
            path = unsafe { path.add(2) };
            remaining = remaining.wrapping_sub(2);
        }
        loop {
            let separator = if is_symbol { None } else { unsafe { path_separator(path, remaining) } };
            // An empty component or a trailing separator invalidates the path
            // before lookup of the current component, even if it is absent.
            let length = if !is_symbol && remaining != 0 && (
                unsafe { path.read() == b':' } ||
                separator.is_some_and(|index| index.wrapping_add(2) == remaining)
            ) {
                0
            } else {
                separator.unwrap_or(remaining)
            };
            let mut result = 0;
            let status = unsafe {
                nat_rust_intern_constant_component(
                    env, name, path, remaining, length, is_symbol, encoding, native_exception, &mut result,
                )
            };
            let symbol = read_outcome(status, result)? as *mut c_void;
            let mut is_module = false;
            let status = unsafe {
                nat_rust_constant_path_scope(env, value, name, &mut is_module, native_exception, &mut result)
            };
            let scope = read_outcome(status, result)? as *mut c_void;
            let probe = |owner| {
                let mut result = 0;
                let status = unsafe {
                    nat_rust_probe_constant_path(
                        scope, symbol, object, basic_object, inherit, first, is_module, owner,
                        native_exception, &mut result,
                    )
                };
                read_outcome(status, result).map(|constant| constant as *mut c_void)
            };

            if defined_only && separator.is_none() {
                return Ok(Value::from_bool(!probe(null_mut())?.is_null()));
            }

            let constant = unsafe { resolve_autoload(env, value, native_exception, probe) }?;
            if defined_only {
                if constant.is_null() {
                    return Ok(Value::from_bool(false));
                }
                let constant = unsafe { &*constant_data(constant).cast::<ConstantData>() };
                let ConstantEntry::Value(intermediate) = constant.entry else {
                    return Ok(Value::from_bool(false));
                };
                if constant.is_deprecated {
                    let status = unsafe {
                        nat_rust_warn_deprecated_constant(
                            env, Value::from_bits(scope as u64), symbol, native_exception, &mut result,
                        )
                    };
                    read_outcome(status, result)?;
                }
                value = intermediate;
            } else {
                let status = unsafe {
                    nat_rust_read_constant_path_value(env, scope, symbol, constant, native_exception, &mut result)
                };
                value = read_value_outcome(status, result)?;
            }
            let Some(separator) = separator else { return Ok(value) };
            let consumed = separator.wrapping_add(2);
            path = unsafe { path.add(consumed) };
            remaining = remaining.wrapping_sub(consumed);
            first = false;
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_drop(table: *mut Constants) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_copy(source: *const Constants) -> *mut Constants {
    unsafe { source.as_ref() }.map_or(null_mut(), |source| allocate(source.copy()))
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_get(
    table: *const Constants,
    name: *mut c_void,
) -> *mut c_void {
    let Some(table) = (unsafe { table.as_ref() }) else { return null_mut() };
    let entry = table.find(name);
    unsafe { entry.as_ref() }.map_or(null_mut(), |entry| entry.value)
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_set(
    owner: *mut *mut Constants,
    name: *mut c_void,
    constant: *mut c_void,
) {
    if unsafe { owner.read() }.is_null() {
        unsafe { owner.write(allocate(Constants::new(32))) };
    }
    let (entry, inserted) = unsafe { (*owner.read()).insert(name, constant) };
    if !inserted {
        unsafe { (*entry).value = constant };
    }
}

/// # Safety
///
/// The caller holds the constant-table lock and provides the live table slot,
/// name and loader cells. A null environment denotes an internal registration.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_register_autoload(
    env: *mut c_void, owner: Value, table: *mut *mut Constants, name: *mut c_void,
    block: *mut c_void, path: *mut c_void, native_fn: usize,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let previous = unsafe { nat_rust_const_table_get(table.read(), name) };
        if !previous.is_null() && unsafe { constant_has_value(previous) } {
            return Ok(Value::NIL);
        }
        let mut result = 0;
        if !env.is_null() {
            let status = unsafe { nat_rust_check_module_mutable(env, owner, native_exception, &mut result) };
            read_outcome(status, result)?;
        }
        let status = unsafe {
            nat_rust_create_autoload_cell(name, block, path, native_fn, native_exception, &mut result)
        };
        let constant = read_outcome(status, result)? as *mut c_void;
        unsafe { nat_rust_const_table_set(table, name, constant) };
        Ok(Value::NIL)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the native constant-table lock and supplies live ancestors
/// and an interned name. The returned path is an existing Ruby string.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_autoload(
    mut owner: *mut c_void, name: *mut c_void, inherit: bool,
) -> *mut c_void {
    while !owner.is_null() {
        let constant = unsafe { probe_constant(owner, name, null_mut()) };
        if !constant.is_null() {
            let data = unsafe { &*constant_data(constant).cast::<ConstantData>() };
            if let Some((_, path)) = data.pending_autoload() {
                return path;
            }
        }
        if !inherit {
            break;
        }
        let mut is_iclass = false;
        let mut is_hollow = false;
        owner = unsafe { nat_rust_read_ancestor_links(owner, &mut is_iclass, &mut is_hollow) };
    }
    null_mut()
}

/// # Safety
///
/// The environment and values must remain live across name coercion, and both
/// outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_query_autoload(
    env: *mut c_void, owner: Value, name: Value, inherit: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let name = unsafe { define_method_name(env, name, native_exception) }?.to_bits() as *mut c_void;
        let mut result = 0;
        let status = unsafe { nat_rust_probe_autoload_locked(owner, name, inherit, native_exception, &mut result) };
        read_value_outcome(status, result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the GC lock and supplies live cells, an interned name,
/// the owner's table slot, and writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_install_constant(
    env: *mut c_void, owner: *mut c_void, root: *mut c_void, table: *mut *mut Constants, name: *mut c_void,
    value: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let status = unsafe { nat_rust_create_constant_cell(name, value, native_exception, &mut result) };
        let constant = read_outcome(status, result)? as *mut c_void;
        let data = unsafe { &mut *constant_data(constant).cast::<ConstantData>() };
        if !env.is_null() {
            (data.file, data.line) = unsafe { env_file_line(env) };
        }
        let previous = unsafe { nat_rust_const_table_get(table.read(), name) };
        if !previous.is_null() {
            let previous = unsafe { &*constant_data(previous).cast::<ConstantData>() };
            data.is_private = previous.is_private;
            data.is_deprecated = previous.is_deprecated;
            if !env.is_null() && matches!(previous.entry, ConstantEntry::Value(_)) {
                let status = unsafe {
                    nat_rust_warn_constant_redefined(
                        env, owner, name, previous.file, previous.line, native_exception, &mut result,
                    )
                };
                read_outcome(status, result)?;
            }
        }
        unsafe { nat_rust_const_table_set(table, name, constant) };

        let module = unsafe { nat_rust_constant_module(value) };
        if module.is_null() {
            return Ok(value);
        }
        if let Some(cyclic_owner) = unsafe { assign_module_owner(module, owner, root) } {
            let status = unsafe { nat_rust_assign_constant_name(module, name, null_mut(), cyclic_owner, native_exception, &mut result) };
            read_outcome(status, result)?;
            let mut attached = module;
            let mut singleton = unsafe { nat_rust_constant_module_singleton(module) };
            while !singleton.is_null() {
                let status = unsafe { nat_rust_assign_constant_name(singleton, name, attached, null_mut(), native_exception, &mut result) };
                read_outcome(status, result)?;
                attached = singleton;
                singleton = unsafe { nat_rust_constant_module_singleton(singleton) };
            }
        }
        Ok(value)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, modules and values must be live, and both outcome slots
/// must be writable. The supplied symbol has already been validated by parsing.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_assign_compiled_constant(
    env: *mut c_void, namespace: Value, name: *mut c_void, value: Value, strict: bool,
    scope: *mut c_void, root: Value, main: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let owner = if strict && namespace.to_bits() != main.to_bits() {
        if unsafe { nat_rust_constant_module(namespace) }.is_null() {
            return unsafe { invalid_constant_namespace(env, namespace, native_exception, payload) };
        }
        namespace
    } else if !strict && !scope.is_null() {
        let (_, module) = unsafe { lexical_scope::links(scope) };
        Value::from_bits(module as u64)
    } else {
        root
    };
    unsafe { nat_rust_assign_constant_locked(env, owner, name, value, native_exception, payload) }
}

/// # Safety
///
/// The environment and values must remain live across name coercion. Both
/// outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_assign_reflected_constant(
    env: *mut c_void, owner: Value, name: Value, value: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let name = unsafe { define_method_name(env, name, native_exception) }?.to_bits() as *mut c_void;
        let mut result = 0;
        let status = unsafe { nat_rust_validate_constant_name(env, name, native_exception, &mut result) };
        read_outcome(status, result)?;
        let status = unsafe { nat_rust_assign_constant_locked(env, owner, name, value, native_exception, &mut result) };
        read_value_outcome(status, result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_remove(table: *mut Constants, name: *mut c_void) {
    unsafe { take_constant(table, name) };
}

unsafe fn take_constant(table: *mut Constants, name: *mut c_void) -> *mut c_void {
    let Some(table) = (unsafe { table.as_mut() }) else { return null_mut() };
    let entry = table.unlink(name);
    let Some(item) = (unsafe { entry.as_ref() }) else { return null_mut() };
    let constant = item.value;
    unsafe { free(entry.cast()) };
    constant
}

/// # Safety
///
/// The caller holds the GC lock. The environment, owner and symbol must be
/// live, and the deprecated flag and outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_apply_constant_mutation(
    env: *mut c_void,
    owner: Value,
    table: *mut Constants,
    name: *mut c_void,
    operation: ConstantMutation,
    deprecated: *mut bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let constant = if matches!(operation, ConstantMutation::Remove) {
        unsafe { take_constant(table, name) }
    } else {
        unsafe { nat_rust_const_table_get(table, name) }
    };
    if constant.is_null() {
        return unsafe { constant_not_defined(env, owner, name, native_exception, payload) };
    }
    let data = unsafe { &mut *constant_data(constant).cast::<ConstantData>() };
    let value = match operation {
        ConstantMutation::Remove => {
            unsafe { deprecated.write(data.is_deprecated) };
            match data.entry {
                ConstantEntry::Value(value) => value,
                ConstantEntry::Autoload { .. } => Value::NIL,
            }
        }
        ConstantMutation::Private | ConstantMutation::Public => {
            data.is_private = matches!(operation, ConstantMutation::Private);
            Value::NIL
        }
        ConstantMutation::Deprecate => {
            data.is_deprecated = true;
            Value::NIL
        }
    };
    unsafe { write_value_outcome(Ok(value), payload) }
}

/// # Safety
///
/// The environment, owner, and argument frame must remain live across
/// callbacks. Removal requires exactly one argument. Outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_mutate_constants(
    env: *mut c_void,
    owner: Value,
    args: *const c_void,
    count: usize,
    operation: ConstantMutation,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let removing = matches!(operation, ConstantMutation::Remove);
        if !removing {
            let status = unsafe { nat_rust_check_module_mutable(env, owner, native_exception, &mut result) };
            read_outcome(status, result)?;
        }
        let mut index = 0usize;
        while index < count {
            let name = unsafe { nat_rust_argument_value(args, index) };
            let name = unsafe { define_method_name(env, name, native_exception) }?.to_bits() as *mut c_void;
            if removing {
                let status = unsafe { nat_rust_validate_constant_name(env, name, native_exception, &mut result) };
                read_outcome(status, result)?;
                let status = unsafe { nat_rust_check_module_mutable(env, owner, native_exception, &mut result) };
                read_outcome(status, result)?;
            }
            let mut deprecated = false;
            let status = unsafe {
                nat_rust_apply_constant_mutation_locked(
                    env, owner, name, operation, &mut deprecated, native_exception, &mut result,
                )
            };
            let value = read_value_outcome(status, result)?;
            if removing {
                if deprecated {
                    let status = unsafe { nat_rust_warn_deprecated_constant(env, owner, name, native_exception, &mut result) };
                    read_outcome(status, result)?;
                }
                return Ok(value);
            }
            index = index.wrapping_add(1);
        }
        Ok(owner)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn append_table_names(
    table: *const Constants,
    result: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for entry in table.entries() {
        let (name, constant) = unsafe { ((*entry).name, (*entry).value) };
        if !constant.is_null() && unsafe { (*constant_data(constant).cast::<ConstantData>()).is_private } {
            continue;
        }
        let status = unsafe { nat_rust_append_symbol(result, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_constant_table(
    table: *const Constants,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for entry in table.entries() {
        let (name, constant) = unsafe { ((*entry).name, (*entry).value) };
        let status = unsafe { nat_rust_visit_cell(visitor, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        let status = unsafe { nat_rust_visit_cell(visitor, constant, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}

#[derive(Clone, Copy)]
enum AutoloadLoader {
    Block(*mut c_void),
    Native(usize),
}

enum ConstantEntry {
    Value(Value),
    Autoload { loader: AutoloadLoader, path: *mut c_void },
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
        Self {
            name,
            entry,
            is_private: false,
            is_deprecated: false,
            file: core::ptr::null(),
            line: 0,
        }
    }

    fn pending_autoload(&self) -> Option<(AutoloadLoader, *mut c_void)> {
        let ConstantEntry::Autoload { loader, path } = self.entry else { return None };
        match loader {
            AutoloadLoader::Block(block) if block.is_null() => None,
            AutoloadLoader::Native(0) => None,
            _ => Some((loader, path)),
        }
    }
}

unsafe fn constant_has_value(constant: *mut c_void) -> bool {
    let data = unsafe { &*constant_data(constant).cast::<ConstantData>() };
    matches!(data.entry, ConstantEntry::Value(_))
}

// These entry points borrow the initialized payload in the owning Cell. The
// constructors instead receive uninitialized storage with the size and
// alignment checked above. The C++ destructor drops the payload exactly once.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_constant(
    data: *mut ConstantData,
    name: *mut c_void,
    value: u64,
) {
    unsafe { data.write(ConstantData::new(name, ConstantEntry::Value(Value::from_bits(value)))) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_autoload(
    data: *mut ConstantData,
    name: *mut c_void,
    block: *mut c_void,
    path: *mut c_void,
    native_fn: usize,
) {
    let loader = if block.is_null() { AutoloadLoader::Native(native_fn) } else { AutoloadLoader::Block(block) };
    unsafe { data.write(ConstantData::new(name, ConstantEntry::Autoload { loader, path })) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_constant(data: *mut ConstantData) {
    unsafe { data.drop_in_place() };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_name(data: *const ConstantData) -> *mut c_void {
    unsafe { (*data).name }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_value(
    data: *const ConstantData,
    result: *mut u64,
) -> bool {
    if let ConstantEntry::Value(value) = unsafe { &(*data).entry } {
        unsafe { result.write(value.to_bits()) };
        return true;
    }
    false
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_is_deprecated(data: *const ConstantData) -> bool {
    unsafe { (*data).is_deprecated }
}

// Removes (or with `restore`, puts back) an autoload registration in
// `owner`'s constant table; false when another operation changed it first.
fn update_autoload_table(owner: *mut c_void, name: *mut c_void, constant: *mut c_void, restore: bool) -> bool {
    let _lock = crate::gc::GcLock::new();
    let table = crate::module_object::constants_slot(owner).cast::<*mut Constants>();
    unsafe { nat_rust_update_autoload_registration(table, name, constant, restore) }
}

/// # Safety
///
/// The caller holds the native constant-table lock and supplies a live table
/// slot, interned name, and the original autoload cell.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_update_autoload_registration(
    table: *mut *mut Constants,
    name: *mut c_void,
    original: *mut c_void,
    restore: bool,
) -> bool {
    let current_table = unsafe { table.read() };
    let replacement = unsafe { nat_rust_const_table_get(current_table, name) };
    if !restore {
        if replacement != original {
            return false;
        }
        unsafe { nat_rust_const_table_remove(current_table, name) };
        return true;
    }
    // Roll back a provisional value and preserve a new registration.
    if replacement.is_null() || unsafe { constant_has_value(replacement) } {
        unsafe { nat_rust_const_table_set(table, name, original) };
    }
    true
}

/// # Safety
///
/// The initialized payload and its children stay live during the C++ visitor
/// callbacks. The visitor and outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_constant(
    data: *const ConstantData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status =
        unsafe { nat_rust_visit_cell(visitor, data.name, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    match data.entry {
        ConstantEntry::Value(value) => unsafe {
            nat_rust_visit_value(visitor, value, native_exception, payload)
        },
        ConstantEntry::Autoload { loader, path } => {
            let status =
                unsafe { nat_rust_visit_cell(visitor, path, native_exception, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
            if let AutoloadLoader::Block(block) = loader {
                return unsafe { nat_rust_visit_cell(visitor, block, native_exception, payload) };
            }
            Status::Ok
        }
    }
}

unsafe fn run_constant_autoload(
    env: *mut c_void,
    receiver: Value,
    owner: *mut c_void,
    constant: *mut c_void,
    name: *mut c_void,
    loader: AutoloadLoader,
    native_exception: *mut c_void,
) -> RubyResult<bool> {
    let mut detail = 0;
    // Recursive lookup must no longer see this registration. If another
    // operation already changed it, the caller re-probes the current table.
    if !update_autoload_table(owner, name, constant, false) {
        return Ok(false);
    }

    let status = match loader {
        AutoloadLoader::Block(block) => unsafe {
            nat_rust_run_autoload_block(env, block, native_exception, &mut detail)
        },
        AutoloadLoader::Native(function) => unsafe {
            nat_rust_call_native_autoload(env, receiver, function, native_exception, &mut detail)
        },
    };
    let result = read_outcome(status, detail);
    if result.is_err() {
        update_autoload_table(owner, name, constant, true);
    }
    result.map(|_| true)
}

unsafe fn invalid_constant_namespace(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Inspect(value), Part::Text(b" is not a class/module")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn constant_not_defined(env: *mut c_void, owner: Value, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome = {
        let name = Value::from_bits(name as u64);
        let parts = [Part::Text(b"constant "), Part::Display(owner), Part::Text(b"::"), Part::Display(name), Part::Text(b" not defined")];
        crate::errors::raise_name_error(env, name, &parts, native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// object_layout.cpp checks this offset.
unsafe fn constant_data(constant: *mut c_void) -> *mut c_void {
    (constant as *const u8).wrapping_add(8) as *mut c_void
}

unsafe fn nat_rust_validate_constant_name(env: *mut c_void, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let outcome: RubyResult<u64> = if crate::symbol_object::is_constant_name(symbol) {
        Ok(0)
    } else {
        crate::errors::raise_name_error(env, symbol, &[Part::Text(b"wrong constant name "), crate::symbol_object::name_part(symbol)], native_exception)
    };
    unsafe { crate::write_outcome(outcome, payload) }
}

// The value as a module, or null.
unsafe fn nat_rust_constant_module(value: Value) -> *mut c_void {
    let kind = unsafe { crate::object::nat_rust_value_type(value) };
    if kind == crate::object::MODULE || kind == crate::object::CLASS { value.to_bits() as *mut c_void } else { core::ptr::null_mut() }
}

unsafe fn nat_rust_raise_private_constant(env: *mut c_void, scope: *mut c_void, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let object = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object) };
    let outcome: RubyResult<u64> = if scope == object {
        crate::errors::raise_name_error(env, symbol, &[Part::Text(b"private constant ::"), crate::symbol_object::name_part(symbol), Part::Text(b" referenced")], native_exception)
    } else {
        crate::errors::raise_name_error(
            env, symbol,
            &[Part::Text(b"private constant "), Part::Inspect(Value::from_bits(scope as u64)), Part::Text(b"::"), crate::symbol_object::name_part(symbol), Part::Text(b" referenced")],
            native_exception,
        )
    };
    unsafe { crate::write_outcome(outcome, payload) }
}

// "constant Owner::NAME is deprecated", or "::NAME" at the top level.
unsafe fn nat_rust_warn_deprecated_constant(env: *mut c_void, owner: Value, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let object = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object) };
    let outcome = if owner.to_bits() == object as u64 {
        crate::errors::deprecation_warn(env, &[Part::Text(b"constant ::"), crate::symbol_object::name_part(symbol), Part::Text(b" is deprecated")], native_exception)
    } else {
        crate::errors::deprecation_warn(
            env, &[Part::Text(b"constant "), Part::Inspect(owner), Part::Text(b"::"), crate::symbol_object::name_part(symbol), Part::Text(b" is deprecated")], native_exception,
        )
    };
    unsafe { crate::write_outcome(outcome.map(|_| 0), payload) }
}

// Interns one component of a constant path, raising NameError when it isn't
// a valid constant name.
unsafe fn nat_rust_intern_constant_component(
    env: *mut c_void, name: Value, path: *const u8, remaining: usize, length: usize, is_symbol: bool, encoding: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    use crate::errors::{raise_name_error, Part};
    let outcome = (|| {
        if !is_symbol && length == 0 {
            return raise_name_error(env, name, &[Part::Text(b"wrong constant name "), Part::Display(name)], native_exception);
        }
        let symbol = if is_symbol {
            name
        } else {
            let _lock = crate::gc::GcLock::new();
            let mut detail = 0;
            let status = unsafe { crate::symbol_object::nat_rust_intern_symbol(path, length, encoding, native_exception, &mut detail) };
            Value::from_bits(read_outcome(status, detail)?)
        };
        if !crate::symbol_object::is_constant_name(symbol) {
            let subject = if is_symbol { symbol } else { crate::string_object::string_from_bytes(path, remaining, encoding, native_exception)? };
            return raise_name_error(env, subject, &[Part::Text(b"wrong constant name "), Part::Bytes(path, length)], native_exception);
        }
        Ok(symbol.to_bits())
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

// The module a constant path component names, raising TypeError for any
// other value.
unsafe fn nat_rust_constant_path_scope(
    env: *mut c_void, value: Value, name: Value, is_module: *mut bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let object_type = unsafe { crate::object::nat_rust_value_type(value) };
    let outcome = if object_type == crate::object::MODULE || object_type == crate::object::CLASS {
        unsafe { is_module.write(object_type == crate::object::MODULE) };
        Ok(value.to_bits())
    } else {
        use crate::errors::Part;
        crate::errors::raise(env, c"TypeError", &[Part::Display(name), Part::Text(b" does not refer to class/module")], native_exception)
    };
    unsafe { crate::write_outcome(outcome, payload) }
}

// A constant's value, warning when it is deprecated, or `scope.const_missing`
// when there is no value.
unsafe fn nat_rust_read_constant_path_value(
    env: *mut c_void, scope: *mut c_void, symbol: *mut c_void, constant: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    if !constant.is_null() {
        let data = unsafe { &*constant_data(constant).cast::<ConstantData>() };
        if let ConstantEntry::Value(value) = data.entry {
            if data.is_deprecated {
                let mut detail = 0;
                let status = unsafe { nat_rust_warn_deprecated_constant(env, Value::from_bits(scope as u64), symbol, native_exception, &mut detail) };
                if !matches!(status, Status::Ok) {
                    unsafe { payload.write(detail) };
                    return status;
                }
            }
            unsafe { payload.write(value.to_bits()) };
            return Status::Ok;
        }
    }
    let outcome = crate::send_with_arguments(env, Value::from_bits(scope as u64), c"const_missing", &[Value::from_bits(symbol as u64)], native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

// With $VERBOSE set, warns that a constant was already initialized and
// where it was first defined.
unsafe fn nat_rust_warn_constant_redefined(
    env: *mut c_void, owner: *mut c_void, name: *mut c_void, file: *const c_char, line: usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    use crate::errors::Part;
    let outcome = (|| {
        if crate::read_global(env, c"$VERBOSE", native_exception)?.is_nil() {
            return Ok(0);
        }
        let symbol = Value::from_bits(name as u64);
        let object = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object) };
        if owner == object {
            crate::errors::warn(env, &[Part::Text(b"already initialized constant "), crate::symbol_object::name_part(symbol)], native_exception)?;
        } else {
            let owner_name = crate::module_object::module_name(owner, true, native_exception)?.unwrap_or(Value::NIL);
            crate::errors::warn(
                env,
                &[Part::Text(b"already initialized constant "), Part::Display(owner_name), Part::Text(b"::"), crate::symbol_object::name_part(symbol)],
                native_exception,
            )?;
        }
        if !file.is_null() {
            let message = crate::errors::message(
                env,
                &[Part::CPointer(file), Part::Text(b":"), Part::Integer(line as i64), Part::Text(b": warning: previous definition of "), crate::symbol_object::name_part(symbol), Part::Text(b" was here")],
                native_exception,
            )?;
            let stderr = crate::read_global(env, c"$stderr", native_exception)?;
            crate::send_with_arguments(env, stderr, c"puts", &[message], native_exception)?;
        }
        Ok(0)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

const CONSTANT_CELL_KIND: u8 = 3;
const CONSTANT_DATA_OFFSET: usize = 8;
// The C++ handle reserves 64 bytes for ConstantData.
const CONSTANT_CELL_SIZE: usize = CONSTANT_DATA_OFFSET + 64;

fn allocate_constant_cell() -> *mut u8 {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    let cell = unsafe { nat_rust_heap_allocate(CONSTANT_CELL_SIZE) };
    if cell.is_null() {
        unsafe { abort() };
    }
    unsafe { cell.write(CONSTANT_CELL_KIND) };
    cell
}

unsafe fn nat_rust_create_constant_cell(name: *mut c_void, value: Value, _native_exception: *mut c_void, payload: *mut u64) -> Status {
    let cell = allocate_constant_cell();
    unsafe {
        nat_rust_init_constant(cell.wrapping_add(CONSTANT_DATA_OFFSET).cast(), name, value.to_bits());
        payload.write(cell as u64);
    }
    Status::Ok
}

// An autoload constant. The path is frozen, copying it first if needed.
unsafe fn nat_rust_create_autoload_cell(
    name: *mut c_void, block: *mut c_void, mut path: *mut c_void, native_fn: usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let path_value = Value::from_bits(path as u64);
        if !unsafe { crate::object::nat_rust_value_is_frozen(path_value) } {
            let (bytes, length, encoding) = unsafe {
                (crate::string_object::string_bytes_address(path), crate::string_object::string_length_at(path), crate::string_object::string_encoding(path))
            };
            let copy = crate::string_object::string_from_bytes(bytes, length, encoding, native_exception)?;
            unsafe { crate::object::nat_rust_freeze_value(copy) };
            path = copy.to_bits() as *mut c_void;
        }
        let cell = allocate_constant_cell();
        unsafe { nat_rust_init_autoload(cell.wrapping_add(CONSTANT_DATA_OFFSET).cast(), name, block, path, native_fn) };
        Ok(cell as u64)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_probe_constant_path(
    scope: *mut c_void, name: *mut c_void, object: *mut c_void, basic_object: *mut c_void, inherit: bool, first: bool, is_module: bool,
    owner: *mut *mut c_void, _native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let _lock = crate::gc::GcLock::new();
    let constant = unsafe { nat_rust_find_constant_path_member(scope, name, object, basic_object, inherit, first, is_module, owner) };
    unsafe { payload.write(constant as u64) };
    Status::Ok
}

unsafe fn nat_rust_constant_module_singleton(module: *mut c_void) -> *mut c_void {
    crate::object::existing_singleton_class(Value::from_bits(module as u64)).map_or(core::ptr::null_mut(), |class| class.to_bits() as *mut c_void)
}

// Names a module after the constant it was assigned to: "#<Class:Owner>"
// for a singleton class, "Owner::Name" when its owner can't be named yet,
// otherwise just the constant's name.
unsafe fn nat_rust_assign_constant_name(
    module: *mut c_void, name: *mut c_void, attached: *mut c_void, cyclic_owner: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut full = crate::byte_buffer::Bytes::new();
        let push_string = |full: &mut crate::byte_buffer::Bytes, string: Value| {
            let pointer = string.to_bits() as *mut c_void;
            let (bytes, length) = unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) };
            let mut index = 0;
            while index < length {
                full.push(unsafe { bytes.wrapping_add(index).read() });
                index = index.wrapping_add(1);
            }
        };
        let symbol_name = crate::symbol_object::symbol_name(name, native_exception)?;
        if !attached.is_null() {
            full.extend(b"#<Class:");
            push_string(&mut full, crate::module_object::module_name(attached, true, native_exception)?.unwrap_or(Value::NIL));
            full.push(b'>');
        } else if !cyclic_owner.is_null() {
            push_string(&mut full, crate::module_object::module_name(cyclic_owner, true, native_exception)?.unwrap_or(Value::NIL));
            full.extend(b"::");
            push_string(&mut full, symbol_name);
        } else {
            push_string(&mut full, symbol_name);
        }
        let _lock = crate::gc::GcLock::new();
        unsafe { crate::module_object::nat_rust_set_local_module_name(crate::module_object::identity_of(module), full.data, full.length) };
        Ok(0)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

/// Assigns a constant in `owner`, raising FrozenError first for a frozen
/// owner when `env` is given.
///
/// # Safety
///
/// `owner` must be a live module and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_assign_constant_locked(
    env: *mut c_void, owner: Value, name: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let _lock = crate::gc::GcLock::new();
    let module = owner.to_bits() as *mut c_void;
    if !env.is_null() {
        if let Err(exit) = crate::assert_not_frozen_for(env, owner, owner, native_exception) {
            return unsafe { crate::write_outcome(Err(exit), payload) };
        }
    }
    let object = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object) };
    unsafe { nat_rust_install_constant(env, module, object, crate::module_object::constants_slot(module).cast(), name, value, native_exception, payload) }
}

// The autoload path registered for `name` in `owner` (or its ancestors when
// `inherit`), or nil.
unsafe fn nat_rust_probe_autoload_locked(owner: Value, name: *mut c_void, inherit: bool, _native_exception: *mut c_void, payload: *mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    let path = unsafe { nat_rust_find_autoload(owner.to_bits() as *mut c_void, name, inherit) };
    unsafe { payload.write(if path.is_null() { Value::NIL.to_bits() } else { path as u64 }) };
    Status::Ok
}

unsafe fn nat_rust_apply_constant_mutation_locked(
    env: *mut c_void, owner: Value, name: *mut c_void, operation: ConstantMutation, deprecated: *mut bool, native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let _lock = crate::gc::GcLock::new();
    let table = unsafe { crate::module_object::constants_slot(owner.to_bits() as *mut c_void).read() };
    unsafe { nat_rust_apply_constant_mutation(env, owner, table.cast(), name, operation, deprecated, native_exception, payload) }
}

// Runs an autoload's block with no arguments.
unsafe fn nat_rust_run_autoload_block(env: *mut c_void, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut args = crate::args::NativeArgs::empty();
    unsafe {
        crate::block::nat_rust_run_block_checked(block, env, core::ptr::addr_of_mut!(args).cast(), null_mut(), Value::NIL, false, native_exception, payload)
    }
}

// Runs a native autoload function with no arguments.
unsafe fn nat_rust_call_native_autoload(env: *mut c_void, receiver: Value, function: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut args = crate::args::NativeArgs::empty();
    let status = unsafe {
        crate::method::nat_rust_call_native_method_fn(
            function as *const c_void, env, receiver, core::ptr::addr_of_mut!(args).cast(), null_mut(), native_exception, payload,
        )
    };
    if matches!(status, Status::Ok) {
        unsafe { payload.write(Value::NIL.to_bits()) };
    }
    status
}

/// The value of constant `name` defined directly in `owner`, or null.
///
/// # Safety
///
/// `owner` must be a live module and the caller holds the GC lock.
pub(crate) unsafe fn own_constant_value(owner: *mut c_void, name: &core::ffi::CStr) -> *mut c_void {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    let bytes = name.as_ptr();
    unsafe { own_constant_value_bytes(owner, bytes.cast(), strlen(bytes)) }
}

/// [`own_constant_value`] for a name given as `length` bytes.
pub(crate) unsafe fn own_constant_value_bytes(owner: *mut c_void, bytes: *const u8, length: usize) -> *mut c_void {
    let mut detail = 0;
    let status = unsafe { crate::symbol_object::nat_rust_intern_symbol(bytes, length, null_mut(), null_mut(), &mut detail) };
    if !matches!(status, Status::Ok) {
        return null_mut();
    }
    let table = unsafe { crate::module_object::constants_slot(owner).read() };
    let constant = unsafe { nat_rust_const_table_get(table.cast(), detail as *mut c_void) };
    if constant.is_null() {
        return null_mut();
    }
    match unsafe { &(*constant_data(constant).cast::<ConstantData>()).entry } {
        ConstantEntry::Value(value) => value.to_bits() as *mut c_void,
        _ => null_mut(),
    }
}

unsafe fn nat_rust_probe_compiled_constant_locked(
    scope: *mut c_void, lexical: *mut c_void, name: *mut c_void, mode: LookupMode, object: *mut c_void, basic_object: *mut c_void,
    owner: *mut *mut c_void, snapshot: *mut ConstantSnapshot, _native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let _lock = crate::gc::GcLock::new();
    let constant = unsafe { nat_rust_probe_compiled_constant(scope, lexical, name, mode, object, basic_object, owner, snapshot) };
    unsafe { payload.write(constant as u64) };
    Status::Ok
}
