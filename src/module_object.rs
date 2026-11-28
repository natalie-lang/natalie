use crate::{
    array_object::ArrayHandle,
    array_storage::{nat_rust_array_storage_drop, ArrayStorage},
    args::nat_rust_argument_value,
    class_variables::{self, ClassVariables},
    constant::{append_table_names, nat_rust_const_table_get, Constants},
    iclass_object,
    instance_variables::{access_named_ivar, SymbolTable},
    lexical_scope,
    method::{cache_method, cached_method, table_method, MethodCache, MethodTable, TableMethod},
    nat_rust_append_symbol, nat_rust_run_block_with_args, nat_rust_visit_cell, object::singleton_class, read_outcome, read_value_outcome,
    write_value_outcome, Block, EvalScopeGuard, RubyResult, Status, Value,
};
use core::{
    ffi::{c_int, c_void},
    ptr,
};

// Match the tags in the native MethodVisibility enum.
const PRIVATE_VISIBILITY: u32 = 0;
const PUBLIC_VISIBILITY: u32 = 2;

// Shared with module_object.hpp while native method definitions use these defaults.
#[repr(C)]
pub(crate) struct ModuleEvalDefaults {
    visibility: c_int,
    module_function: bool,
}

#[repr(C)]
pub(crate) struct ModuleEvalScope {
    previous: *mut ModuleEvalScope,
    receiver: *mut c_void,
    defaults: ModuleEvalDefaults,
}

// Shared with module_object.cpp while native code owns the ancestor cells.
#[repr(C)]
struct MixinNode {
    next: *mut c_void,
    owner: *mut c_void,
    is_iclass: bool,
}

pub(crate) struct ModuleIdentity {
    owner: *mut c_void,
    name: *mut u8,
    length: usize,
    cyclic_name: bool,
}

const _: () = assert!(core::mem::size_of::<ModuleIdentity>() <= 4 * core::mem::size_of::<*mut c_void>());
const _: () = assert!(core::mem::align_of::<ModuleIdentity>() <= core::mem::align_of::<*mut c_void>());

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_module_identity(identity: *mut ModuleIdentity, owner: *mut c_void) {
    unsafe { identity.write(ModuleIdentity { owner, name: ptr::null_mut(), length: 0, cyclic_name: false }) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_module_identity(identity: *mut ModuleIdentity) {
    unsafe { free((*identity).name.cast()) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_local_module_name(
    identity: *mut ModuleIdentity, name: *const u8, length: usize,
) {
    let bytes = unsafe { malloc(length.max(1)) }.cast::<u8>();
    if bytes.is_null() {
        unsafe { abort() };
    }
    if length != 0 {
        unsafe { memcpy(bytes.cast(), name.cast(), length) };
    }
    unsafe {
        free((*identity).name.cast());
        (*identity).name = bytes;
        (*identity).length = length;
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_local_module_name(
    identity: *const ModuleIdentity, length: *mut usize,
) -> *const u8 {
    if !length.is_null() {
        unsafe { length.write((*identity).length) };
    }
    unsafe { (*identity).name }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_owner(identity: *const ModuleIdentity) -> *mut c_void {
    unsafe { (*identity).owner }
}

// Some requests a local name update and carries the namespace to use for a
// cyclic name, if any. Existing names normally survive later assignments.
pub(crate) unsafe fn assign_module_owner(
    module: *mut c_void, owner: *mut c_void, root: *mut c_void,
) -> Option<*mut c_void> {
    let identity = unsafe { module_identity(module) }.cast_mut().cast::<ModuleIdentity>();
    if !unsafe { (*identity).owner }.is_null() {
        return unsafe { (*identity).name.is_null() }.then_some(ptr::null_mut());
    }
    let mut permanent = true;
    let mut current = owner;
    while !current.is_null() {
        if current == module {
            if unsafe { !(*identity).name.is_null() } {
                return None;
            }
            unsafe { (*identity).cyclic_name = true };
            return Some(owner);
        }
        if current == root {
            break;
        }
        let ancestor = unsafe { module_identity(current) }.cast::<ModuleIdentity>();
        permanent &= unsafe { !(*ancestor).name.is_null() && !(*ancestor).cyclic_name };
        current = unsafe { (*ancestor).owner };
    }
    if unsafe { (*identity).cyclic_name } && !permanent {
        return None;
    }
    let needs_name = unsafe { (*identity).name.is_null() || (*identity).cyclic_name };
    unsafe { (*identity).owner = owner };
    unsafe { (*identity).cyclic_name = false };
    needs_name.then_some(ptr::null_mut())
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_module_owner(
    identity: *const ModuleIdentity, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { nat_rust_visit_cell(visitor, (*identity).owner, native_exception, payload) }
}

/// A module's constant path, such as "A::B". For inspect, anonymous parts
/// read "#<Class:0x...>" or "#<Module:0x...>". None when `inspect` is false
/// and the module has no name or is a singleton class.
pub(crate) fn module_name(module: *mut c_void, inspect: bool, native_exception: *mut c_void) -> RubyResult<Option<Value>> {
    let _lock = crate::gc::GcLock::new();
    let identity = unsafe { module_identity(module) }.cast::<ModuleIdentity>();
    if !inspect && (unsafe { (*identity).name.is_null() } || unsafe { nat_rust_cvar_singleton_scope(module) }) {
        return Ok(None);
    }
    let result = crate::string_object::string_from_bytes(ptr::null(), 0, crate::string_object::utf8_encoding(), native_exception)?;
    let object = unsafe { (*crate::global_env::global_env_data()).classes[9] };
    append_module_path(result, module, object, native_exception)?;
    Ok(Some(result))
}

fn append_module_path(result: Value, module: *mut c_void, object: *mut c_void, native_exception: *mut c_void) -> RubyResult<()> {
    let string = result.to_bits() as *mut c_void;
    let identity = unsafe { module_identity(module) }.cast::<ModuleIdentity>();
    let (name, length, owner) = unsafe { ((*identity).name, (*identity).length, (*identity).owner) };
    if !name.is_null() {
        if !owner.is_null() && owner != object {
            append_module_path(result, owner, object, native_exception)?;
            crate::string_object::append_bytes(string, b"::".as_ptr(), 2, native_exception)?;
        }
        return crate::string_object::append_bytes(string, name, length, native_exception);
    }
    let value = Value::from_bits(module as u64);
    if unsafe { crate::object::nat_rust_value_type(value) } == crate::object::CLASS {
        crate::string_object::append_bytes(string, b"#<Class:".as_ptr(), 8, native_exception)?;
    } else {
        crate::string_object::append_bytes(string, b"#<".as_ptr(), 2, native_exception)?;
        append_module_path(result, crate::object::real_class(value).to_bits() as *mut c_void, object, native_exception)?;
        crate::string_object::append_bytes(string, b":".as_ptr(), 1, native_exception)?;
    }
    let mut digits = [0u8; 18];
    let mut start = digits.len();
    let mut rest = module as u64;
    loop {
        start = start.wrapping_sub(1);
        if let Some(slot) = digits.get_mut(start) {
            *slot = *b"0123456789abcdef".get((rest & 0xf) as usize).unwrap_or(&b'0');
        }
        rest >>= 4;
        if rest == 0 {
            break;
        }
    }
    start = start.wrapping_sub(2);
    if let Some(slot) = digits.get_mut(start) {
        *slot = b'0';
    }
    if let Some(slot) = digits.get_mut(start.wrapping_add(1)) {
        *slot = b'x';
    }
    crate::string_object::append_bytes(string, digits.as_ptr().wrapping_add(start), digits.len().wrapping_sub(start), native_exception)?;
    crate::string_object::append_bytes(string, b">".as_ptr(), 1, native_exception)
}

/// # Safety
///
/// `module` must be a live module and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_inspect_string(module: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = module_name(module.to_bits() as *mut c_void, true, native_exception).map(|name| name.unwrap_or(Value::NIL));
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// `module` must be a live module and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_name_string(module: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = module_name(module.to_bits() as *mut c_void, false, native_exception).map(|name| name.unwrap_or(Value::NIL));
    unsafe { crate::write_value_outcome(outcome, payload) }
}

pub(crate) struct ModuleAncestry {
    pub(crate) next: *mut c_void,
    origin: *mut c_void,
    // Strong references to every proxy that wraps this module in an includer.
    includers: ArrayStorage,
}

const _: () = assert!(core::mem::size_of::<ModuleAncestry>() <= 5 * core::mem::size_of::<*mut c_void>());
const _: () = assert!(core::mem::align_of::<ModuleAncestry>() <= core::mem::align_of::<*mut c_void>());

impl Drop for ModuleAncestry {
    fn drop(&mut self) {
        unsafe { nat_rust_array_storage_drop(&mut self.includers) };
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_module_ancestry(
    data: *mut ModuleAncestry,
    next: *mut c_void,
) {
    unsafe { data.write(ModuleAncestry {
        next,
        origin: ptr::null_mut(),
        includers: ArrayStorage::empty(),
    }) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_module_ancestry(data: *mut ModuleAncestry) {
    unsafe { data.drop_in_place() };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_chain_next(data: *const ModuleAncestry) -> *mut c_void {
    unsafe { (*data).next }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_module_chain_next(data: *mut ModuleAncestry, next: *mut c_void) {
    unsafe { (*data).next = next };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_origin(data: *const ModuleAncestry) -> *mut c_void {
    unsafe { (*data).origin }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_register_mixin_proxy(
    receiver: *mut ModuleAncestry,
    after: *mut ModuleAncestry,
    wrapped: *mut ModuleAncestry,
    proxy: *mut c_void,
    origin: bool,
) {
    if origin {
        unsafe { (*receiver).origin = proxy };
    } else {
        unsafe { (*wrapped).includers.push(Value::from_bits(proxy as u64)) };
    }
    unsafe { (*after).next = proxy };
}

/// # Safety
///
/// The payload and visitor must be live and both outcome slots writable.
/// The GC lock prevents changes to the ancestry while it is being traced.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_module_ancestry(
    data: *const ModuleAncestry,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let visit = |child| unsafe { nat_rust_visit_cell(visitor, child, native_exception, payload) };
    let status = visit(data.next);
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status = visit(data.origin);
    if !matches!(status, Status::Ok) {
        return status;
    }
    let mut index = 0usize;
    while let Some(proxy) = data.includers.get(index) {
        let status = visit(proxy.to_bits() as *mut c_void);
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

// Keep these tags in sync with MethodBodyKind and MethodBodyError in module_object.cpp.
#[allow(dead_code)] // The native bridge produces these tags.
#[repr(u32)]
pub(crate) enum MethodBodyKind {
    Proc,
    Method,
    Invalid,
}

#[repr(u32)]
enum MethodBodyError {
    Missing,
    Invalid,
    SingletonOwner,
    ClassOwner,
}

// Keep these tags in sync with the native reflection bridge.
#[allow(dead_code)]
#[repr(u32)]
pub(crate) enum ClassVariableOperation {
    Defined,
    Get,
    Set,
    Remove,
}

#[allow(dead_code)]
#[repr(u32)]
pub(crate) enum LexicalClassVariableOperation {
    Read,
    ReadOrNil,
    Write,
}

extern "C" {
    fn abort() -> !;
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
}

unsafe fn splice_module_chain(
    receiver: *mut c_void,
    source: *mut c_void,
    mut insertion: *mut c_void,
    stop_at: *mut c_void,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut current = source;
    while !current.is_null() {
        let node = unsafe { nat_rust_read_mixin_node(current) };
        if current != source && !node.is_iclass && !node.owner.is_null() {
            break;
        }
        current = node.next;
        if node.owner.is_null() {
            continue;
        }

        let mut insertion_seen = false;
        let mut real_class_seen = false;
        let mut existing = unsafe { nat_rust_read_mixin_node(receiver) }.next;
        while !existing.is_null() && existing != stop_at {
            insertion_seen |= existing == insertion;
            let candidate = unsafe { nat_rust_read_mixin_node(existing) };
            if candidate.is_iclass && candidate.owner == node.owner {
                break;
            }
            real_class_seen |= !candidate.is_iclass;
            existing = candidate.next;
        }

        if existing.is_null() || existing == stop_at {
            insertion = insert_mixin_node(receiver, insertion, node.owner, false, native_exception)?;
        } else if insertion_seen && !real_class_seen {
            // Keep later insertions in source order after the existing proxy.
            insertion = existing;
        }
    }
    Ok(())
}

// Links a proxy for `wrapped` into `receiver`'s ancestors right after
// `after`; with `origin`, the proxy is `receiver`'s prepend origin.
fn insert_mixin_node(receiver: *mut c_void, after: *mut c_void, wrapped: *mut c_void, origin: bool, native_exception: *mut c_void) -> RubyResult<*mut c_void> {
    let next = unsafe { (*ancestry_of(after)).next };
    let includer = if origin { ptr::null_mut() } else { receiver };
    let iclass = crate::class_object::create_iclass(wrapped, next, includer, native_exception)?;
    unsafe {
        nat_rust_register_mixin_proxy(ancestry_of(receiver).cast_mut(), ancestry_of(after).cast_mut(), ancestry_of(wrapped).cast_mut(), iclass, origin)
    };
    Ok(iclass)
}

/// # Safety
///
/// The caller holds the GC lock, supplies live, acyclic ancestor chains, and
/// invalidates the method cache before releasing the lock. The outcome slots
/// must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_splice_mixin(
    receiver: *mut c_void,
    source: *mut c_void,
    prepend: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let ancestry = unsafe { module_ancestry(receiver) }.cast::<ModuleAncestry>();
        let mut origin = unsafe { (*ancestry).origin };
        if prepend && origin.is_null() {
            // The origin proxy keeps the receiver's own methods after prepends.
            origin = insert_mixin_node(receiver, receiver, receiver, true, native_exception)?;
        }
        let insertion = if prepend || origin.is_null() { receiver } else { origin };
        let stop_at = if prepend { origin } else { ptr::null_mut() };
        unsafe { splice_module_chain(receiver, source, insertion, stop_at, native_exception) }?;

        let mut index = 0usize;
        while let Some(proxy) = unsafe { (*ancestry).includers.get(index) } {
            let proxy = proxy.to_bits() as *mut c_void;
            let includer = unsafe { iclass_object::includer(proxy) };
            if includer.is_null() {
                unsafe { abort() };
            }

            // Late includes go after each proxy. Late prepends start at its predecessor.
            let mut insertion = proxy;
            if prepend {
                insertion = includer;
                loop {
                    if insertion.is_null() {
                        unsafe { abort() };
                    }
                    let next = unsafe { nat_rust_read_mixin_node(insertion) }.next;
                    if next == proxy {
                        break;
                    }
                    insertion = next;
                }
            }
            unsafe { splice_module_chain(includer, source, insertion, ptr::null_mut(), native_exception) }?;
            index = index.wrapping_add(1);
        }
        Ok(Value::NIL)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, target and argument frame must remain live across hooks.
/// The caller has checked the arity and both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_apply_mixins(
    env: *mut c_void,
    target: Value,
    args: *const c_void,
    count: usize,
    prepend: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let mut index = 0usize;
        while index < count {
            let module = unsafe { nat_rust_argument_value(args, index) };
            let status = unsafe { nat_rust_validate_mixin_argument(env, module, native_exception, &mut result) };
            read_outcome(status, result)?;
            index = index.wrapping_add(1);
        }
        while index != 0 {
            index = index.wrapping_sub(1);
            let module = unsafe { nat_rust_argument_value(args, index) };
            let status = unsafe { nat_rust_call_mixin_hook(env, module, target, prepend, false, native_exception, &mut result) };
            read_outcome(status, result)?;
            let status = unsafe { nat_rust_call_mixin_hook(env, module, target, prepend, true, native_exception, &mut result) };
            read_outcome(status, result)?;
        }
        Ok(target)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn update_named_method_visibility(
    env: *mut c_void,
    owner: Value,
    name: Value,
    visibility: u32,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    let name = unsafe { define_method_name(env, name, native_exception) }?;
    let mut result = 0;
    let status = unsafe {
        nat_rust_update_named_method_visibility(
            env, owner, name.to_bits() as *mut c_void, visibility, native_exception, &mut result,
        )
    };
    read_outcome(status, result).map(|_| ())
}

/// # Safety
///
/// The environment, module, and argument frame must be live across callbacks.
/// Both outcome slots must be writable. Visibility must be a valid native tag.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_set_method_visibility(
    env: *mut c_void,
    receiver: Value,
    args: *const c_void,
    count: usize,
    visibility: u32,
    class_method: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if !class_method && count == 0 {
            let defaults = unsafe { nat_rust_method_definition_defaults(receiver) };
            unsafe { defaults.write(ModuleEvalDefaults { visibility: visibility as c_int, module_function: false }) };
            return Ok(Value::NIL);
        }

        let owner = if class_method {
            unsafe { singleton_class(env, receiver, native_exception) }?
        } else {
            receiver
        };
        let mut result = 0;
        let status = unsafe {
            nat_rust_check_module_mutable(env, owner, native_exception, &mut result)
        };
        read_outcome(status, result)?;

        if count == 1 {
            let argument = unsafe { nat_rust_argument_value(args, 0) };
            if let Some(names) = ArrayHandle::from_value(argument) {
                let mut index = 0usize;
                while let Some(name) = names.get(index) {
                    unsafe { update_named_method_visibility(env, owner, name, visibility, native_exception) }?;
                    index = index.wrapping_add(1);
                }
            } else {
                unsafe { update_named_method_visibility(env, owner, argument, visibility, native_exception) }?;
            }
            return Ok(if class_method { receiver } else { argument });
        }

        let mut index = 0usize;
        while index < count {
            let name = unsafe { nat_rust_argument_value(args, index) };
            unsafe { update_named_method_visibility(env, owner, name, visibility, native_exception) }?;
            index = index.wrapping_add(1);
        }
        if class_method {
            Ok(receiver)
        } else {
            crate::args::args_to_array(args, true, native_exception)
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn mutate_method(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    remove: bool,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    let name = unsafe { define_method_name(env, name, native_exception) }?;
    let mut result = 0;
    let status = unsafe {
        nat_rust_check_module_mutable(env, receiver, native_exception, &mut result)
    };
    read_outcome(status, result)?;
    let status = unsafe {
        nat_rust_mutate_method_under_lock(
            env, receiver, name.to_bits() as *mut c_void, remove, !remove, native_exception,
            &mut result,
        )
    };
    read_outcome(status, result).map(|_| ())
}

/// # Safety
///
/// The environment, receiver, and argument frame must remain live across
/// coercion. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_mutate_methods(
    env: *mut c_void,
    receiver: Value,
    args: *const c_void,
    count: usize,
    remove: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut index = 0usize;
        while index < count {
            let name = unsafe { nat_rust_argument_value(args, index) };
            unsafe { mutate_method(env, receiver, name, remove, native_exception) }?;
            index = index.wrapping_add(1);
        }
        Ok(receiver)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, module, name, and outcome slots must remain live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_undefine_method(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe { mutate_method(env, receiver, name, false, native_exception) };
    unsafe { write_value_outcome(outcome.map(|_| Value::NIL), payload) }
}

pub(crate) unsafe fn define_method_name(
    env: *mut c_void,
    name: Value,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut result = 0;
    let status = unsafe { nat_rust_define_method_name(env, name, native_exception, &mut result) };
    read_value_outcome(status, result)
}

// Keep the tags in sync with the checked Module bindings.
#[allow(dead_code)]
#[repr(u32)]
pub(crate) enum AttributeOperation {
    Attr,
    Reader,
    Writer,
    Accessor,
}

/// # Safety
///
/// The live argument frame must contain count values. The environment, module
/// and both outcome slots must remain valid across Ruby callbacks.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_define_attributes(
    env: *mut c_void, module: Value, args: *const c_void, mut count: usize,
    mut operation: AttributeOperation, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        if matches!(operation, AttributeOperation::Attr) && count == 2 {
            let flag = unsafe { nat_rust_argument_value(args, 1) };
            if flag.is_boolean() {
                let status = unsafe { nat_rust_warn_attribute_boolean(env, native_exception, &mut detail) };
                read_outcome(status, detail)?;
                if flag.is_true() {
                    operation = AttributeOperation::Accessor;
                }
                count = 1;
            }
        }

        let writers: &[bool] = match operation {
            AttributeOperation::Attr | AttributeOperation::Reader => &[false],
            AttributeOperation::Writer => &[true],
            AttributeOperation::Accessor => &[false, true],
        };
        let capacity = count.saturating_mul(writers.len());
        let (_, result) = ArrayHandle::create(capacity, native_exception)?;
        let mut index = 0usize;
        while index < count {
            let argument = unsafe { nat_rust_argument_value(args, index) };
            let status = unsafe { nat_rust_attribute_name(env, argument, native_exception, &mut detail) };
            let name = read_outcome(status, detail)? as *mut c_void;
            for &writer in writers {
                let installed = install_attribute(env, module, name, writer, native_exception)?;
                let status = unsafe { nat_rust_append_symbol(result.to_bits() as *mut c_void, installed, native_exception, &mut detail) };
                read_outcome(status, detail)?;
            }
            index = index.wrapping_add(1);
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// The body of an attr reader or writer; the closure holds the ivar name.
unsafe fn run_attribute(env: *mut c_void, receiver: Value, args: *const c_void, writer: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let name = unsafe { crate::block::closure_value(env, 0) }.to_bits() as *mut c_void;
    let write = writer.then(|| unsafe { nat_rust_argument_value(args, 0) });
    let outcome = unsafe { access_named_ivar(env, receiver, name, write, native_exception) };
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe extern "C" fn run_attribute_reader(
    env: *mut c_void, receiver: Value, args: *mut c_void, _block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { run_attribute(env, receiver, args, false, native_exception, payload) }
}

unsafe extern "C" fn run_attribute_writer(
    env: *mut c_void, receiver: Value, args: *mut c_void, _block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { run_attribute(env, receiver, args, true, native_exception, payload) }
}

// Defines the reader `name` (or with `writer`, `name=`) for `@name`, and
// returns the method's name.
fn install_attribute(env: *mut c_void, module: Value, name: *mut c_void, writer: bool, native_exception: *mut c_void) -> RubyResult<*mut c_void> {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let to_symbol = |parts: &[Part]| -> RubyResult<Value> {
        let text = crate::errors::message(env, parts, native_exception)?;
        crate::send_with_arguments(env, text, c"to_sym", &[], native_exception)
    };
    let method_name = if writer { to_symbol(&[Part::Display(symbol), Part::Text(b"=")])? } else { symbol };
    let ivar = to_symbol(&[Part::Text(b"@"), Part::Display(symbol)])?;
    let closure = crate::block::closure_env(&[ivar]);
    let (body, arity): (crate::method::CheckedMethodFn, c_int) = if writer { (run_attribute_writer, 1) } else { (run_attribute_reader, 0) };
    let block = unsafe { crate::block::checked_block(module, closure, body, arity, false, ptr::null()) };
    let mut detail = 0;
    let status = unsafe { nat_rust_define_block_body(env, module, method_name.to_bits() as *mut c_void, block, native_exception, &mut detail) };
    read_outcome(status, detail).map(|name| name as *mut c_void)
}

pub(crate) unsafe fn define_copied_method(
    env: *mut c_void,
    receiver: Value,
    name: *mut c_void,
    method: *mut c_void,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut is_class = false;
    let mut is_singleton = false;
    let owner = unsafe { crate::method::nat_rust_method_body_owner(method, &mut is_class, &mut is_singleton) };
    let module = receiver.to_bits() as *mut c_void;
    let mut result = 0;
    if is_class && owner != module {
        let status = unsafe {
            nat_rust_method_body_inherits(module, owner, native_exception, &mut result)
        };
        if read_outcome(status, result)? == 0 {
            let error = if is_singleton {
                MethodBodyError::SingletonOwner
            } else {
                MethodBodyError::ClassOwner
            };
            let status = unsafe {
                method_body_error(env, Value::NIL, owner, error, native_exception, &mut result)
            };
            return read_value_outcome(status, result);
        }
    }
    let status = unsafe {
        nat_rust_define_copied_method(env, receiver, name, method, native_exception, &mut result)
    };
    read_value_outcome(status, result)
}

/// # Safety
///
/// The environment, module, name, and any supplied method source or block
/// must remain live across callbacks. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_define_method(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    source: Value,
    has_source: bool,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let name = unsafe { define_method_name(env, name, native_exception) }?.to_bits() as *mut c_void;
        let mut body = block;
        let error = if has_source {
            match unsafe { nat_rust_read_method_body(source, &mut body) } {
                MethodBodyKind::Proc => None,
                MethodBodyKind::Method => {
                    return unsafe { define_copied_method(env, receiver, name, body, native_exception) };
                }
                MethodBodyKind::Invalid => Some(MethodBodyError::Invalid),
            }
        } else if block.is_null() {
            Some(MethodBodyError::Missing)
        } else {
            None
        };

        let status = if let Some(error) = error {
            unsafe {
                method_body_error(
                    env, source, ptr::null_mut(), error, native_exception, &mut result,
                )
            }
        } else {
            unsafe { nat_rust_define_block_body(env, receiver, name, body, native_exception, &mut result) }
        };
        read_value_outcome(status, result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn insert_method_body(
    env: *mut c_void,
    owner: Value,
    name: *mut c_void,
    method: *mut c_void,
    visibility: u32,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut result = 0;
    let status = unsafe {
        nat_rust_insert_method_body(
            env, owner, name, method, visibility, native_exception, &mut result,
        )
    };
    read_outcome(status, result).map(|_| ())
}

unsafe fn copy_method_body(
    owner: Value,
    name: *mut c_void,
    method: *mut c_void,
    native_exception: *mut c_void,
) -> RubyResult<*mut c_void> {
    let mut result = 0;
    let status = unsafe {
        nat_rust_copy_method_for_owner(owner, name, method, native_exception, &mut result)
    };
    Ok(read_outcome(status, result)? as *mut c_void)
}

unsafe fn export_method_body(
    env: *mut c_void,
    owner: Value,
    name: *mut c_void,
    method: *mut c_void,
    check_frozen: bool,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    let singleton = unsafe { singleton_class(env, owner, native_exception) }?;
    if check_frozen {
        let mut result = 0;
        let status = unsafe {
            nat_rust_check_module_function_singleton(env, owner, singleton, native_exception, &mut result)
        };
        read_outcome(status, result)?;
    }
    let copy = unsafe { copy_method_body(singleton, name, method, native_exception) }?;
    unsafe { insert_method_body(env, singleton, name, copy, PUBLIC_VISIBILITY, native_exception) }
}

pub(crate) unsafe fn make_method_alias(
    env: *mut c_void,
    owner: Value,
    new_name: *mut c_void,
    old_name: *mut c_void,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut result = 0;
    let mut visibility = PUBLIC_VISIBILITY;
    let status = unsafe {
        nat_rust_read_aliased_method(
            env, owner, old_name, &mut visibility, native_exception, &mut result,
        )
    };
    let method = read_outcome(status, result)? as *mut c_void;
    let copy = unsafe { copy_method_body(owner, new_name, method, native_exception) }?;
    unsafe { crate::method::nat_rust_mark_method_alias(copy) };
    unsafe { insert_method_body(env, owner, new_name, copy, visibility, native_exception) }?;
    Ok(Value::from_bits(new_name as u64))
}

/// # Safety
///
/// The environment, module, and interned symbols must remain live. Both
/// outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_make_method_alias(
    env: *mut c_void,
    owner: Value,
    new_name: *mut c_void,
    old_name: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe { make_method_alias(env, owner, new_name, old_name, native_exception) };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, owner, symbol, and method cell must remain live across
/// allocation. The caller supplies valid visibility and writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_install_method_body(
    env: *mut c_void,
    owner: Value,
    name: *mut c_void,
    method: *mut c_void,
    visibility: u32,
    initializer: bool,
    module_function: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let visibility = if initializer { PRIVATE_VISIBILITY } else { visibility };
    let outcome = (|| {
        unsafe { insert_method_body(env, owner, name, method, visibility, native_exception) }?;
        if module_function {
            unsafe { export_method_body(env, owner, name, method, false, native_exception) }?;
        }
        Ok(Value::NIL)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, owner, symbol, and method cell must remain live across
/// allocation. The caller holds the method-table lock and supplies writable
/// outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_apply_resolved_module_function(
    env: *mut c_void,
    owner: Value,
    name: *mut c_void,
    method: *mut c_void,
    copy: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if copy {
            unsafe { export_method_body(env, owner, name, method, true, native_exception) }?;
        } else {
            unsafe { insert_method_body(env, owner, name, method, PRIVATE_VISIBILITY, native_exception) }?;
        }
        Ok(Value::NIL)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn apply_module_function_names(
    env: *mut c_void,
    owner: Value,
    args: *const c_void,
    count: usize,
    copy: bool,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut index = 0usize;
    while index < count {
        let argument = unsafe { nat_rust_argument_value(args, index) };
        let name = unsafe { define_method_name(env, argument, native_exception) }?;
        let mut result = 0;
        let status = unsafe {
            nat_rust_apply_module_function_under_lock(
                env, owner, name.to_bits() as *mut c_void, copy, native_exception, &mut result,
            )
        };
        read_outcome(status, result)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

/// # Safety
///
/// The environment, module, and argument frame must remain live across
/// coercion and allocation. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_function(
    env: *mut c_void,
    owner: Value,
    args: *const c_void,
    count: usize,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let status = unsafe {
            nat_rust_check_module_function_receiver(env, owner, count != 0, native_exception, &mut result)
        };
        read_outcome(status, result)?;
        if count == 0 {
            let defaults = unsafe { nat_rust_method_definition_defaults(owner) };
            unsafe { defaults.write(ModuleEvalDefaults { visibility: PRIVATE_VISIBILITY as c_int, module_function: true }) };
            return Ok(Value::NIL);
        }

        // Ruby changes all instance visibilities before copying any method.
        // Each pass coerces names independently because conversion can run Ruby code.
        unsafe { apply_module_function_names(env, owner, args, count, false, native_exception) }?;
        unsafe { apply_module_function_names(env, owner, args, count, true, native_exception) }?;
        if count == 1 {
            Ok(unsafe { nat_rust_argument_value(args, 0) })
        } else {
            crate::args::args_to_array(args, true, native_exception)
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The scope chain must remain live on the current fiber while accessing the
/// returned defaults. The receiver identifies a live module.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_eval_defaults(
    mut scope: *mut ModuleEvalScope,
    receiver: *mut c_void,
) -> *mut ModuleEvalDefaults {
    while !scope.is_null() {
        if unsafe { (*scope).receiver == receiver } {
            return unsafe { &raw mut (*scope).defaults };
        }
        scope = unsafe { (*scope).previous };
    }
    ptr::null_mut()
}

/// # Safety
///
/// The environment, module receiver, optional argument frame, and optional
/// block must remain live across callbacks. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_evaluate(
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let eval = args.is_null();
    if block.is_null() {
        let message: &[u8] = if eval { b"Natalie only supports module_eval with a block" } else { b"no block given" };
        let class = if eval { c"ArgumentError" } else { c"LocalJumpError" };
        let outcome = crate::errors::raise(env, class, &[crate::errors::Part::Text(message)], native_exception);
        return unsafe { write_value_outcome(outcome, payload) };
    }

    let slot = unsafe { crate::fiber_object::module_eval_slot() };
    let previous = unsafe { slot.read() };
    let mut scope = ModuleEvalScope {
        previous,
        receiver: receiver.to_bits() as *mut c_void,
        defaults: ModuleEvalDefaults {
            visibility: PUBLIC_VISIBILITY as c_int,
            module_function: false,
        },
    };
    let _guard = EvalScopeGuard { slot, previous };
    // The frame stays at this address until the guard unlinks it, including
    // while a Ruby call suspends the current fiber.
    unsafe { slot.write(&raw mut scope) };
    let outcome = if eval {
        let mut block = unsafe { Block::new(env, block, native_exception) };
        block.run_with_receiver(&[receiver], Some(receiver))
    } else {
        let mut result = 0;
        let status = unsafe {
            nat_rust_run_block_with_args(env, receiver, args, block, native_exception, &mut result)
        };
        read_value_outcome(status, result)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn initialize(
    env: *mut c_void,
    receiver: Value,
    block: *mut c_void,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    if !block.is_null() {
        let mut block = unsafe { Block::new(env, block, native_exception) };
        block.run_with_receiver(&[receiver], Some(receiver))?;
    }
    Ok(receiver)
}

/// # Safety
///
/// The environment, receiver and optional block must remain live across the
/// callback. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_initialize(
    env: *mut c_void,
    receiver: Value,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe { initialize(env, receiver, block, native_exception) };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the method-table lock and supplies live list state,
/// ancestor nodes, a result Array, and writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_collect_method_names(
    list: *mut c_void,
    receiver: *mut c_void,
    include_super: bool,
    visibility_mask: u8,
    result: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut seen = SymbolTable::new(16);
    let mut module = receiver;
    while !module.is_null() {
        let mut owner = core::ptr::null_mut();
        let next = unsafe { nat_rust_read_ancestor(module, &mut owner) };
        // A prepended receiver still owns the table of locally listed names.
        let table = if module == receiver || !owner.is_null() {
            unsafe { nat_rust_methods_table(module) }.cast::<MethodTable>()
        } else {
            core::ptr::null()
        };
        if let Some(table) = unsafe { table.as_ref() } {
            for entry in table.entries() {
                let name = unsafe { (*entry).name };
                if !seen.insert(name, ()).1 {
                    continue;
                }
                let mut visibility = 0;
                let status = unsafe {
                    nat_rust_reflected_method_visibility(
                        list, name, &mut visibility, native_exception, payload,
                    )
                };
                if !matches!(status, Status::Ok) {
                    return status;
                }
                if visibility_mask & visibility != 0 {
                    let status = unsafe {
                        crate::nat_rust_append_symbol(result, name, native_exception, payload)
                    };
                    if !matches!(status, Status::Ok) {
                        return status;
                    }
                }
            }
        }
        if !include_super {
            break;
        }
        module = next;
    }
    Status::Ok
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies a live module and
/// interned name. A non-null owner slot must be writable.
pub(crate) unsafe fn probe_constant(
    module: *mut c_void,
    name: *mut c_void,
    owner: *mut *mut c_void,
) -> *mut c_void {
    let table = unsafe { nat_rust_constant_table(module) }.cast::<Constants>();
    let constant = unsafe { nat_rust_const_table_get(table, name) };
    if !constant.is_null() && !owner.is_null() {
        unsafe { owner.write(nat_rust_constant_owner(module)) };
    }
    constant
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies a live ancestor chain
/// and symbol. A non-null owner slot must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_in_constant_hierarchy(
    mut scope: *mut c_void,
    name: *mut c_void,
    object_boundary: *mut c_void,
    basic_object_boundary: *mut c_void,
    owner: *mut *mut c_void,
) -> *mut c_void {
    while !scope.is_null() && scope != object_boundary && scope != basic_object_boundary {
        let mut module = scope;
        let mut next_scope = core::ptr::null_mut::<c_void>();
        while !module.is_null() {
            let mut is_iclass = false;
            let mut is_hollow = false;
            let next =
                unsafe { nat_rust_read_ancestor_links(module, &mut is_iclass, &mut is_hollow) };

            if module != scope && !is_iclass {
                if next_scope.is_null() {
                    next_scope = module;
                }
                // A hollow superclass starts the next scope, but its prepends
                // are still searched in this pass.
                if !is_hollow {
                    break;
                }
            }
            if !is_hollow {
                let constant = unsafe { probe_constant(module, name, owner) };
                if !constant.is_null() {
                    return constant;
                }
            }
            module = next;
        }
        scope = next_scope;
    }
    core::ptr::null_mut()
}

/// # Safety
///
/// The caller holds the native lock and supplies a live ancestor chain.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ancestors_include(
    mut module: *mut c_void,
    sought: *mut c_void,
) -> bool {
    while !module.is_null() {
        let mut owner = core::ptr::null_mut();
        module = unsafe { nat_rust_read_ancestor(module, &mut owner) };
        if !owner.is_null() && owner == sought {
            return true;
        }
    }
    false
}

// Keep the tags in sync with AncestorRelation in module_object.cpp.
#[repr(i8)]
pub(crate) enum AncestorRelation {
    Descendant = -1,
    Same = 0,
    Ancestor = 1,
    Unrelated = 2,
}

/// # Safety
///
/// Both modules and their ancestor chains must be live under the native lock.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_compare_ancestors(
    module: *mut c_void,
    other: *mut c_void,
) -> AncestorRelation {
    if module == other {
        return AncestorRelation::Same;
    }
    let mut owner = core::ptr::null_mut();
    let parent = unsafe { nat_rust_read_ancestor(module, &mut owner) };
    if unsafe { nat_rust_ancestors_include(parent, other) } {
        return AncestorRelation::Descendant;
    }
    let other_parent = unsafe { nat_rust_read_ancestor(other, &mut owner) };
    if unsafe { nat_rust_ancestors_include(other_parent, module) } {
        return AncestorRelation::Ancestor;
    }
    AncestorRelation::Unrelated
}

/// # Safety
///
/// The caller holds the native lock and supplies a live ancestor chain, a Ruby
/// array, and writable exception and payload slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_collect_ancestors(
    receiver: *mut c_void,
    ancestors: *mut c_void,
    included_only: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut module = receiver;
    while !module.is_null() {
        let mut owner = core::ptr::null_mut();
        module = unsafe { nat_rust_read_ancestor(module, &mut owner) };
        if owner.is_null() {
            continue;
        }
        if included_only && (owner == receiver || !unsafe { nat_rust_is_module_owner(owner) }) {
            continue;
        }
        let status = unsafe { nat_rust_append_module(ancestors, owner, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}

/// # Safety
///
/// The caller supplies a live lexical chain, a result Array, and valid
/// exception and payload slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_collect_nesting(
    mut scope: *mut c_void,
    result: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    while !scope.is_null() {
        let (parent, module) = unsafe { lexical_scope::links(scope) };
        let status = unsafe { nat_rust_append_module(result, module, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        scope = parent;
    }
    Status::Ok
}

/// # Safety
///
/// The caller holds the native lock and supplies a live module and ancestor
/// chain, a result Array, and valid exception and payload slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_collect_constant_names(
    receiver: *mut c_void,
    object_boundary: *mut c_void,
    inherit: bool,
    result: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut module = receiver;
    let mut hollow = false;
    let mut iclass = false;
    while !module.is_null() {
        if module == object_boundary && module != receiver {
            break;
        }
        let next = if inherit {
            unsafe { nat_rust_read_ancestor_links(module, &mut iclass, &mut hollow) }
        } else {
            core::ptr::null_mut()
        };
        if module == receiver || !hollow {
            let table = unsafe { nat_rust_constant_table(module) }.cast::<Constants>();
            let status = unsafe { append_table_names(table, result, native_exception, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
        module = next;
    }
    Status::Ok
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies live ancestor nodes
/// and an interned name. A non-null value slot must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_class_variable(
    mut module: *mut c_void,
    name: *mut c_void,
    value: *mut Value,
) -> *mut c_void {
    let mut owner = core::ptr::null_mut();
    while !module.is_null() {
        let next = unsafe { nat_rust_read_ancestor(module, &mut owner) };
        if !owner.is_null() {
            let table = unsafe { nat_rust_class_vars_table(module) }.cast::<ClassVariables>();
            if let Some(found) = unsafe { class_variables::get(table, name) } {
                if !value.is_null() {
                    unsafe { value.write(found) };
                }
                return module;
            }
        }
        module = next;
    }
    core::ptr::null_mut()
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies live ancestor nodes,
/// an interned name, and the value being assigned.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_class_variable(
    module: *mut c_void,
    name: *mut c_void,
    value: Value,
) {
    let owner = unsafe { nat_rust_find_class_variable(module, name, core::ptr::null_mut()) };
    let target = if owner.is_null() { module } else { owner };
    let slot = unsafe { nat_rust_class_vars_slot(target) }.cast::<*mut ClassVariables>();
    unsafe { class_variables::set(slot, name, value) };
}

unsafe fn write_class_variable(
    env: *mut c_void,
    target: *mut c_void,
    name: *mut c_void,
    value: Value,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let owner = unsafe { nat_rust_constant_owner(target) };
    let mut result = 0;
    let status = unsafe {
        nat_rust_check_module_mutable(
            env, Value::from_bits(owner as u64), native_exception, &mut result,
        )
    };
    read_outcome(status, result)?;
    let slot = unsafe { nat_rust_class_vars_slot(target) }.cast::<*mut ClassVariables>();
    unsafe { class_variables::set(slot, name, value) };
    Ok(value)
}

/// # Safety
///
/// The caller holds the GC lock and provides the live lexical chain, an
/// interned name, a valid operation tag, and writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_lexical_cvar(
    env: *mut c_void,
    mut scope: *mut c_void,
    name: *mut c_void,
    value: Value,
    operation: LexicalClassVariableOperation,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let module = loop {
            if scope.is_null() {
                let mut result = 0;
                let status = unsafe { raise_top_level_cvar(env, native_exception, &mut result) };
                return read_value_outcome(status, result);
            }
            let (parent, module) = unsafe { lexical_scope::links(scope) };
            if !module.is_null() && !unsafe { nat_rust_cvar_singleton_scope(module) } {
                break module;
            }
            scope = parent;
        };
        let mut found = Value::NIL;
        let owner = unsafe { nat_rust_find_class_variable(module, name, &mut found) };
        match operation {
            LexicalClassVariableOperation::Write => {
                let target = if owner.is_null() { module } else { owner };
                unsafe { write_class_variable(env, target, name, value, native_exception) }
            }
            LexicalClassVariableOperation::Read if owner.is_null() => {
                let mut result = 0;
                let status = unsafe {
                    class_variable_error(
                        env, Value::from_bits(module as u64), name, false, false,
                        native_exception, &mut result,
                    )
                };
                read_value_outcome(status, result)
            }
            _ => Ok(found),
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment and values must remain live across coercion. Both outcome
/// slots must be writable and the operation must match the native enum.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_reflect_class_variable(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    value: Value,
    operation: ClassVariableOperation,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let status = unsafe { nat_rust_class_variable_name(env, name, native_exception, &mut result) };
        let name = read_outcome(status, result)? as *mut c_void;
        let status = unsafe {
            nat_rust_reflect_cvar_locked(env, receiver, name, value, operation, native_exception, &mut result)
        };
        read_value_outcome(status, result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the native lock and supplies the live receiver, its
/// class-variable lookup scope, and a validated class-variable name.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_apply_reflected_cvar(
    env: *mut c_void,
    receiver: Value,
    scope: *mut c_void,
    name: *mut c_void,
    value: Value,
    operation: ClassVariableOperation,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let module = receiver.to_bits() as *mut c_void;
        let mut result = 0;
        if matches!(operation, ClassVariableOperation::Remove) {
            let status = unsafe {
                nat_rust_check_module_mutable(env, receiver, native_exception, &mut result)
            };
            read_outcome(status, result)?;
        }
        let table = unsafe { nat_rust_class_vars_table(module) }.cast_mut().cast::<ClassVariables>();
        if matches!(operation, ClassVariableOperation::Remove) {
            if let Some(removed) = unsafe { class_variables::remove(table, name) } {
                return Ok(removed);
            }
        }

        let mut found = Value::NIL;
        let owner = if scope != module {
            if let Some(local) = unsafe { class_variables::get(table, name) } {
                found = local;
                module
            } else {
                unsafe { nat_rust_find_class_variable(scope, name, &mut found) }
            }
        } else {
            unsafe { nat_rust_find_class_variable(scope, name, &mut found) }
        };

        match operation {
            ClassVariableOperation::Defined => Ok(Value::from_bool(!owner.is_null())),
            ClassVariableOperation::Get if !owner.is_null() => Ok(found),
            ClassVariableOperation::Set => {
                let target = if owner.is_null() { module } else { owner };
                unsafe { write_class_variable(env, target, name, value, native_exception) }
            }
            _ => {
                let status = unsafe {
                    class_variable_error(
                        env, receiver, name, matches!(operation, ClassVariableOperation::Remove),
                        !owner.is_null(), native_exception, &mut result,
                    )
                };
                read_value_outcome(status, result)
            }
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies a live receiver and
/// ancestor chain, a result Array, and writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_collect_class_variable_names(
    receiver: *mut c_void,
    scope: *mut c_void,
    inherit: bool,
    result: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut seen = inherit.then(|| SymbolTable::new(16));
    let table = unsafe { nat_rust_class_vars_table(receiver) }.cast::<ClassVariables>();
    let status = unsafe {
        class_variables::append_names(table, result, seen.as_mut(), native_exception, payload)
    };
    if !matches!(status, Status::Ok) || !inherit {
        return status;
    }

    let mut owner = core::ptr::null_mut();
    let mut module = if scope == receiver {
        unsafe { nat_rust_read_ancestor(receiver, &mut owner) }
    } else {
        scope
    };
    while !module.is_null() {
        let next = unsafe { nat_rust_read_ancestor(module, &mut owner) };
        if !owner.is_null() {
            let table = unsafe { nat_rust_class_vars_table(module) }.cast::<ClassVariables>();
            let status = unsafe {
                class_variables::append_names(
                    table, result, seen.as_mut(), native_exception, payload,
                )
            };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
        module = next;
    }
    Status::Ok
}

/// # Safety
///
/// The native caller holds the method-table lock and supplies a live chain,
/// a cache slot, interned names, and writable output slots. An anchored
/// lookup also supplies an initialized anchor_found slot.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_method(
    mut module: *mut c_void,
    name: *mut c_void,
    anchor_name: *mut c_void,
    anchor: *const c_void,
    anchor_found: *mut bool,
    cache: *mut *mut MethodCache,
    version: c_int,
    matched: *mut *mut c_void,
    result: *mut TableMethod,
) -> bool {
    // Cached entries only store the method and visibility. An owner request
    // needs the matching ancestor, which can differ from the body's owner.
    if anchor.is_null() && matched.is_null() {
        if let Some(cached) = unsafe { cached_method(cache.read(), version, name) } {
            unsafe { result.write(cached) };
            return true;
        }
    }
    let mut past_anchor = anchor.is_null() || unsafe { anchor_found.read() };
    let mut table = core::ptr::null();
    while !module.is_null() {
        let lookup_name = if past_anchor { name } else { anchor_name };
        let next = unsafe { nat_rust_read_method_ancestor(module, &mut table) };
        if let Some(entry) = unsafe { table_method(table.cast::<MethodTable>(), lookup_name) } {
            let method = entry.method.cast_const();
            if !past_anchor && method == anchor {
                unsafe { anchor_found.write(true) };
                past_anchor = true;
            } else if past_anchor && (method.is_null() || method != anchor) {
                // Stop at undef. Skip visibility shims that repeat the anchor.
                if anchor.is_null() {
                    unsafe { cache_method(cache, version, name, entry) };
                }
                if !matched.is_null() && !method.is_null() {
                    unsafe { matched.write(module) };
                }
                unsafe { result.write(entry) };
                return true;
            }
        }
        module = next;
    }
    false
}

fn module_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    read_value_outcome(status, detail)
}

fn class_variable_method(
    env: *mut c_void, module: Value, args: &crate::rust_method::MethodArgs, operation: ClassVariableOperation, ne: *mut c_void,
) -> RubyResult<Value> {
    let value = if args.len() > 1 { args.get(1) } else { Value::NIL };
    module_outcome(|payload| unsafe { nat_rust_reflect_class_variable(env, module, args.get(0), value, operation, ne, payload) })
}

fn visibility_method(
    env: *mut c_void, module: Value, args: &crate::rust_method::MethodArgs, visibility: u32, class_method: bool, ne: *mut c_void,
) -> RubyResult<Value> {
    module_outcome(|payload| unsafe {
        nat_rust_module_set_method_visibility(env, module, args.frame(), args.len(), visibility, class_method, ne, payload)
    })
}

fn constant_mutation(
    env: *mut c_void, module: Value, args: &crate::rust_method::MethodArgs, mutation: crate::constant::ConstantMutation, ne: *mut c_void,
) -> RubyResult<Value> {
    module_outcome(|payload| unsafe { crate::constant::nat_rust_mutate_constants(env, module, args.frame(), args.len(), mutation, ne, payload) })
}

// MethodVisibility in native code: private, protected, public.
const PRIVATE: u32 = 0;
const PROTECTED: u32 = 1;
const PUBLIC: u32 = 2;

crate::rust_method::rust_method!(nat_rust_module_cvar_defined_p, |env, m, args, _, _, ne| class_variable_method(env, m, &args, ClassVariableOperation::Defined, ne));
crate::rust_method::rust_method!(nat_rust_module_cvar_get, |env, m, args, _, _, ne| class_variable_method(env, m, &args, ClassVariableOperation::Get, ne));
crate::rust_method::rust_method!(nat_rust_module_cvar_set, |env, m, args, _, _, ne| class_variable_method(env, m, &args, ClassVariableOperation::Set, ne));
crate::rust_method::rust_method!(nat_rust_module_remove_cvar, |env, m, args, _, _, ne| class_variable_method(env, m, &args, ClassVariableOperation::Remove, ne));
crate::rust_method::rust_method!(nat_rust_module_private, |env, m, args, _, _, ne| visibility_method(env, m, &args, PRIVATE, false, ne));
crate::rust_method::rust_method!(nat_rust_module_protected, |env, m, args, _, _, ne| visibility_method(env, m, &args, PROTECTED, false, ne));
crate::rust_method::rust_method!(nat_rust_module_public, |env, m, args, _, _, ne| visibility_method(env, m, &args, PUBLIC, false, ne));
crate::rust_method::rust_method!(nat_rust_module_private_class_method, |env, m, args, _, _, ne| visibility_method(env, m, &args, PRIVATE, true, ne));
crate::rust_method::rust_method!(nat_rust_module_public_class_method, |env, m, args, _, _, ne| visibility_method(env, m, &args, PUBLIC, true, ne));
crate::rust_method::rust_method!(nat_rust_module_deprecate_constant, |env, m, args, _, _, ne| constant_mutation(env, m, &args, crate::constant::ConstantMutation::Deprecate, ne));
crate::rust_method::rust_method!(nat_rust_module_private_constant, |env, m, args, _, _, ne| constant_mutation(env, m, &args, crate::constant::ConstantMutation::Private, ne));
crate::rust_method::rust_method!(nat_rust_module_public_constant, |env, m, args, _, _, ne| constant_mutation(env, m, &args, crate::constant::ConstantMutation::Public, ne));
crate::rust_method::rust_method!(nat_rust_module_remove_const, |env, m, args, _, _, ne| constant_mutation(env, m, &args, crate::constant::ConstantMutation::Remove, ne));
crate::rust_method::rust_method!(nat_rust_module_remove_method, |env, m, args, _, _, ne| {
    module_outcome(|payload| unsafe { nat_rust_module_mutate_methods(env, m, args.frame(), args.len(), true, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_module_undef_method, |env, m, args, _, _, ne| {
    module_outcome(|payload| unsafe { nat_rust_module_mutate_methods(env, m, args.frame(), args.len(), false, ne, payload) })
});

fn mixin_method(env: *mut c_void, module: Value, args: &crate::rust_method::MethodArgs, prepend: bool, ne: *mut c_void) -> RubyResult<Value> {
    module_outcome(|payload| unsafe { nat_rust_apply_mixins(env, module, args.frame(), args.len(), prepend, ne, payload) })
}

fn attribute_method(env: *mut c_void, module: Value, args: &crate::rust_method::MethodArgs, operation: AttributeOperation, ne: *mut c_void) -> RubyResult<Value> {
    module_outcome(|payload| unsafe { nat_rust_define_attributes(env, module, args.frame(), args.len(), operation, ne, payload) })
}

crate::rust_method::rust_method!(nat_rust_module_include, |env, m, args, _, _, ne| mixin_method(env, m, &args, false, ne));
crate::rust_method::rust_method!(nat_rust_module_prepend, |env, m, args, _, _, ne| mixin_method(env, m, &args, true, ne));
crate::rust_method::rust_method!(nat_rust_module_attr, |env, m, args, _, _, ne| attribute_method(env, m, &args, AttributeOperation::Attr, ne));
crate::rust_method::rust_method!(nat_rust_module_attr_reader, |env, m, args, _, _, ne| attribute_method(env, m, &args, AttributeOperation::Reader, ne));
crate::rust_method::rust_method!(nat_rust_module_attr_writer, |env, m, args, _, _, ne| attribute_method(env, m, &args, AttributeOperation::Writer, ne));
crate::rust_method::rust_method!(nat_rust_module_attr_accessor, |env, m, args, _, _, ne| attribute_method(env, m, &args, AttributeOperation::Accessor, ne));
crate::rust_method::rust_method!(nat_rust_module_module_function, |env, m, args, _, _, ne| {
    module_outcome(|payload| unsafe { nat_rust_module_function(env, m, args.frame(), args.len(), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_module_autoload_p, |env, m, args, _, _, ne| {
    let inherit = args.len() < 2 || args.get(1).is_truthy();
    module_outcome(|payload| unsafe { crate::constant::nat_rust_query_autoload(env, m, args.get(0), inherit, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_module_const_set, |env, m, args, _, _, ne| {
    module_outcome(|payload| unsafe { crate::constant::nat_rust_assign_reflected_constant(env, m, args.get(0), args.get(1), ne, payload) })
});

pub(crate) fn is_module(value: Value) -> bool {
    matches!(unsafe { crate::object::nat_rust_value_type(value) }, crate::object::MODULE | crate::object::CLASS)
}

fn module_pointer(module: Value) -> *mut c_void {
    module.to_bits() as *mut c_void
}

fn ancestry_method(env: *mut c_void, module: Value, other: Value, reverse: bool, allow_equal: bool, ne: *mut c_void) -> RubyResult<Value> {
    if !is_module(other) {
        return crate::integer_methods::integer_error(env, c"TypeError", c"compared with non class/module", ne);
    }
    let _lock = crate::gc::GcLock::new();
    let (left, right) = if reverse { (other, module) } else { (module, other) };
    let relation = unsafe { nat_rust_compare_ancestors(module_pointer(left), module_pointer(right)) };
    Ok(match relation {
        AncestorRelation::Unrelated => Value::NIL,
        AncestorRelation::Descendant => Value::from_bool(true),
        AncestorRelation::Same => Value::from_bool(allow_equal),
        AncestorRelation::Ancestor => Value::from_bool(false),
    })
}

fn collect_ancestor_modules(module: Value, included_only: bool, ne: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let (_, result) = crate::array_object::ArrayHandle::create(0, ne)?;
    let mut detail = 0;
    let status = unsafe { nat_rust_collect_ancestors(module_pointer(module), result.to_bits() as *mut c_void, included_only, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    Ok(result)
}

crate::rust_method::rust_method!(nat_rust_module_lt, |env, m, args, _, _, ne| ancestry_method(env, m, args.get(0), false, false, ne));
crate::rust_method::rust_method!(nat_rust_module_lte, |env, m, args, _, _, ne| ancestry_method(env, m, args.get(0), false, true, ne));
crate::rust_method::rust_method!(nat_rust_module_gt, |env, m, args, _, _, ne| ancestry_method(env, m, args.get(0), true, false, ne));
crate::rust_method::rust_method!(nat_rust_module_gte, |env, m, args, _, _, ne| ancestry_method(env, m, args.get(0), true, true, ne));
crate::rust_method::rust_method!(nat_rust_module_cmp, |_, m, args, _, _, _| {
    let other = args.get(0);
    if !is_module(other) {
        return Ok(Value::NIL);
    }
    let _lock = crate::gc::GcLock::new();
    Ok(match unsafe { nat_rust_compare_ancestors(module_pointer(m), module_pointer(other)) } {
        AncestorRelation::Unrelated => Value::NIL,
        relation => Value::from_fixnum(relation as i64),
    })
});
crate::rust_method::rust_method!(nat_rust_module_case_equal, |_, m, args, _, _, _| {
    Ok(Value::from_bool(unsafe { crate::object::nat_rust_value_is_a(args.get(0), m) }))
});
crate::rust_method::rust_method!(nat_rust_module_ancestors, |_, m, _, _, _, ne| collect_ancestor_modules(m, false, ne));
crate::rust_method::rust_method!(nat_rust_module_included_modules, |_, m, _, _, _, ne| collect_ancestor_modules(m, true, ne));
crate::rust_method::rust_method!(nat_rust_module_include_p, |env, m, args, _, _, ne| {
    let sought = args.get(0);
    if unsafe { crate::object::nat_rust_value_type(sought) } != crate::object::MODULE {
        let message = crate::format_start(c"wrong argument type ", ne)?;
        let class = crate::send_with_arguments(env, sought, c"class", &[], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[], ne)?], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected Module)", ne)?], ne)?;
        let error = crate::top_level_constant(env, c"TypeError", ne)?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    let _lock = crate::gc::GcLock::new();
    let ancestry = unsafe { module_ancestry(module_pointer(m)) }.cast::<ModuleAncestry>();
    let next = unsafe { nat_rust_module_chain_next(ancestry) };
    Ok(Value::from_bool(sought.to_bits() != m.to_bits() && unsafe { nat_rust_ancestors_include(next, module_pointer(sought)) }))
});

extern "C" {
}

crate::rust_method::rust_method!(nat_rust_module_name, |_, m, _, _, _, ne| {
    let mut detail = 0;
    let status = unsafe { nat_rust_module_name_string(m, ne, &mut detail) };
    crate::read_value_outcome(status, detail)
});
crate::rust_method::rust_method!(nat_rust_module_to_s, |_, m, _, _, _, ne| {
    let mut detail = 0;
    let status = unsafe { nat_rust_module_inspect_string(m, ne, &mut detail) };
    crate::read_value_outcome(status, detail)
});
crate::rust_method::rust_method!(nat_rust_module_mixin_notification, |_, _, _, _, _, _| Ok(Value::NIL));

crate::rust_method::rust_method!(nat_rust_module_initialize_method, |env, m, _, _, block, ne| {
    module_outcome(|p| unsafe { nat_rust_module_initialize(env, m, block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_module_define_method_method, |env, m, args, _, block, ne| {
    let has_source = args.len() == 2;
    let source = if has_source { args.get(1) } else { Value::NIL };
    module_outcome(|p| unsafe { nat_rust_module_define_method(env, m, args.get(0), source, has_source, block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_module_eval_method, |env, m, _, _, block, ne| {
    module_outcome(|p| unsafe { nat_rust_module_evaluate(env, m, core::ptr::null_mut(), block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_module_exec_method, |env, m, args, _, block, ne| {
    module_outcome(|p| unsafe { nat_rust_module_evaluate(env, m, args.frame().cast_mut(), block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_main_define_method, |env, main, args, _, block, ne| {
    let has_source = args.len() == 2;
    let source = if has_source { args.get(1) } else { Value::NIL };
    let class = crate::object::real_class(main);
    module_outcome(|p| unsafe { nat_rust_module_define_method(env, class, args.get(0), source, has_source, block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_main_to_s, |_, _, _, _, _, ne| crate::format_start(c"main", ne));

#[repr(C)]
struct MethodList {
    env: *mut c_void,
    receiver: *mut c_void,
}

pub(crate) const REFLECT_PRIVATE: u8 = 1;
pub(crate) const REFLECT_PROTECTED: u8 = 2;
pub(crate) const REFLECT_PUBLIC: u8 = 4;

fn include_inherited(inherit: Option<Value>) -> bool {
    inherit.map_or(true, |value| value.is_truthy())
}

pub(crate) fn collect_names(env: *mut c_void, module: Value, include_super: bool, mask: u8, ne: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let (_, result) = crate::array_object::ArrayHandle::create(0, ne)?;
    let mut list = MethodList { env, receiver: module_pointer(module) };
    let mut detail = 0;
    let status = unsafe {
        nat_rust_collect_method_names((&mut list as *mut MethodList).cast(), module_pointer(module), include_super, mask, result.to_bits() as *mut c_void, ne, &mut detail)
    };
    crate::read_outcome(status, detail)?;
    Ok(result)
}

fn optional(args: &crate::rust_method::MethodArgs) -> Option<Value> {
    if args.len() > 0 { Some(args.get(0)) } else { None }
}

crate::rust_method::rust_method!(nat_rust_module_instance_methods, |env, m, args, _, _, ne| {
    collect_names(env, m, include_inherited(optional(&args)), REFLECT_PUBLIC | REFLECT_PROTECTED, ne)
});
crate::rust_method::rust_method!(nat_rust_module_private_instance_methods, |env, m, args, _, _, ne| {
    collect_names(env, m, include_inherited(optional(&args)), REFLECT_PRIVATE, ne)
});
crate::rust_method::rust_method!(nat_rust_module_protected_instance_methods, |env, m, args, _, _, ne| {
    collect_names(env, m, include_inherited(optional(&args)), REFLECT_PROTECTED, ne)
});
crate::rust_method::rust_method!(nat_rust_module_public_instance_methods, |env, m, args, _, _, ne| {
    collect_names(env, m, include_inherited(optional(&args)), REFLECT_PUBLIC, ne)
});
crate::rust_method::rust_method!(nat_rust_module_constants, |env, m, args, _, _, ne| {
    let object = crate::top_level_constant(env, c"Object", ne)?;
    let _lock = crate::gc::GcLock::new();
    let (_, result) = crate::array_object::ArrayHandle::create(0, ne)?;
    let mut detail = 0;
    let status = unsafe {
        nat_rust_collect_constant_names(module_pointer(m), module_pointer(object), include_inherited(optional(&args)), result.to_bits() as *mut c_void, ne, &mut detail)
    };
    crate::read_outcome(status, detail)?;
    Ok(result)
});

extern "C" {
}

pub(crate) fn symbol_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Value> {
    use crate::object::{nat_rust_value_type, INTEGER, STRING, SYMBOL};
    let value_type = unsafe { nat_rust_value_type(value) };
    let stringish = value_type == STRING || (value_type != INTEGER && value_type != SYMBOL && crate::responds_to(env, value, c"to_str", ne)?);
    match value_type {
        SYMBOL => Ok(value),
        _ if stringish => {
            let string = crate::value::coerce_value(env, value, crate::value::ValueConversion::String, ne)?;
            crate::send_with_arguments(env, string, c"to_sym", &[], ne)
        }
        _ => {
            let message = crate::send_with_arguments(env, value, c"inspect", &[], ne)?;
            let message = crate::send_with_arguments(env, message, c"+", &[crate::format_start(c" is not a symbol nor a string", ne)?], ne)?;
            let error = crate::top_level_constant(env, c"TypeError", ne)?;
            let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
            unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
        }
    }
}

fn text(env: *mut c_void, parts: &[Value], ne: *mut c_void) -> RubyResult<Value> {
    let message = crate::format_start(c"", ne)?;
    let mut index = 0;
    while let Some(&part) = parts.get(index) {
        let piece = crate::send_with_arguments(env, part, c"to_s", &[], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[piece], ne)?;
        index = index.wrapping_add(1);
    }
    Ok(message)
}

fn raise_name_error(env: *mut c_void, message: Value, name: Value, ne: *mut c_void) -> RubyResult<Value> {
    let error = crate::top_level_constant(env, c"NameError", ne)?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
    let ivar = crate::value::intern_method_name(c"@name", ne)?;
    crate::send_with_arguments(env, exception, c"instance_variable_set", &[ivar, name], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
}

fn module_kind(module: Value) -> &'static core::ffi::CStr {
    if unsafe { crate::object::nat_rust_value_type(module) } == crate::object::CLASS { c"class" } else { c"module" }
}

fn defined_method(env: *mut c_void, module: Value, name: Value, ne: *mut c_void) -> RubyResult<(*const c_void, u32)> {
    let (mut method, mut visibility) = (core::ptr::null(), 0u32);
    if unsafe { nat_rust_module_lookup_method(module, name, &mut method, &mut visibility) } {
        return Ok((method, visibility));
    }
    let owner = module_outcome(|p| unsafe { nat_rust_module_inspect_string(module, ne, p) })?;
    let message = text(
        env,
        &[crate::format_start(c"undefined method '", ne)?, name, crate::format_start(c"' for ", ne)?, crate::format_start(module_kind(module), ne)?, crate::format_start(c" '", ne)?, owner, crate::format_start(c"'", ne)?],
        ne,
    )?;
    raise_name_error(env, message, name, ne)?;
    Ok((core::ptr::null(), 0))
}

crate::rust_method::rust_method!(nat_rust_module_method_defined_p, |env, m, args, _, _, ne| {
    let name = symbol_argument(env, args.get(0), ne)?;
    let (mut method, mut visibility) = (core::ptr::null(), 0u32);
    Ok(Value::from_bool(unsafe { nat_rust_module_lookup_method(m, name, &mut method, &mut visibility) }))
});
crate::rust_method::rust_method!(nat_rust_module_instance_method, |env, m, args, _, _, ne| {
    let name = symbol_argument(env, args.get(0), ne)?;
    let (method, _) = defined_method(env, m, name, ne)?;
    crate::method_object::new_unbound_method(m, method, ne)
});
crate::rust_method::rust_method!(nat_rust_module_public_instance_method, |env, m, args, _, _, ne| {
    let name = symbol_argument(env, args.get(0), ne)?;
    let (method, visibility) = defined_method(env, m, name, ne)?;
    let restriction = match visibility {
        0 => c"' is private",
        1 => c"' is protected",
        _ => return crate::method_object::new_unbound_method(m, method, ne),
    };
    let owner = module_outcome(|p| unsafe { nat_rust_module_inspect_string(m, ne, p) })?;
    let message = text(
        env,
        &[crate::format_start(c"method `", ne)?, name, crate::format_start(c"' for ", ne)?, crate::format_start(module_kind(m), ne)?, crate::format_start(c" `", ne)?, owner, crate::format_start(restriction, ne)?],
        ne,
    )?;
    raise_name_error(env, message, name, ne)
});
crate::rust_method::rust_method!(nat_rust_kernel_method, |env, object, args, _, _, ne| {
    let name = symbol_argument(env, args.get(0), ne)?;
    let module = crate::object::singleton_or_class(object);
    let (mut method, mut visibility) = (core::ptr::null(), 0u32);
    if unsafe { nat_rust_module_lookup_method(module, name, &mut method, &mut visibility) } {
        return crate::method_object::new_method_object(object, method, core::ptr::null_mut(), ne);
    }
    if crate::send_with_arguments(env, object, c"respond_to_missing?", &[name, Value::from_bool(true)], ne)?.is_truthy() {
        let missing = crate::value::intern_method_name(c"method_missing", ne)?;
        if unsafe { nat_rust_module_lookup_method(module, missing, &mut method, &mut visibility) } {
            return crate::method_object::new_method_object(object, method, name.to_bits() as *mut c_void, ne);
        }
    }
    let inspected = crate::send_with_arguments(env, name, c"inspect", &[], ne)?;
    let class_name = module_outcome(|p| unsafe { nat_rust_module_inspect_string(crate::object::real_class(object), ne, p) })?;
    let message = text(env, &[crate::format_start(c"undefined method `", ne)?, inspected, crate::format_start(c"' for ", ne)?, class_name, crate::format_start(c":Class", ne)?], ne)?;
    let error = crate::top_level_constant(env, c"NoMethodError", ne)?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
});

extern "C" {
}

fn optional_symbol(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Option<Value>> {
    use crate::object::{nat_rust_value_type, INTEGER, STRING, SYMBOL};
    let value_type = unsafe { nat_rust_value_type(value) };
    if value_type == INTEGER {
        return Ok(None);
    }
    if value_type == SYMBOL {
        return Ok(Some(value));
    }
    if value_type == STRING || crate::responds_to(env, value, c"to_str", ne)? {
        let string = crate::value::coerce_value(env, value, crate::value::ValueConversion::String, ne)?;
        return crate::send_with_arguments(env, string, c"to_sym", &[], ne).map(Some);
    }
    Ok(None)
}

fn alias_name(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Value> {
    if let Some(symbol) = optional_symbol(env, value, ne)? {
        return Ok(symbol);
    }
    let inspected = crate::send_with_arguments(env, value, c"inspect", &[], ne)?;
    let message = crate::send_with_arguments(env, inspected, c"+", &[crate::format_start(c" is not a symbol", ne)?], ne)?;
    let error = crate::top_level_constant(env, c"TypeError", ne)?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
}

crate::rust_method::rust_method!(nat_rust_module_alias_method, |env, m, args, _, _, ne| {
    let new_name = alias_name(env, args.get(0), ne)?;
    let old_name = alias_name(env, args.get(1), ne)?;
    module_outcome(|p| unsafe { nat_rust_make_method_alias(env, m, new_name.to_bits() as *mut c_void, old_name.to_bits() as *mut c_void, ne, p) })?;
    Ok(new_name)
});
crate::rust_method::rust_method!(nat_rust_module_class_variables, |_, m, args, _, _, ne| {
    let inherit = if args.len() > 0 { args.get(0).is_truthy() } else { true };
    let _lock = crate::gc::GcLock::new();
    let (_, result) = crate::array_object::ArrayHandle::create(0, ne)?;
    let target = unsafe { nat_rust_module_cvar_target(m) };
    let mut detail = 0;
    let status = unsafe { nat_rust_collect_class_variable_names(module_pointer(m), target, inherit, result.to_bits() as *mut c_void, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    Ok(result)
});

fn main_visibility(
    env: *mut c_void, main: Value, frame: *const c_void, count: usize, visibility: u32,
    method: unsafe extern "C" fn(*mut c_void, Value, *const c_void, *const crate::rust_method::Keyword, *mut c_void, *mut c_void, *mut u64) -> Status,
    ne: *mut c_void,
) -> RubyResult<Value> {
    if count == 0 {
        unsafe { nat_rust_set_top_level_visibility(visibility) };
        return Ok(Value::NIL);
    }
    let class = crate::object::real_class(main);
    module_outcome(|p| unsafe { method(env, class, frame, core::ptr::null(), core::ptr::null_mut(), ne, p) })
}

crate::rust_method::rust_method!(nat_rust_main_private, |env, main, args, _, _, ne| main_visibility(env, main, args.frame(), args.len(), 0, nat_rust_module_private, ne));
crate::rust_method::rust_method!(nat_rust_main_protected, |env, main, args, _, _, ne| main_visibility(env, main, args.frame(), args.len(), 1, nat_rust_module_protected, ne));
crate::rust_method::rust_method!(nat_rust_main_public, |env, main, args, _, _, ne| main_visibility(env, main, args.frame(), args.len(), 2, nat_rust_module_public, ne));
crate::rust_method::rust_method!(nat_rust_main_include, |env, main, args, _, _, ne| {
    let class = crate::object::real_class(main);
    module_outcome(|p| unsafe { nat_rust_module_include(env, class, args.frame(), core::ptr::null(), core::ptr::null_mut(), ne, p) })
});

extern "C" {
}

fn query_constant(env: *mut c_void, receiver: Value, name: Value, inherit: bool, defined_only: bool, ne: *mut c_void) -> RubyResult<Value> {
    let is_symbol = unsafe { crate::object::nat_rust_value_type(name) } == crate::object::SYMBOL;
    let name = if is_symbol { name } else { crate::value::coerce_value(env, name, crate::value::ValueConversion::String, ne)? };
    let source = if is_symbol { crate::send_with_arguments(env, name, c"to_s", &[], ne)? } else { name };
    let encoding = crate::encoding::nat_rust_value_encoding(env, name);
    // Callbacks during lookup may mutate the caller's string, so walk a private copy.
    let source_pointer = source.to_bits() as *mut c_void;
    let text = unsafe {
        crate::string_object::string_from_bytes(crate::string_object::string_bytes_address(source_pointer), crate::string_object::string_length_at(source_pointer), crate::encoding::nat_rust_value_encoding(env, source), ne)
    }?;
    let pointer = text.to_bits() as *mut c_void;
    let (bytes, length) = unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) };
    let object = crate::top_level_constant(env, c"Object", ne)?;
    let basic_object = crate::top_level_constant(env, c"BasicObject", ne)?;
    let result = module_outcome(|p| unsafe {
        crate::constant::nat_rust_query_constant_path(
            env, receiver, name, bytes, length, is_symbol, encoding, inherit, defined_only, module_pointer(object), module_pointer(basic_object), ne, p,
        )
    })?;
    core::hint::black_box(text);
    Ok(result)
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_const_query(
    env: *mut c_void, receiver: Value, name: Value, inherit: bool, defined_only: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { crate::write_value_outcome(query_constant(env, receiver, name, inherit, defined_only, native_exception), payload) }
}

crate::rust_method::rust_method!(nat_rust_module_const_get, |env, m, args, _, _, ne| {
    let inherit = if args.len() > 1 { args.get(1).is_truthy() } else { true };
    query_constant(env, m, args.get(0), inherit, false, ne)
});
crate::rust_method::rust_method!(nat_rust_module_const_defined_p, |env, m, args, _, _, ne| {
    let inherit = if args.len() > 1 { args.get(1).is_truthy() } else { true };
    query_constant(env, m, args.get(0), inherit, true, ne)
});

crate::rust_method::rust_method!(nat_rust_module_nesting, |env, _, _, _, _, ne| {
    let _lock = crate::gc::GcLock::new();
    let (_, result) = crate::array_object::ArrayHandle::create(0, ne)?;
    let scope = unsafe { crate::env::caller_lexical_scope(env) };
    let mut detail = 0;
    let status = unsafe { nat_rust_collect_nesting(scope, result.to_bits() as *mut c_void, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    Ok(result)
});

extern "C" {
}

fn splice(receiver: Value, source: Value, prepend: bool, ne: *mut c_void) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    let mut detail = 0;
    let status = unsafe { nat_rust_splice_mixin(module_pointer(receiver), module_pointer(source), prepend, ne, &mut detail) };
    // A failed allocation can leave earlier nodes in the chain.
    unsafe { nat_rust_increment_method_cache_version() };
    crate::read_outcome(status, detail)?;
    Ok(())
}

fn wrong_type(env: *mut c_void, value: Value, expected: &core::ffi::CStr, ne: *mut c_void) -> RubyResult<Value> {
    let owner = module_outcome(|p| unsafe { nat_rust_module_inspect_string(crate::object::real_class(value), ne, p) })?;
    let message = text(env, &[crate::format_start(c"wrong argument type ", ne)?, owner, crate::format_start(expected, ne)?], ne)?;
    let error = crate::top_level_constant(env, c"TypeError", ne)?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
}

fn mixin_feature(env: *mut c_void, source: Value, target: Value, prepend: bool, ne: *mut c_void) -> RubyResult<Value> {
    if unsafe { crate::object::nat_rust_value_type(source) } != crate::object::MODULE {
        return wrong_type(env, source, c" (expected Module)", ne);
    }
    if !is_module(target) {
        return wrong_type(env, target, c" (expected Class)", ne);
    }
    crate::assert_not_frozen(env, target, ne)?;
    let cyclic = {
        let _lock = crate::gc::GcLock::new();
        unsafe { nat_rust_ancestors_include(module_pointer(source), module_pointer(target)) }
    };
    if cyclic {
        let message = if prepend { c"cyclic prepend detected" } else { c"cyclic include detected" };
        return crate::integer_methods::integer_error(env, c"ArgumentError", message, ne);
    }
    splice(target, source, prepend, ne)?;
    Ok(source)
}

crate::rust_method::rust_method!(nat_rust_module_append_features, |env, m, args, _, _, ne| mixin_feature(env, m, args.get(0), false, ne));
crate::rust_method::rust_method!(nat_rust_module_prepend_features, |env, m, args, _, _, ne| mixin_feature(env, m, args.get(0), true, ne));
crate::rust_method::rust_method!(nat_rust_module_extend_object, |env, m, args, _, _, ne| {
    let object = args.get(0);
    crate::assert_not_frozen(env, object, ne)?;
    let singleton = module_outcome(|p| unsafe { crate::object::nat_rust_singleton_class(env, object, ne, p) })?;
    splice(singleton, m, false, ne)?;
    Ok(object)
});
crate::rust_method::rust_method!(nat_rust_module_const_missing, |env, m, args, _, _, ne| {
    let name = args.get(0);
    let name_text = crate::send_with_arguments(env, name, c"to_s", &[], ne)?;
    let object = crate::top_level_constant(env, c"Object", ne)?;
    let message = if m.to_bits() == object.to_bits() {
        text(env, &[crate::format_start(c"uninitialized constant ", ne)?, name_text], ne)?
    } else {
        let owner = module_outcome(|p| unsafe { nat_rust_module_inspect_string(m, ne, p) })?;
        text(env, &[crate::format_start(c"uninitialized constant ", ne)?, owner, crate::format_start(c"::", ne)?, name_text], ne)?
    };
    let reported = if unsafe { crate::object::nat_rust_value_type(name) } == crate::object::SYMBOL { name } else { name_text };
    raise_name_error(env, message, reported, ne)
});

unsafe fn raise_top_level_cvar(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"RuntimeError", &[Part::Text(b"class variable access from toplevel")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn class_variable_error(env: *mut c_void, receiver: Value, name: *mut c_void, removing: bool, inherited: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome = {
        let name = Value::from_bits(name as u64);
        let parts = if removing && inherited {
            [Part::Text(b"cannot remove "), Part::Display(name), Part::Text(b" for "), Part::Display(receiver)]
        } else if removing {
            [Part::Text(b"class variable "), Part::Display(name), Part::Text(b" not defined for "), Part::Display(receiver)]
        } else {
            [Part::Text(b"uninitialized class variable "), Part::Display(name), Part::Text(b" in "), Part::Display(receiver)]
        };
        crate::errors::raise_name_error(env, name, &parts, native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn method_body_error(env: *mut c_void, source: Value, owner: *mut c_void, error: MethodBodyError, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = match error {
        MethodBodyError::Missing => raise(env, c"ArgumentError", &[Part::Text(b"tried to create Proc object without a block")], native_exception),
        MethodBodyError::Invalid => {
            let parts = [Part::Text(b"wrong argument type "), Part::ClassOf(source), Part::Text(b" (expected Proc/Method/UnboundMethod)")];
            raise(env, c"TypeError", &parts, native_exception)
        }
        MethodBodyError::SingletonOwner => {
            raise(env, c"TypeError", &[Part::Text(b"can't bind singleton method to a different class")], native_exception)
        }
        MethodBodyError::ClassOwner => {
            let parts = [Part::Text(b"bind argument must be a subclass of "), Part::Display(Value::from_bits(owner as u64))];
            raise(env, c"TypeError", &parts, native_exception)
        }
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// object_layout.cpp checks this offset.
unsafe fn module_ancestry(node: *const c_void) -> *const c_void {
    (node as *const u8).wrapping_add(88) as *const c_void
}

// object_layout.cpp checks this offset.
unsafe fn module_identity(module: *const c_void) -> *const c_void {
    (module as *const u8).wrapping_add(56) as *const c_void
}

unsafe fn nat_rust_validate_mixin_argument(env: *mut c_void, module: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome: RubyResult<u64> = if unsafe { crate::object::nat_rust_value_type(module) } == crate::object::MODULE {
        Ok(0)
    } else {
        crate::errors::raise(env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::ClassOf(module), Part::Text(b" (expected Module)")], native_exception)
    };
    unsafe { crate::write_outcome(outcome, payload) }
}

// append_features/included, or prepend_features/prepended.
unsafe fn nat_rust_call_mixin_hook(env: *mut c_void, module: Value, target: Value, prepend: bool, after: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let hook = match (prepend, after) {
        (true, true) => c"prepended",
        (true, false) => c"prepend_features",
        (false, true) => c"included",
        (false, false) => c"append_features",
    };
    let outcome = crate::send_with_arguments(env, module, hook, &[target], native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_warn_attribute_boolean(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::errors::verbose_warn(env, &[crate::errors::Part::Text(b"optional boolean argument is obsoleted")], native_exception).map(|_| 0);
    unsafe { crate::write_outcome(outcome, payload) }
}

// An attr_* name: a Symbol (or String) naming a local or a constant.
unsafe fn nat_rust_attribute_name(env: *mut c_void, name: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome = (|| {
        let symbol = symbol_argument(env, name, native_exception)?;
        if !crate::symbol_object::is_local_name(symbol) && !crate::symbol_object::is_constant_name(symbol) {
            return crate::errors::raise_name_error(
                env, symbol, &[Part::Text(b"invalid attribute name '"), crate::symbol_object::name_part(symbol), Part::Text(b"'")], native_exception,
            );
        }
        Ok(symbol)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_define_method_name(env: *mut c_void, name: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(symbol_argument(env, name, native_exception), payload) }
}

unsafe fn nat_rust_class_variable_name(env: *mut c_void, name: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome = (|| {
        let symbol = symbol_argument(env, name, native_exception)?;
        if !crate::symbol_object::is_class_variable_name(symbol) {
            return crate::errors::raise_name_error(
                env, symbol, &[Part::Text(b"`"), crate::symbol_object::name_part(symbol), Part::Text(b"' is not allowed as a class variable name")], native_exception,
            );
        }
        Ok(symbol.to_bits())
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_is_module_owner(owner: *const c_void) -> bool {
    unsafe { crate::object::nat_rust_value_type(Value::from_bits(owner as u64)) == crate::object::MODULE }
}

unsafe fn nat_rust_set_top_level_visibility(visibility: u32) {
    unsafe { (*crate::global_env::global_env_data()).top_level_method_visibility = visibility as c_int };
}

unsafe fn nat_rust_increment_method_cache_version() {
    let data = crate::global_env::global_env_data();
    unsafe { (*data).method_cache_version = (*data).method_cache_version.wrapping_add(1) };
}

/// The payload after a module's object header. object_layout.cpp checks the
/// offsets.
#[repr(C)]
struct ModuleData {
    constants: *mut c_void,
    identity: [usize; 4],
    ancestry: [usize; 5],
    method_cache: *mut c_void,
    methods: *mut c_void,
    class_vars: *mut c_void,
    definition_defaults: ModuleEvalDefaults,
}

const MODULE_DATA_OFFSET: usize = 48;
const ICLASS_DATA_OFFSET: usize = 184;
const _: () = assert!(core::mem::size_of::<ModuleData>() == 112 && core::mem::offset_of!(ModuleData, methods) == 88);

fn module_data(module: *mut c_void) -> *mut ModuleData {
    module.cast::<u8>().wrapping_add(MODULE_DATA_OFFSET).cast()
}

pub(crate) fn ancestry_of(module: *mut c_void) -> *const ModuleAncestry {
    unsafe { core::ptr::addr_of!((*module_data(module)).ancestry) }.cast()
}

fn is_iclass(module: *mut c_void) -> bool {
    let value = Value::from_bits(module as u64);
    unsafe { crate::object::nat_rust_value_type(value) == crate::object::CLASS && crate::class_object::class_kind(value).1 }
}

fn is_origin_hollow(module: *mut c_void) -> bool {
    let origin = unsafe { (*ancestry_of(module)).origin };
    !origin.is_null() && origin != module
}

// The module whose tables an IClass shares; any other module is its own.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_owner(module: *mut c_void) -> *mut c_void {
    if is_iclass(module) {
        unsafe { crate::iclass_object::nat_rust_iclass_wrapped(module.cast::<u8>().wrapping_add(ICLASS_DATA_OFFSET).cast()) }
    } else {
        module
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_table(module: *mut c_void) -> *const c_void {
    unsafe { (*module_data(nat_rust_constant_owner(module))).constants }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_methods_table(module: *mut c_void) -> *const c_void {
    unsafe { (*module_data(nat_rust_constant_owner(module))).methods }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_class_vars_table(module: *mut c_void) -> *const c_void {
    unsafe { (*module_data(nat_rust_constant_owner(module))).class_vars }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_class_vars_slot(module: *mut c_void) -> *mut c_void {
    unsafe { core::ptr::addr_of_mut!((*module_data(nat_rust_constant_owner(module))).class_vars) }.cast()
}

// `class << foo; @@x = 1; end` sets the class variable on foo: class
// variables skip singleton classes attached to modules.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_module_cvar_target(module: Value) -> *mut c_void {
    if unsafe { crate::object::nat_rust_value_type(module) } == crate::object::CLASS {
        let (singleton, _, attached) = unsafe { crate::class_object::class_kind(module) };
        if singleton && !attached.is_null() {
            let attached_type = unsafe { crate::object::nat_rust_value_type(Value::from_bits(attached as u64)) };
            if attached_type == crate::object::CLASS || attached_type == crate::object::MODULE {
                return attached;
            }
        }
    }
    module.to_bits() as *mut c_void
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_read_ancestor_links(module: *mut c_void, iclass: *mut bool, hollow: *mut bool) -> *mut c_void {
    unsafe {
        iclass.write(is_iclass(module));
        hollow.write(is_origin_hollow(module));
        (*ancestry_of(module)).next
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_read_ancestor(module: *mut c_void, owner: *mut *mut c_void) -> *mut c_void {
    unsafe {
        owner.write(if is_origin_hollow(module) { core::ptr::null_mut() } else { nat_rust_constant_owner(module) });
        (*ancestry_of(module)).next
    }
}

unsafe fn nat_rust_read_mixin_node(node: *mut c_void) -> MixinNode {
    let owner = if is_origin_hollow(node) { core::ptr::null_mut() } else { unsafe { nat_rust_constant_owner(node) } };
    MixinNode { next: unsafe { (*ancestry_of(node)).next }, owner, is_iclass: is_iclass(node) }
}

unsafe fn nat_rust_read_method_ancestor(module: *mut c_void, table: *mut *const c_void) -> *mut c_void {
    unsafe {
        table.write(if is_origin_hollow(module) { core::ptr::null() } else { nat_rust_methods_table(module) });
        (*ancestry_of(module)).next
    }
}

/// Whether `module` is a singleton class.
///
/// # Safety
///
/// `module` must be a live module or class.
pub(crate) unsafe fn nat_rust_cvar_singleton_scope(module: *mut c_void) -> bool {
    let value = Value::from_bits(module as u64);
    unsafe { crate::object::nat_rust_value_type(value) == crate::object::CLASS && crate::class_object::class_kind(value).0 }
}

/// The visibility and module_function state for methods defined in
/// `receiver`: the innermost module_eval scope's, or the module's own.
///
/// # Safety
///
/// `receiver` must be a live module.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_definition_defaults(receiver: Value) -> *mut ModuleEvalDefaults {
    let module = receiver.to_bits() as *mut c_void;
    if !crate::thread_object::current_fiber().is_null() {
        let scope = unsafe { crate::fiber_object::module_eval_slot().read() };
        let defaults = unsafe { nat_rust_module_eval_defaults(scope, module) };
        if !defaults.is_null() {
            return defaults;
        }
    }
    unsafe { core::ptr::addr_of_mut!((*module_data(module)).definition_defaults) }
}

/// # Safety
///
/// `receiver` must be a live module and the outcome slots writable.
pub(crate) unsafe fn nat_rust_check_module_mutable(env: *mut c_void, receiver: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_outcome(crate::assert_not_frozen_for(env, receiver, receiver, native_exception).map(|()| 0), payload) }
}

pub(crate) fn identity_of(module: *mut c_void) -> *mut ModuleIdentity {
    unsafe { module_identity(module) }.cast_mut().cast()
}

/// Traces a module's or class's ModuleData, and for classes its ClassData
/// and an IClass's IClassData.
///
/// # Safety
///
/// `module` must be a live module or class and the outcome slots writable.
pub(crate) unsafe fn trace_module_cell(module: *mut c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = unsafe { &*module_data(module) };
    let outcome = (|| {
        let mut detail = 0;
        let identity = core::ptr::addr_of!(data.identity).cast();
        read_outcome(unsafe { nat_rust_trace_module_owner(identity, visitor, native_exception, &mut detail) }, detail)?;
        read_outcome(unsafe { nat_rust_trace_module_ancestry(ancestry_of(module), visitor, native_exception, &mut detail) }, detail)?;
        if !data.constants.is_null() {
            read_outcome(unsafe { crate::constant::nat_rust_trace_constant_table(data.constants.cast(), visitor, native_exception, &mut detail) }, detail)?;
        }
        if !data.methods.is_null() {
            read_outcome(unsafe { crate::method::nat_rust_trace_method_table(data.methods.cast(), visitor, native_exception, &mut detail) }, detail)?;
        }
        if !data.method_cache.is_null() {
            read_outcome(unsafe { crate::method::nat_rust_trace_method_cache(data.method_cache.cast(), visitor, native_exception, &mut detail) }, detail)?;
        }
        if !data.class_vars.is_null() {
            read_outcome(unsafe { crate::class_variables::nat_rust_trace_cvars(data.class_vars.cast(), visitor, native_exception, &mut detail) }, detail)?;
        }
        let value = Value::from_bits(module as u64);
        if unsafe { crate::object::nat_rust_value_type(value) } == crate::object::CLASS {
            let class_data = unsafe { crate::class_object::nat_rust_class_data(value) };
            read_outcome(unsafe { crate::class_object::nat_rust_trace_class_data(class_data, visitor, native_exception, &mut detail) }, detail)?;
            if is_iclass(module) {
                let iclass = module.cast::<u8>().wrapping_add(ICLASS_DATA_OFFSET).cast();
                read_outcome(unsafe { crate::iclass_object::nat_rust_trace_iclass(iclass, visitor, native_exception, &mut detail) }, detail)?;
            }
        }
        Ok(0)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

/// Releases a module's or class's tables.
///
/// # Safety
///
/// `module` must be a module or class being destroyed.
pub(crate) unsafe fn drop_module_cell(module: *mut c_void) {
    let data = module_data(module);
    unsafe {
        nat_rust_drop_module_identity(core::ptr::addr_of_mut!((*data).identity).cast());
        nat_rust_drop_module_ancestry(core::ptr::addr_of_mut!((*data).ancestry).cast());
        crate::constant::nat_rust_const_table_drop((*data).constants.cast());
        crate::method::nat_rust_method_table_drop((*data).methods.cast());
        crate::method::nat_rust_method_cache_drop((*data).method_cache.cast());
        crate::class_variables::nat_rust_cvar_table_drop((*data).class_vars.cast());
    }
}

/// The constant table slot a module stores constants in (an IClass's
/// wrapped module's).
pub(crate) fn constants_slot(module: *mut c_void) -> *mut *mut c_void {
    unsafe { core::ptr::addr_of_mut!((*module_data(nat_rust_constant_owner(module))).constants) }
}

/// The method `name` resolves to from `module` and its visibility. The
/// method is null for an undefined (`undef_method`) entry; None means no
/// entry at all.
pub(crate) fn find_method(module: *mut c_void, name: *mut c_void) -> Option<(*mut c_void, u32)> {
    let _lock = crate::gc::GcLock::new();
    let mut entry = crate::method::TableMethod { method: ptr::null_mut(), visibility: 0 };
    let cache = unsafe { core::ptr::addr_of_mut!((*module_data(module)).method_cache) }.cast();
    let version = unsafe { (*crate::global_env::global_env_data()).method_cache_version };
    let found = unsafe {
        nat_rust_find_method(module, name, ptr::null_mut(), ptr::null(), ptr::null_mut(), cache, version, ptr::null_mut(), &mut entry)
    };
    found.then_some((entry.method, entry.visibility))
}

/// The method named `name` that `module`'s ancestors define after
/// `anchor`, or null.
pub(crate) fn find_method_after(module: *mut c_void, name: *mut c_void, anchor_name: *mut c_void, anchor: *const c_void, anchor_found: *mut bool) -> *mut c_void {
    let _lock = crate::gc::GcLock::new();
    let mut entry = crate::method::TableMethod { method: ptr::null_mut(), visibility: 0 };
    let cache = unsafe { core::ptr::addr_of_mut!((*module_data(module)).method_cache) }.cast();
    let version = unsafe { (*crate::global_env::global_env_data()).method_cache_version };
    let found = unsafe { nat_rust_find_method(module, name, anchor_name, anchor, anchor_found, cache, version, ptr::null_mut(), &mut entry) };
    if found { entry.method } else { ptr::null_mut() }
}

/// Looks up a defined method, writing it and its visibility.
///
/// # Safety
///
/// `module` must be a live module and the output slots writable.
pub(crate) unsafe fn nat_rust_module_lookup_method(module: Value, name: Value, method: *mut *const c_void, visibility: *mut u32) -> bool {
    match find_method(module.to_bits() as *mut c_void, name.to_bits() as *mut c_void) {
        Some((found, found_visibility)) if !found.is_null() => {
            unsafe {
                method.write(found);
                visibility.write(found_visibility);
            }
            true
        }
        _ => false,
    }
}

unsafe fn nat_rust_reflected_method_visibility(list: *mut c_void, name: *mut c_void, visibility: *mut u8, _native_exception: *mut c_void, _payload: *mut u64) -> Status {
    let receiver = unsafe { (*list.cast::<MethodList>()).receiver };
    let bit = match find_method(receiver, name) {
        Some((method, found_visibility)) if !method.is_null() => match found_visibility {
            0 => 1,
            1 => 2,
            _ => 4,
        },
        _ => 0,
    };
    unsafe { visibility.write(bit) };
    Status::Ok
}

/// Raises NameError for a method `module` doesn't define.
pub(crate) fn undefined_method_error<T>(env: *mut c_void, module: *mut c_void, name: *mut c_void, native_exception: *mut c_void) -> RubyResult<T> {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let module_value = Value::from_bits(module as u64);
    let kind: &[u8] = if unsafe { crate::object::nat_rust_value_type(module_value) } == crate::object::CLASS { b"' for class '" } else { b"' for module '" };
    let module_name = module_name(module, true, native_exception)?.unwrap_or(Value::NIL);
    crate::errors::raise_name_error(
        env, symbol, &[Part::Text(b"undefined method '"), crate::symbol_object::name_part(symbol), Part::Text(kind), Part::Display(module_name), Part::Text(b"'")],
        native_exception,
    )
}

// The method alias_method copies, after checking that the owner can change.
unsafe fn nat_rust_read_aliased_method(
    env: *mut c_void, owner: Value, name: *mut c_void, visibility: *mut u32, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        crate::assert_not_frozen_for(env, owner, owner, native_exception)?;
        let module = owner.to_bits() as *mut c_void;
        match find_method(module, name) {
            Some((method, found_visibility)) if !method.is_null() => {
                unsafe { visibility.write(found_visibility) };
                Ok(method as u64)
            }
            _ => undefined_method_error(env, module, name, native_exception),
        }
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

fn methods_slot(module: *mut c_void) -> *mut *mut crate::method::MethodTable {
    unsafe { core::ptr::addr_of_mut!((*module_data(module)).methods) }.cast()
}

/// Sets the visibility of `name` in `receiver`, copying an inherited method
/// into it.
///
/// # Safety
///
/// `receiver` must be a live module and the outcome slots writable.
pub(crate) unsafe fn nat_rust_update_named_method_visibility(
    env: *mut c_void, receiver: Value, name: *mut c_void, visibility: u32, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let _lock = crate::gc::GcLock::new();
    let module = receiver.to_bits() as *mut c_void;
    let outcome = match find_method(module, name) {
        Some((mut method, _)) if !method.is_null() => {
            // An inherited method gets a copy owned by this module, as an
            // alias so `super` still starts from its original definition.
            if unsafe { crate::method::method_owner(method) } != module {
                let (bytes, length) = symbol_bytes(name);
                method = unsafe { crate::method::method_from_other(bytes, length, module, method) };
                unsafe { crate::method::nat_rust_mark_method_alias(method) };
            }
            unsafe {
                nat_rust_increment_method_cache_version();
                crate::method::nat_rust_method_table_set(methods_slot(module), name, method, visibility);
            }
            Ok(0)
        }
        _ => undefined_method_error(env, module, name, native_exception),
    };
    unsafe { crate::write_outcome(outcome, payload) }
}

/// remove_method (remove) or undef_method on `receiver`.
///
/// # Safety
///
/// `receiver` must be a live module and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_mutate_method_under_lock(
    env: *mut c_void, receiver: Value, name: *mut c_void, remove: bool, require_inherited_lookup: bool, native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    use crate::errors::Part;
    let _lock = crate::gc::GcLock::new();
    let module = receiver.to_bits() as *mut c_void;
    let outcome = (|| {
        if require_inherited_lookup && !find_method(module, name).is_some_and(|(method, _)| !method.is_null()) {
            return undefined_method_error(env, module, name, native_exception);
        }
        if !unsafe { crate::method::nat_rust_mutate_method_table(methods_slot(module), name, remove, PUBLIC_VISIBILITY) } {
            let symbol = Value::from_bits(name as u64);
            let module_name = module_name(module, true, native_exception)?.unwrap_or(Value::NIL);
            return crate::errors::raise_name_error(
                env, symbol, &[Part::Text(b"method '"), crate::symbol_object::name_part(symbol), Part::Text(b"' not defined in "), Part::Display(module_name)],
                native_exception,
            );
        }
        unsafe { nat_rust_increment_method_cache_version() };
        Ok(0)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_check_module_function_receiver(env: *mut c_void, owner: Value, named: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = if unsafe { crate::object::nat_rust_value_type(owner) } == crate::object::CLASS {
        crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(b"module_function must be called for modules")], native_exception)
    } else if named {
        crate::assert_not_frozen_for(env, owner, owner, native_exception).map(|()| 0)
    } else {
        Ok(0)
    };
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_check_module_function_singleton(env: *mut c_void, owner: Value, singleton: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_outcome(crate::assert_not_frozen_for(env, singleton, owner, native_exception).map(|()| 0), payload) }
}

unsafe fn nat_rust_append_module(result: *mut c_void, module: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::nat_rust_append_symbol(result, module, native_exception, payload) }
}

// Whether `receiver` is a proper descendant of `owner`.
unsafe fn nat_rust_method_body_inherits(receiver: *mut c_void, owner: *mut c_void, _native_exception: *mut c_void, payload: *mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    let inherits = owner != receiver && unsafe { nat_rust_ancestors_include((*ancestry_of(receiver)).next, owner) };
    unsafe { payload.write(u64::from(inherits)) };
    Status::Ok
}

// module_function for one method: the method `name` resolves to from
// `owner` (or Object), copied to the singleton unless it is private and
// `copy` is false.
unsafe fn nat_rust_apply_module_function_under_lock(
    env: *mut c_void, owner: Value, name: *mut c_void, copy: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let _lock = crate::gc::GcLock::new();
    let module = owner.to_bits() as *mut c_void;
    let object = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object) };
    let found = find_method(module, name).or_else(|| find_method(object, name));
    match found {
        Some((method, visibility)) if !method.is_null() => {
            if !copy && visibility == PRIVATE_VISIBILITY {
                return Status::Ok;
            }
            unsafe { nat_rust_apply_resolved_module_function(env, owner, name, method, copy, native_exception, payload) }
        }
        _ => unsafe { crate::write_outcome(undefined_method_error::<u64>(env, module, name, native_exception), payload) },
    }
}

/// The block of a Proc or the method of a Method/UnboundMethod that
/// define_method was given.
///
/// # Safety
///
/// `body` must be writable.
pub(crate) unsafe fn nat_rust_read_method_body(source: Value, body: *mut *mut c_void) -> MethodBodyKind {
    match unsafe { crate::object::nat_rust_value_type(source) } {
        crate::object::PROC => {
            unsafe { body.write(crate::proc_object::nat_rust_proc_block(source)) };
            MethodBodyKind::Proc
        }
        crate::object::METHOD | crate::object::UNBOUND_METHOD => {
            unsafe { body.write(crate::method_object::nat_rust_method_object_method(source).cast_mut()) };
            MethodBodyKind::Method
        }
        _ => MethodBodyKind::Invalid,
    }
}

unsafe fn nat_rust_insert_method_body(
    _env: *mut c_void, owner: Value, name: *mut c_void, method: *mut c_void, visibility: u32, _native_exception: *mut c_void, _payload: *mut u64,
) -> Status {
    let _lock = crate::gc::GcLock::new();
    unsafe {
        nat_rust_increment_method_cache_version();
        crate::method::nat_rust_method_table_set(methods_slot(owner.to_bits() as *mut c_void), name, method, visibility);
    }
    Status::Ok
}

unsafe fn nat_rust_reflect_cvar_locked(
    env: *mut c_void, receiver: Value, name: *mut c_void, value: Value, operation: ClassVariableOperation, native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let _lock = crate::gc::GcLock::new();
    let scope = unsafe { nat_rust_module_cvar_target(receiver) };
    unsafe { nat_rust_apply_reflected_cvar(env, receiver, scope, name, value, operation, native_exception, payload) }
}

// Installs `method` as `name` in `receiver` with the current definition
// defaults; `initialize` is always private.
unsafe fn install_with_defaults(env: *mut c_void, receiver: Value, name: *mut c_void, method: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let initialize = match crate::value::intern_method_name(c"initialize", native_exception) {
        Ok(symbol) => symbol.to_bits() as *mut c_void == name,
        Err(exit) => return unsafe { crate::write_outcome(Err(exit), payload) },
    };
    let defaults = unsafe { &*nat_rust_method_definition_defaults(receiver) };
    unsafe { nat_rust_install_method_body(env, receiver, name, method, defaults.visibility as u32, initialize, defaults.module_function, native_exception, payload) }
}

fn symbol_bytes(name: *mut c_void) -> (*const u8, usize) {
    match crate::symbol_object::name_part(Value::from_bits(name as u64)) {
        crate::errors::Part::Bytes(bytes, length) => (bytes, length),
        _ => (ptr::null(), 0),
    }
}

/// define_method with a block.
///
/// # Safety
///
/// `receiver` and `block` must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_define_block_body(env: *mut c_void, receiver: Value, name: *mut c_void, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    if let Err(exit) = crate::assert_not_frozen_for(env, receiver, receiver, native_exception) {
        return unsafe { crate::write_outcome(Err(exit), payload) };
    }
    let (bytes, length) = symbol_bytes(name);
    let method = unsafe { crate::method::method_from_block(bytes, length, receiver.to_bits() as *mut c_void, block) };
    let status = unsafe { install_with_defaults(env, receiver, name, method, native_exception, payload) };
    if matches!(status, Status::Ok) {
        unsafe { payload.write(name as u64) };
    }
    status
}

// define_method with a Method or UnboundMethod.
unsafe fn nat_rust_define_copied_method(env: *mut c_void, receiver: Value, name: *mut c_void, method: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    if let Err(exit) = crate::assert_not_frozen_for(env, receiver, receiver, native_exception) {
        return unsafe { crate::write_outcome(Err(exit), payload) };
    }
    let (bytes, length) = symbol_bytes(name);
    let copy = unsafe { crate::method::method_from_other(bytes, length, receiver.to_bits() as *mut c_void, method) };
    let status = unsafe { install_with_defaults(env, receiver, name, copy, native_exception, payload) };
    if matches!(status, Status::Ok) {
        unsafe { payload.write(name as u64) };
    }
    status
}

unsafe fn nat_rust_copy_method_for_owner(owner: Value, name: *mut c_void, method: *mut c_void, _native_exception: *mut c_void, payload: *mut u64) -> Status {
    let (bytes, length) = symbol_bytes(name);
    unsafe { payload.write(crate::method::method_from_other(bytes, length, owner.to_bits() as *mut c_void, method) as u64) };
    Status::Ok
}

/// Defines a native method `name` in `receiver`.
///
/// # Safety
///
/// `env` and `receiver` must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_define_native_method(
    env: *mut c_void, receiver: Value, name: *mut c_void, scope: *mut c_void, function: *const c_void, arity: c_int, break_point: c_int,
    visibility: u32, parameters: *const c_void, checked_function: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    if let Err(exit) = crate::assert_not_frozen_for(env, receiver, receiver, native_exception) {
        return unsafe { crate::write_outcome(Err(exit), payload) };
    }
    let (bytes, length) = symbol_bytes(name);
    let (file, line) = unsafe { crate::env::env_file_line(env) };
    let method = unsafe {
        crate::method::method_from_function(bytes, length, receiver.to_bits() as *mut c_void, scope, function, checked_function, arity, break_point, file, line, parameters)
    };
    let initialize = match crate::value::intern_method_name(c"initialize", native_exception) {
        Ok(symbol) => symbol.to_bits() as *mut c_void == name,
        Err(exit) => return unsafe { crate::write_outcome(Err(exit), payload) },
    };
    let module_function = unsafe { (*nat_rust_method_definition_defaults(receiver)).module_function };
    unsafe { nat_rust_install_method_body(env, receiver, name, method, visibility, initialize, module_function, native_exception, payload) }
}

/// Resets `private`/`module_function` defaults after a class body.
pub(crate) fn reset_definition_defaults(module: *mut c_void) {
    const PUBLIC: c_int = 2;
    unsafe { (*module_data(module)).definition_defaults = ModuleEvalDefaults { visibility: PUBLIC, module_function: false } };
}

const MODULE_SIZE: usize = MODULE_DATA_OFFSET + core::mem::size_of::<ModuleData>();

/// A new, empty module or class cell whose module tables are ready; the
/// caller finishes a class's own data.
pub(crate) fn allocate_module_cell(klass: *mut c_void, object_type: c_int, size: usize, native_exception: *mut c_void) -> RubyResult<Value> {
    extern "C" {
        fn memset(destination: *mut c_void, value: c_int, len: usize) -> *mut c_void;
    }
    let _lock = crate::gc::GcLock::new();
    let cell = crate::object::allocate_object(klass, object_type, size, native_exception)?;
    unsafe { memset(cell.wrapping_add(MODULE_DATA_OFFSET).cast(), 0, size.wrapping_sub(MODULE_DATA_OFFSET)) };
    let module = cell.cast::<c_void>();
    let data = module_data(module);
    unsafe {
        (*data).definition_defaults = ModuleEvalDefaults { visibility: PUBLIC_VISIBILITY as c_int, module_function: false };
        nat_rust_init_module_identity(core::ptr::addr_of_mut!((*data).identity).cast(), ptr::null_mut());
        nat_rust_init_module_ancestry(core::ptr::addr_of_mut!((*data).ancestry).cast(), ptr::null_mut());
    }
    Ok(Value::from_bits(module as u64))
}

/// A new module of class `klass`.
pub(crate) fn create_module(klass: *mut c_void, object_type: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    allocate_module_cell(klass, object_type, MODULE_SIZE, native_exception)
}

/// A copy of a module or class cell of `size` bytes, for dup and clone:
/// same owner, superclass, constants, methods, and class variables.
pub(crate) fn copy_module_cell(source: Value, size: usize, native_exception: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let original = source.to_bits() as *mut c_void;
    let klass = unsafe { crate::object::nat_rust_value_class(source) };
    let object_type = unsafe { crate::object::nat_rust_value_type(source) };
    let copy = allocate_module_cell(klass, object_type, size, native_exception)?;
    let (from, to) = (module_data(original), module_data(copy.to_bits() as *mut c_void));
    unsafe {
        let owner = nat_rust_module_owner(core::ptr::addr_of!((*from).identity).cast());
        nat_rust_init_module_identity(core::ptr::addr_of_mut!((*to).identity).cast(), owner);
        set_chain_super(copy.to_bits() as *mut c_void, (*ancestry_of(original)).next);
        (*to).constants = crate::constant::nat_rust_const_table_copy((*from).constants.cast()).cast();
        (*to).methods = crate::method::nat_rust_method_table_copy((*from).methods.cast()).cast();
        (*to).class_vars = crate::class_variables::nat_rust_cvar_table_copy((*from).class_vars.cast()).cast();
    }
    Ok(copy)
}

pub(crate) unsafe extern "C" fn copy_module(_env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(copy_module_cell(source, MODULE_SIZE, native_exception), payload) }
}

/// Module.allocate.
pub(crate) unsafe extern "C" fn construct_module(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(create_module(klass.to_bits() as *mut c_void, crate::object::MODULE, native_exception), payload) }
}

/// Sets the module's own name from `length` bytes.
pub(crate) fn set_module_name_bytes(module: *mut c_void, name: *const u8, length: usize) {
    let _lock = crate::gc::GcLock::new();
    let identity = unsafe { core::ptr::addr_of_mut!((*module_data(module)).identity) }.cast();
    unsafe { nat_rust_set_local_module_name(identity, name, length) };
}

/// Sets the module's own name (not its full path).
pub(crate) fn set_module_name(module: *mut c_void, name: &core::ffi::CStr) {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    let _lock = crate::gc::GcLock::new();
    let identity = unsafe { core::ptr::addr_of_mut!((*module_data(module)).identity) }.cast();
    unsafe { nat_rust_set_local_module_name(identity, name.as_ptr().cast(), strlen(name.as_ptr())) };
}

/// Points the module's ancestor chain at `next`, for wiring the core class
/// tree at startup.
pub(crate) fn set_chain_super(module: *mut c_void, next: *mut c_void) {
    unsafe { nat_rust_set_module_chain_next(core::ptr::addr_of_mut!((*module_data(module)).ancestry).cast(), next) };
}

/// Includes `source` in `receiver` unless it is already an ancestor.
pub(crate) fn splice_mixin(receiver: *mut c_void, source: *mut c_void, native_exception: *mut c_void) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    let mut payload = 0;
    let status = unsafe { nat_rust_splice_mixin(receiver, source, false, native_exception, &mut payload) };
    // A failed allocation can leave earlier nodes in the chain.
    unsafe { nat_rust_increment_method_cache_version() };
    read_outcome(status, payload).map(|_| ())
}
