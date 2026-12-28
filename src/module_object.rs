pub(crate) mod refinement;
use crate::object::Gc;
use crate::{
    array_storage::ArrayStorage,
    class_variables::ClassVariables,
    constant::Constants,
    iclass_object,
    instance_variables::{access_named_ivar, SymbolTable},
    lexical_scope,
    method::{MethodCache, MethodTable, TableMethod},
    nat_rust_append_symbol, nat_rust_run_block_with_args, nat_rust_visit_cell,
    object::singleton_class,
    read_outcome, read_value_outcome, write_value_outcome, ArrayObject, EvalScopeGuard, RubyResult, Status, Value,
};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::{
    ffi::{c_int, c_void},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

// Match the tags in the native MethodVisibility enum.
const PRIVATE_VISIBILITY: u32 = 0;
const PUBLIC_VISIBILITY: u32 = 2;

static METHOD_ADDED_HOOKS_ENABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn enable_method_added_hooks() {
    METHOD_ADDED_HOOKS_ENABLED.store(true, Ordering::Relaxed);
}

fn notify_method_added(env: crate::env::EnvRef, owner: Value, name: *mut c_void) -> RubyResult<()> {
    if !METHOD_ADDED_HOOKS_ENABLED.load(Ordering::Relaxed) {
        return Ok(());
    }
    let attached =
        if crate::object::type_of(owner) == crate::object::CLASS { crate::class_object::class_kind(owner).2 } else { ptr::null_mut() };
    let (receiver, hook) =
        if attached.is_null() { (owner, c"method_added") } else { (Value::from_bits(attached as u64), c"singleton_method_added") };
    crate::send_with_arguments(env, receiver, hook, &[Value::from_bits(name as u64)]).map(|_| ())
}

// Shared with module_object.hpp while native method definitions use these defaults.
#[repr(C)]
#[derive(Clone, Copy)]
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
    name: Option<Box<[u8]>>,
    cyclic_name: bool,
}

// The module's own name (not its full path); None when it has none.
pub(crate) fn local_module_name(module: *mut c_void) -> Option<Vec<u8>> {
    module_object(module)?.with_identity(|identity| identity.name.as_deref().map(<[u8]>::to_vec))
}

// The namespace a module was defined in, or null.
fn module_owner(module: *mut c_void) -> *mut c_void {
    module_object(module).map_or(ptr::null_mut(), |module| module.with_identity(|identity| identity.owner))
}

// Some requests a local name update and carries the namespace to use for a
// cyclic name, if any. Existing names normally survive later assignments.
pub(crate) fn assign_module_owner(module: *mut c_void, owner: *mut c_void, root: *mut c_void) -> Option<*mut c_void> {
    let target = module_object(module)?;
    let (current_owner, named, cyclic) = target.with_identity(|identity| (identity.owner, identity.name.is_some(), identity.cyclic_name));
    if !current_owner.is_null() {
        return (!named).then_some(ptr::null_mut());
    }
    let mut permanent = true;
    let mut current = owner;
    while !current.is_null() {
        if current == module {
            if named {
                return None;
            }
            target.with_identity(|identity| identity.cyclic_name = true);
            return Some(owner);
        }
        if current == root {
            break;
        }
        let Some(ancestor) = module_object(current) else { break };
        let (ancestor_named, ancestor_cyclic, next) =
            ancestor.with_identity(|identity| (identity.name.is_some(), identity.cyclic_name, identity.owner));
        permanent &= ancestor_named && !ancestor_cyclic;
        current = next;
    }
    if cyclic && !permanent {
        return None;
    }
    target.with_identity(|identity| {
        identity.owner = owner;
        identity.cyclic_name = false;
    });
    (!named || cyclic).then_some(ptr::null_mut())
}

/// A module's constant path, such as "A::B". For inspect, anonymous parts
/// read "#<Class:0x...>" or "#<Module:0x...>". None when `inspect` is false
/// and the module has no name or is a singleton class.
pub(crate) fn module_name(module: *mut c_void, inspect: bool) -> RubyResult<Option<Value>> {
    let _lock = crate::gc::GcLock::new();
    let Some(object) = module_object(module) else { return Ok(None) };
    if !inspect && (object.with_identity(|identity| identity.name.is_none()) || nat_rust_cvar_singleton_scope(module)) {
        return Ok(None);
    }
    let result = crate::string_object::string_from_slice(&[], crate::string_object::utf8_encoding())?;
    let root = crate::global_env::global_env().class(crate::object::BuiltinClass::Object);
    if let (true, Some(refined), Some(provider)) = (inspect, object.refined_target(), object.refinement_owner()) {
        let string = result.to_bits() as *mut c_void;
        crate::string_object::append_slice(string, b"#<refinement:")?;
        append_module_path(result, refined.as_void(), root)?;
        crate::string_object::append_slice(string, b"@")?;
        append_module_path(result, provider.as_void(), root)?;
        crate::string_object::append_slice(string, b">")?;
    } else {
        append_module_path(result, module, root)?;
    }
    Ok(Some(result))
}

fn append_module_path(result: Value, module: *mut c_void, object: *mut c_void) -> RubyResult<()> {
    let string = result.to_bits() as *mut c_void;
    let Some(target) = module_object(module) else { return Ok(()) };
    let (name, owner) = target.with_identity(|identity| (identity.name.as_deref().map(<[u8]>::to_vec), identity.owner));
    if let Some(name) = name {
        if !owner.is_null() && owner != object {
            append_module_path(result, owner, object)?;
            crate::string_object::append_slice(string, b"::")?;
        }
        return crate::string_object::append_slice(string, &name);
    }
    let value = Value::from_bits(module as u64);
    if crate::object::type_of(value) == crate::object::CLASS {
        crate::string_object::append_slice(string, b"#<Class:")?;
    } else {
        crate::string_object::append_slice(string, b"#<")?;
        append_module_path(result, crate::object::real_class(value).to_bits() as *mut c_void, object)?;
        crate::string_object::append_slice(string, b":")?;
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
    crate::string_object::append_slice(string, digits.get(start..).unwrap_or(&[]))?;
    crate::string_object::append_slice(string, b">")
}

pub(crate) fn nat_rust_module_inspect_string(module: Value) -> RubyResult<Value> {
    let outcome = module_name(module.to_bits() as *mut c_void, true).map(|name| name.unwrap_or(Value::NIL));
    outcome
}

pub(crate) fn nat_rust_module_name_string(module: Value) -> RubyResult<Value> {
    let outcome = module_name(module.to_bits() as *mut c_void, false).map(|name| name.unwrap_or(Value::NIL));
    outcome
}

pub(crate) struct ModuleAncestry {
    pub(crate) next: *mut c_void,
    origin: *mut c_void,
    // Strong references to every proxy that wraps this module in an includer.
    includers: ArrayStorage,
}

// Links `proxy` in after `after`, and records it as `receiver`'s prepend
// origin or as one of `wrapped`'s includers. Aborts for non-modules.
fn register_mixin_proxy(receiver: *mut c_void, after: *mut c_void, wrapped: *mut c_void, proxy: *mut c_void, origin: bool) {
    let (Some(receiver), Some(after), Some(wrapped)) = (module_object(receiver), module_object(after), module_object(wrapped)) else {
        crate::abort();
    };
    if origin {
        unsafe { (*receiver.ancestry()).origin = proxy };
    } else {
        unsafe { (*wrapped.ancestry()).includers.push(Value::from_bits(proxy as u64)) };
    }
    unsafe { (*after.ancestry()).next = proxy };
    crate::constant::invalidate_cache();
}

// The proxy that keeps `module`'s own methods after prepends, or null.
fn prepend_origin(module: *mut c_void) -> *mut c_void {
    module_object(module).map_or(ptr::null_mut(), |module| unsafe { (*module.ancestry()).origin })
}

// The `index`th proxy that wraps `module` in an includer.
fn includer_proxy(module: *mut c_void, index: usize) -> Option<Value> {
    module_object(module).and_then(|module| unsafe { (*module.ancestry()).includers.get(index) })
}

/// # Safety
///
/// The GC lock prevents changes to the ancestry while the collector visits it.
unsafe fn trace_ancestry(data: &ModuleAncestry, visitor: *mut c_void) {
    let visit = |child| unsafe { nat_rust_visit_cell(visitor, child) };
    visit(data.next);
    visit(data.origin);
    for &proxy in data.includers.as_slice() {
        visit(proxy.to_bits() as *mut c_void);
    }
}

/// What define_method was given as a body.
pub(crate) enum MethodBody {
    /// A Proc's block.
    Proc(Option<crate::block::BlockRef>),
    /// The method of a Method or UnboundMethod.
    Method(crate::method::MethodRef),
    Invalid,
}

// Keep these tags in sync with MethodBodyError in module_object.cpp.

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

fn splice_module_chain(receiver: *mut c_void, source: *mut c_void, mut insertion: *mut c_void, stop_at: *mut c_void) -> RubyResult<()> {
    let mut current = source;
    while !current.is_null() {
        let node = nat_rust_read_mixin_node(current);
        if current != source && !node.is_iclass && !node.owner.is_null() {
            break;
        }
        current = node.next;
        if node.owner.is_null() {
            continue;
        }

        let mut insertion_seen = false;
        let mut real_class_seen = false;
        let mut existing = nat_rust_read_mixin_node(receiver).next;
        while !existing.is_null() && existing != stop_at {
            insertion_seen |= existing == insertion;
            let candidate = nat_rust_read_mixin_node(existing);
            if candidate.is_iclass && candidate.owner == node.owner {
                break;
            }
            real_class_seen |= !candidate.is_iclass;
            existing = candidate.next;
        }

        if existing.is_null() || existing == stop_at {
            insertion = insert_mixin_node(receiver, insertion, node.owner, false)?;
        } else if insertion_seen && !real_class_seen {
            // Keep later insertions in source order after the existing proxy.
            insertion = existing;
        }
    }
    Ok(())
}

// Links a proxy for `wrapped` into `receiver`'s ancestors right after
// `after`; with `origin`, the proxy is `receiver`'s prepend origin.
fn insert_mixin_node(receiver: *mut c_void, after: *mut c_void, wrapped: *mut c_void, origin: bool) -> RubyResult<*mut c_void> {
    let next = ancestor_next(after);
    let includer = if origin { ptr::null_mut() } else { receiver };
    let iclass = crate::class_object::create_iclass(wrapped, next, includer)?;
    register_mixin_proxy(receiver, after, wrapped, iclass, origin);
    Ok(iclass)
}

pub(crate) fn nat_rust_splice_mixin(receiver: *mut c_void, source: *mut c_void, prepend: bool) -> RubyResult<Value> {
    let outcome = (|| {
        let mut origin = prepend_origin(receiver);
        if prepend && origin.is_null() {
            // The origin proxy keeps the receiver's own methods after prepends.
            origin = insert_mixin_node(receiver, receiver, receiver, true)?;
        }
        let insertion = if prepend || origin.is_null() { receiver } else { origin };
        let stop_at = if prepend { origin } else { ptr::null_mut() };
        splice_module_chain(receiver, source, insertion, stop_at)?;

        let mut index = 0usize;
        while let Some(proxy) = includer_proxy(receiver, index) {
            let proxy = proxy.to_bits() as *mut c_void;
            let includer = iclass_object::includer(proxy);
            if includer.is_null() {
                crate::abort();
            }

            // Late includes go after each proxy. Late prepends start at its predecessor.
            let mut insertion = proxy;
            if prepend {
                insertion = includer;
                loop {
                    if insertion.is_null() {
                        crate::abort();
                    }
                    let next = nat_rust_read_mixin_node(insertion).next;
                    if next == proxy {
                        break;
                    }
                    insertion = next;
                }
            }
            splice_module_chain(includer, source, insertion, ptr::null_mut())?;
            index = index.wrapping_add(1);
        }
        Ok(Value::NIL)
    })();
    outcome
}

pub(crate) fn nat_rust_apply_mixins(
    env: crate::env::EnvRef,
    target: Value,
    args: crate::rust_method::MethodArgs,
    count: usize,
    prepend: bool,
) -> RubyResult<Value> {
    let outcome = (|| {
        let mut index = 0usize;
        while index < count {
            let module = args.get(index);
            nat_rust_validate_mixin_argument(env, module)?;
            if ModuleRef::expect(module).refined_target().is_some() {
                let message: &[u8] = if prepend { b"Cannot prepend refinement" } else { b"Cannot include refinement" };
                return crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(message)]);
            }
            index = index.wrapping_add(1);
        }
        while index != 0 {
            index = index.wrapping_sub(1);
            let module = args.get(index);
            nat_rust_call_mixin_hook(env, module, target, prepend, false)?;
            nat_rust_call_mixin_hook(env, module, target, prepend, true)?;
        }
        Ok(target)
    })();
    outcome
}

fn update_named_method_visibility(env: crate::env::EnvRef, owner: Value, name: Value, visibility: u32) -> RubyResult<()> {
    let name = define_method_name(env, name)?;
    nat_rust_update_named_method_visibility(env, owner, name.to_bits() as *mut c_void, visibility).map(|_| ())
}

pub(crate) fn nat_rust_module_set_method_visibility(
    env: crate::env::EnvRef,
    receiver: Value,
    args: crate::rust_method::MethodArgs,
    count: usize,
    visibility: u32,
    class_method: bool,
) -> RubyResult<Value> {
    let outcome = (|| {
        if !class_method && count == 0 {
            set_definition_defaults(receiver, visibility, false);
            return Ok(Value::NIL);
        }

        let owner = if class_method { singleton_class(env, receiver)? } else { receiver };
        crate::module_object::check_module_mutable(env, owner)?;

        if count == 1 {
            let argument = args.get(0);
            if let Some(names) = Gc::<ArrayObject>::from_value(argument) {
                let mut index = 0usize;
                while let Some(name) = names.get(index) {
                    update_named_method_visibility(env, owner, name, visibility)?;
                    index = index.wrapping_add(1);
                }
            } else {
                update_named_method_visibility(env, owner, argument, visibility)?;
            }
            return Ok(if class_method { receiver } else { argument });
        }

        let mut index = 0usize;
        while index < count {
            let name = args.get(index);
            update_named_method_visibility(env, owner, name, visibility)?;
            index = index.wrapping_add(1);
        }
        if class_method {
            Ok(receiver)
        } else {
            args.with_native(|frame| frame.to_array(true))
        }
    })();
    outcome
}

fn mutate_method(env: crate::env::EnvRef, receiver: Value, name: Value, remove: bool) -> RubyResult<()> {
    let name = define_method_name(env, name)?;
    crate::module_object::check_module_mutable(env, receiver)?;
    nat_rust_mutate_method_under_lock(env, receiver, name.to_bits() as *mut c_void, remove, !remove).map(|_| ())
}

pub(crate) fn nat_rust_module_mutate_methods(
    env: crate::env::EnvRef,
    receiver: Value,
    args: crate::rust_method::MethodArgs,
    count: usize,
    remove: bool,
) -> RubyResult<Value> {
    let outcome = (|| {
        let mut index = 0usize;
        while index < count {
            let name = args.get(index);
            mutate_method(env, receiver, name, remove)?;
            index = index.wrapping_add(1);
        }
        Ok(receiver)
    })();
    outcome
}

pub(crate) fn nat_rust_module_undefine_method(env: crate::env::EnvRef, receiver: Value, name: Value) -> RubyResult<Value> {
    let outcome = mutate_method(env, receiver, name, false);
    outcome.map(|_| Value::NIL)
}

pub(crate) fn define_method_name(env: crate::env::EnvRef, name: Value) -> RubyResult<Value> {
    nat_rust_define_method_name(env, name)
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

pub(crate) fn nat_rust_define_attributes(
    env: crate::env::EnvRef,
    module: Value,
    args: crate::rust_method::MethodArgs,
    mut count: usize,
    mut operation: AttributeOperation,
) -> RubyResult<Value> {
    let outcome = (|| {
        let mut detail = 0;
        if matches!(operation, AttributeOperation::Attr) && count == 2 {
            let flag = args.get(1);
            if flag.is_boolean() {
                nat_rust_warn_attribute_boolean(env)?;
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
        let (_, result) = Gc::<ArrayObject>::create(capacity)?;
        let mut index = 0usize;
        while index < count {
            let argument = args.get(index);
            let name = nat_rust_attribute_name(env, argument)?.to_bits() as *mut c_void;
            for &writer in writers {
                let installed = install_attribute(env, module, name, writer)?;
                let status = nat_rust_append_symbol(result.to_bits() as *mut c_void, installed, &mut detail);
                read_outcome(status, detail)?;
            }
            index = index.wrapping_add(1);
        }
        Ok(result)
    })();
    outcome
}

// The body of an attr reader or writer; the closure holds the ivar name.
fn run_attribute(env: crate::env::EnvRef, receiver: Value, args: crate::rust_method::MethodArgs, writer: bool) -> RubyResult<Value> {
    let name = crate::block::closure_value(env, 0).to_bits() as *mut c_void;
    let write = writer.then(|| args.get(0));
    let outcome = access_named_ivar(env, receiver, name, write);
    outcome
}

/// # Safety
///
/// `env` is the frame of a method made by `install_attribute`, so its
/// closure's local 0 holds the ivar name. `args` points to a live native
/// argument frame.
unsafe extern "C" fn run_attribute_reader(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    _block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    unsafe { crate::write_value_outcome(run_attribute(env, receiver, crate::rust_method::MethodArgs::from_frame(args), false), payload) }
}

/// # Safety
///
/// `env` is the frame of a method made by `install_attribute`, so its
/// closure's local 0 holds the ivar name. `args` points to a live native
/// argument frame.
unsafe extern "C" fn run_attribute_writer(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    _block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    unsafe { crate::write_value_outcome(run_attribute(env, receiver, crate::rust_method::MethodArgs::from_frame(args), true), payload) }
}

// Defines the reader `name` (or with `writer`, `name=`) for `@name`, and
// returns the method's name.
fn install_attribute(env: crate::env::EnvRef, module: Value, name: *mut c_void, writer: bool) -> RubyResult<*mut c_void> {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let to_symbol = |parts: &[Part]| -> RubyResult<Value> {
        let text = crate::errors::message(env, parts)?;
        crate::send_with_arguments(env, text, c"to_sym", &[])
    };
    let method_name = if writer { to_symbol(&[Part::Display(symbol), Part::Text(b"=")])? } else { symbol };
    let ivar = to_symbol(&[Part::Text(b"@"), Part::Display(symbol)])?;
    let closure = crate::block::closure_env(&[ivar]);
    let (body, arity): (crate::method::CheckedMethodFn, c_int) = if writer { (run_attribute_writer, 1) } else { (run_attribute_reader, 0) };
    let block = unsafe { crate::block::checked_block(module, closure, body, arity, ptr::null()) };
    let name = define_block_body(env, module, method_name.to_bits() as *mut c_void, block, None)?;
    Ok(name.to_bits() as *mut c_void)
}

pub(crate) fn define_copied_method(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    method: crate::method::MethodRef,
) -> RubyResult<Value> {
    let mut is_class = false;
    let mut is_singleton = false;
    let owner = crate::method::nat_rust_method_body_owner(method, &mut is_class, &mut is_singleton);
    let module = receiver.to_bits() as *mut c_void;
    if is_class && owner != module {
        if !method_body_inherits(module, owner) {
            let error = if is_singleton { MethodBodyError::SingletonOwner } else { MethodBodyError::ClassOwner };
            return method_body_error(env, Value::NIL, owner, error);
        }
    }
    define_copied_method_body(env, receiver, name, method)
}

pub(crate) fn nat_rust_module_define_method(
    env: crate::env::EnvRef,
    receiver: Value,
    name: Value,
    source: Value,
    has_source: bool,
    block: Option<crate::block::BlockRef>,
) -> RubyResult<Value> {
    let outcome = (|| {
        let name = define_method_name(env, name)?.to_bits() as *mut c_void;
        let mut body = block;
        let error = if has_source {
            match nat_rust_read_method_body(source) {
                MethodBody::Proc(proc_block) => {
                    body = proc_block;
                    None
                }
                MethodBody::Method(method) => {
                    return define_copied_method(env, receiver, name, method);
                }
                MethodBody::Invalid => Some(MethodBodyError::Invalid),
            }
        } else if block.is_none() {
            Some(MethodBodyError::Missing)
        } else {
            None
        };

        if let Some(error) = error {
            return method_body_error(env, source, ptr::null_mut(), error);
        }
        let Some(body) = body else { return method_body_error(env, source, ptr::null_mut(), MethodBodyError::Missing) };
        define_block_body(env, receiver, name, body, None)
    })();
    outcome
}

fn insert_method_body(owner: Value, name: *mut c_void, method: crate::method::MethodRef, visibility: u32) {
    let lock = crate::gc::GcLock::new();
    ModuleRef::expect(owner).set_method(&lock, crate::symbol_object::SymbolRef::expect_ptr(name), Some(method), visibility);
    nat_rust_increment_method_cache_version();
}

fn copy_method_body(owner: Value, name: *mut c_void, method: crate::method::MethodRef) -> crate::method::MethodRef {
    crate::method::method_from_other(crate::symbol_object::SymbolRef::expect_ptr(name), ModuleRef::expect(owner), method)
}

fn export_method_body(
    env: crate::env::EnvRef,
    owner: Value,
    name: *mut c_void,
    method: crate::method::MethodRef,
    check_frozen: bool,
) -> RubyResult<Value> {
    let singleton = singleton_class(env, owner)?;
    if check_frozen {
        nat_rust_check_module_function_singleton(env, owner, singleton)?;
    }
    let copy = copy_method_body(singleton, name, method);
    insert_method_body(singleton, name, copy, PUBLIC_VISIBILITY);
    Ok(singleton)
}

pub(crate) fn make_method_alias(env: crate::env::EnvRef, owner: Value, new_name: *mut c_void, old_name: *mut c_void) -> RubyResult<Value> {
    let (method, visibility) = read_aliased_method(env, owner, old_name)?;
    let copy = copy_method_body(owner, new_name, method);
    crate::method::nat_rust_mark_method_alias(copy);
    insert_method_body(owner, new_name, copy, visibility);
    notify_method_added(env, owner, new_name)?;
    Ok(Value::from_bits(new_name as u64))
}

pub(crate) fn nat_rust_make_method_alias(
    env: crate::env::EnvRef,
    owner: Value,
    new_name: *mut c_void,
    old_name: *mut c_void,
) -> RubyResult<Value> {
    let outcome = make_method_alias(env, owner, new_name, old_name);
    outcome
}

pub(crate) fn nat_rust_install_method_body(
    env: crate::env::EnvRef,
    owner: Value,
    name: *mut c_void,
    method: crate::method::MethodRef,
    visibility: u32,
    initializer: bool,
    module_function: bool,
) -> RubyResult<Value> {
    let visibility = if initializer { PRIVATE_VISIBILITY } else { visibility };
    let outcome = (|| {
        insert_method_body(owner, name, method, visibility);
        notify_method_added(env, owner, name)?;
        if module_function {
            let singleton = export_method_body(env, owner, name, method, false)?;
            notify_method_added(env, singleton, name)?;
        }
        Ok(Value::NIL)
    })();
    outcome
}

fn apply_module_function_names(
    env: crate::env::EnvRef,
    owner: Value,
    args: crate::rust_method::MethodArgs,
    count: usize,
    copy: bool,
) -> RubyResult<()> {
    let mut index = 0usize;
    while index < count {
        let argument = args.get(index);
        let name = define_method_name(env, argument)?;
        apply_module_function_under_lock(env, owner, name.to_bits() as *mut c_void, copy)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

pub(crate) fn nat_rust_module_function(
    env: crate::env::EnvRef,
    owner: Value,
    args: crate::rust_method::MethodArgs,
    count: usize,
) -> RubyResult<Value> {
    let outcome = (|| {
        nat_rust_check_module_function_receiver(env, owner, count != 0)?;
        if count == 0 {
            set_definition_defaults(owner, PRIVATE_VISIBILITY, true);
            return Ok(Value::NIL);
        }

        // Ruby changes all instance visibilities before copying any method.
        // Each pass coerces names independently because conversion can run Ruby code.
        apply_module_function_names(env, owner, args, count, false)?;
        apply_module_function_names(env, owner, args, count, true)?;
        if count == 1 {
            Ok(args.get(0))
        } else {
            args.with_native(|frame| frame.to_array(true))
        }
    })();
    outcome
}

pub(crate) fn nat_rust_module_evaluate(
    env: crate::env::EnvRef,
    receiver: Value,
    args: Option<&crate::args::NativeArgs>,
    block: crate::Block<'_>,
    payload: &mut u64,
) -> Status {
    let eval = args.is_none();
    if block.is_null() {
        let message: &[u8] = if eval { b"Natalie only supports module_eval with a block" } else { b"no block given" };
        let class = if eval { c"ArgumentError" } else { c"LocalJumpError" };
        let outcome = crate::errors::raise(env, class, &[crate::errors::Part::Text(message)]);
        return write_value_outcome(outcome, payload);
    }

    with_module_eval_scope(receiver, || {
        let outcome = match args {
            None => block.run_with_receiver(&[receiver], Some(receiver)),
            Some(args) => {
                let mut result = 0;
                let status = nat_rust_run_block_with_args(env, receiver, args, block.cell(), &mut result);
                read_value_outcome(status, result)
            }
        };
        write_value_outcome(outcome, payload)
    })
}

fn with_module_eval_scope<T>(receiver: Value, run: impl FnOnce() -> T) -> T {
    let slot = crate::fiber_object::module_eval_slot();
    let previous = unsafe { slot.read() };
    let mut scope = ModuleEvalScope {
        previous,
        receiver: receiver.to_bits() as *mut c_void,
        defaults: ModuleEvalDefaults { visibility: PUBLIC_VISIBILITY as c_int, module_function: false },
    };
    let _guard = EvalScopeGuard { slot, previous };
    // The frame stays at this address until the guard unlinks it, including
    // while a Ruby call suspends the current fiber.
    unsafe { slot.write(&raw mut scope) };
    let instance = crate::fiber_object::instance_eval_slot();
    let previous = unsafe { instance.replace(core::ptr::null_mut()) };
    let _instance_guard = EvalScopeGuard { slot: instance, previous };
    run()
}

pub(crate) fn initialize(receiver: Value, block: crate::Block<'_>) -> RubyResult<Value> {
    if !block.is_null() {
        block.run_with_receiver(&[receiver], Some(receiver))?;
    }
    Ok(receiver)
}

pub(crate) fn nat_rust_module_initialize(
    env: crate::env::EnvRef,
    receiver: Value,
    block: Option<crate::block::BlockRef>,
) -> RubyResult<Value> {
    let outcome = initialize(receiver, unsafe { crate::Block::new(env, block) });
    outcome
}

/// The modules whose tables `module`'s ancestry reaches, in lookup order:
/// each non-hollow ancestor's owner (an IClass's wrapped module).
fn ancestor_owners(module: ModuleRef) -> Vec<ModuleRef> {
    let mut owners = Vec::new();
    let mut current = Some(module);
    while let Some(node) = current {
        if !node.is_origin_hollow() {
            owners.push(node.constant_owner());
        }
        current = node.next_ancestor();
    }
    owners
}

/// Whether `sought` is among the owners in `module`'s ancestry, `module`
/// included.
pub(crate) fn ancestors_include(mut module: Option<ModuleRef>, sought: ModuleRef) -> bool {
    while let Some(node) = module {
        if !node.is_origin_hollow() && node.constant_owner() == sought {
            return true;
        }
        module = node.next_ancestor();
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

pub(crate) fn compare_ancestors(module: ModuleRef, other: ModuleRef) -> AncestorRelation {
    if module == other {
        return AncestorRelation::Same;
    }
    if ancestors_include(module.next_ancestor(), other) {
        return AncestorRelation::Descendant;
    }
    if ancestors_include(other.next_ancestor(), module) {
        return AncestorRelation::Ancestor;
    }
    AncestorRelation::Unrelated
}

/// The class variable `name` in `module` or its ancestors, and the module
/// that defines it. Hollow origins are skipped. The caller holds the lookup
/// lock.
pub(crate) fn find_class_variable(
    lock: &crate::gc::GcLock,
    mut module: Option<ModuleRef>,
    name: crate::symbol_object::SymbolRef,
) -> Option<(ModuleRef, Value)> {
    while let Some(current) = module {
        if !current.is_origin_hollow() {
            if let Some(found) = current.class_variable(lock, name) {
                return Some((current, found));
            }
        }
        module = current.next_ancestor();
    }
    None
}

fn write_class_variable(
    env: crate::env::EnvRef,
    target: ModuleRef,
    name: crate::symbol_object::SymbolRef,
    value: Value,
) -> RubyResult<Value> {
    crate::module_object::check_module_mutable(env, target.constant_owner().value())?;
    target.set_class_variable(&crate::gc::GcLock::new(), name, value);
    Ok(value)
}

pub(crate) fn nat_rust_lexical_cvar(
    env: crate::env::EnvRef,
    mut scope: Option<crate::lexical_scope::ScopeRef>,
    name: *mut c_void,
    value: Value,
    operation: LexicalClassVariableOperation,
) -> RubyResult<Value> {
    let outcome = (|| {
        let module = loop {
            let Some(current) = scope else { return raise_top_level_cvar(env) };
            let (parent, module) = lexical_scope::links(current);
            if !module.is_null() && !nat_rust_cvar_singleton_scope(module) {
                break module;
            }
            scope = parent;
        };
        let symbol = crate::symbol_object::SymbolRef::expect_ptr(name);
        let found = find_class_variable(&crate::gc::GcLock::new(), Some(ModuleRef::expect_ptr(module)), symbol);
        match (operation, found) {
            (LexicalClassVariableOperation::Write, found) => {
                let target = found.map_or(ModuleRef::expect_ptr(module), |(owner, _)| owner);
                write_class_variable(env, target, symbol, value)
            }
            (LexicalClassVariableOperation::Read, None) => class_variable_error(env, Value::from_bits(module as u64), name, false, false),
            (_, found) => Ok(found.map_or(Value::NIL, |(_, value)| value)),
        }
    })();
    outcome
}

pub(crate) fn nat_rust_reflect_class_variable(
    env: crate::env::EnvRef,
    receiver: Value,
    name: Value,
    value: Value,
    operation: ClassVariableOperation,
) -> RubyResult<Value> {
    let outcome = (|| {
        let name = nat_rust_class_variable_name(env, name)? as *mut c_void;
        nat_rust_reflect_cvar_locked(env, receiver, name, value, operation)
    })();
    outcome
}

pub(crate) fn nat_rust_apply_reflected_cvar(
    env: crate::env::EnvRef,
    receiver: Value,
    scope: *mut c_void,
    name: *mut c_void,
    value: Value,
    operation: ClassVariableOperation,
) -> RubyResult<Value> {
    let outcome = (|| {
        let module = ModuleRef::expect(receiver);
        let symbol = crate::symbol_object::SymbolRef::expect_ptr(name);
        if matches!(operation, ClassVariableOperation::Remove) {
            crate::module_object::check_module_mutable(env, receiver)?;
            if let Some(removed) = module.remove_class_variable(&crate::gc::GcLock::new(), symbol) {
                return Ok(removed);
            }
        }

        let scope = module_object(scope);
        let found = {
            let lock = crate::gc::GcLock::new();
            match module.class_variable(&lock, symbol) {
                Some(local) if scope != Some(module) => Some((module, local)),
                _ => find_class_variable(&lock, scope, symbol),
            }
        };

        match (operation, found) {
            (ClassVariableOperation::Defined, found) => Ok(Value::from_bool(found.is_some())),
            (ClassVariableOperation::Get, Some((_, value))) => Ok(value),
            (ClassVariableOperation::Set, found) => {
                let target = found.map_or(module, |(owner, _)| owner);
                write_class_variable(env, target, symbol, value)
            }
            (operation, found) => {
                class_variable_error(env, receiver, name, matches!(operation, ClassVariableOperation::Remove), found.is_some())
            }
        }
    })();
    outcome
}

/// Appends the class variable names of `receiver` (and with `inherit`, of
/// `scope` and its ancestors) to `result`, each once.
fn collect_class_variable_names(lock: &crate::gc::GcLock, receiver: ModuleRef, scope: Option<ModuleRef>, inherit: bool, result: Value) {
    let mut seen = inherit.then(|| SymbolTable::new(16));
    let mut push = |module: ModuleRef| {
        let names = module.with_class_variables(lock, |table| table.map_or(Vec::new(), |table| table.names()));
        for name in names {
            if seen.as_mut().is_none_or(|seen| seen.insert(name, ()).1) {
                crate::array_object::collect_array_element(result, Value::from_bits(name as u64));
            }
        }
    };
    push(receiver);
    if !inherit {
        return;
    }
    let mut module = if scope == Some(receiver) { receiver.next_ancestor() } else { scope };
    while let Some(current) = module {
        if !current.is_origin_hollow() {
            push(current);
        }
        module = current.next_ancestor();
    }
}

/// The method `name` resolves to from `start`'s ancestors, or with an
/// anchor, the next definition after the anchor method (found by
/// `anchor`'s name). Plain lookups use and fill `start`'s cache, which the
/// GC lock (`_lock`) guards.
pub(crate) fn lookup_method(
    lock: &crate::gc::GcLock,
    start: ModuleRef,
    name: crate::symbol_object::SymbolRef,
    anchor: Option<(crate::symbol_object::SymbolRef, crate::method::MethodRef)>,
    anchor_found: &mut bool,
) -> Option<TableMethod> {
    let version = crate::global_env::global_env().method_cache_version();
    if anchor.is_none() {
        if let Some(cached) = start.cached_method(lock, version, name) {
            return Some(cached);
        }
    }
    let anchor_method = anchor.map(|(_, method)| method);
    let mut past_anchor = anchor.is_none() || *anchor_found;
    let mut module = Some(start);
    while let Some(current) = module {
        let lookup_name = match anchor {
            Some((anchor_name, _)) if !past_anchor => anchor_name,
            _ => name,
        };
        if !current.is_origin_hollow() {
            if let Some(entry) = current.method_entry(lock, lookup_name) {
                let method = entry.method;
                if !past_anchor && method == anchor_method {
                    *anchor_found = true;
                    past_anchor = true;
                } else if past_anchor && (method.is_none() || method != anchor_method) {
                    // Stop at undef. Skip visibility shims that repeat the anchor.
                    if anchor.is_none() {
                        start.cache_method(lock, version, name, entry);
                    }
                    return Some(entry);
                }
            }
        }
        module = current.next_ancestor();
    }
    None
}

fn module_outcome(call: impl FnOnce(&mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    read_value_outcome(status, detail)
}

fn class_variable_method(
    env: crate::env::EnvRef,
    module: Value,
    args: &crate::rust_method::MethodArgs,
    operation: ClassVariableOperation,
) -> RubyResult<Value> {
    let value = if args.len() > 1 { args.get(1) } else { Value::NIL };
    nat_rust_reflect_class_variable(env, module, args.get(0), value, operation)
}

fn visibility_method(
    env: crate::env::EnvRef,
    module: Value,
    args: &crate::rust_method::MethodArgs,
    visibility: u32,
    class_method: bool,
) -> RubyResult<Value> {
    nat_rust_module_set_method_visibility(env, module, *args, args.len(), visibility, class_method)
}

fn constant_mutation(
    env: crate::env::EnvRef,
    module: Value,
    args: &crate::rust_method::MethodArgs,
    mutation: crate::constant::ConstantMutation,
) -> RubyResult<Value> {
    crate::constant::nat_rust_mutate_constants(env, module, *args, args.len(), mutation)
}

// MethodVisibility in native code: private, protected, public.
const PRIVATE: u32 = 0;
const PROTECTED: u32 = 1;
const PUBLIC: u32 = 2;

crate::rust_method::rust_method!(nat_rust_module_cvar_defined_p, |env, m, args, _, _| class_variable_method(
    env,
    m,
    &args,
    ClassVariableOperation::Defined
));
crate::rust_method::rust_method!(nat_rust_module_cvar_get, |env, m, args, _, _| class_variable_method(
    env,
    m,
    &args,
    ClassVariableOperation::Get
));
crate::rust_method::rust_method!(nat_rust_module_cvar_set, |env, m, args, _, _| class_variable_method(
    env,
    m,
    &args,
    ClassVariableOperation::Set
));
crate::rust_method::rust_method!(nat_rust_module_remove_cvar, |env, m, args, _, _| class_variable_method(
    env,
    m,
    &args,
    ClassVariableOperation::Remove
));
crate::rust_method::rust_method!(nat_rust_module_private, |env, m, args, _, _| visibility_method(env, m, &args, PRIVATE, false));
crate::rust_method::rust_method!(nat_rust_module_protected, |env, m, args, _, _| visibility_method(env, m, &args, PROTECTED, false));
crate::rust_method::rust_method!(nat_rust_module_public, |env, m, args, _, _| visibility_method(env, m, &args, PUBLIC, false));
crate::rust_method::rust_method!(nat_rust_module_private_class_method, |env, m, args, _, _| visibility_method(
    env, m, &args, PRIVATE, true
));
crate::rust_method::rust_method!(nat_rust_module_public_class_method, |env, m, args, _, _| visibility_method(env, m, &args, PUBLIC, true));
crate::rust_method::rust_method!(nat_rust_module_deprecate_constant, |env, m, args, _, _| constant_mutation(
    env,
    m,
    &args,
    crate::constant::ConstantMutation::Deprecate
));
crate::rust_method::rust_method!(nat_rust_module_private_constant, |env, m, args, _, _| constant_mutation(
    env,
    m,
    &args,
    crate::constant::ConstantMutation::Private
));
crate::rust_method::rust_method!(nat_rust_module_public_constant, |env, m, args, _, _| constant_mutation(
    env,
    m,
    &args,
    crate::constant::ConstantMutation::Public
));
crate::rust_method::rust_method!(nat_rust_module_remove_const, |env, m, args, _, _| constant_mutation(
    env,
    m,
    &args,
    crate::constant::ConstantMutation::Remove
));
crate::rust_method::rust_method!(nat_rust_module_remove_method, |env, m, args, _, _| {
    nat_rust_module_mutate_methods(env, m, args, args.len(), true)
});
crate::rust_method::rust_method!(nat_rust_module_undef_method, |env, m, args, _, _| {
    nat_rust_module_mutate_methods(env, m, args, args.len(), false)
});

fn mixin_method(env: crate::env::EnvRef, module: Value, args: &crate::rust_method::MethodArgs, prepend: bool) -> RubyResult<Value> {
    if ModuleRef::expect(module).refined_target().is_some() {
        let message: &[u8] = if prepend { b"Refinement#prepend has been removed" } else { b"Refinement#include has been removed" };
        return crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(message)]);
    }
    nat_rust_apply_mixins(env, module, *args, args.len(), prepend)
}

fn attribute_method(
    env: crate::env::EnvRef,
    module: Value,
    args: &crate::rust_method::MethodArgs,
    operation: AttributeOperation,
) -> RubyResult<Value> {
    nat_rust_define_attributes(env, module, *args, args.len(), operation)
}

crate::rust_method::rust_method!(nat_rust_module_include, |env, m, args, _, _| mixin_method(env, m, &args, false));
crate::rust_method::rust_method!(nat_rust_module_prepend, |env, m, args, _, _| mixin_method(env, m, &args, true));
crate::rust_method::rust_method!(nat_rust_module_attr, |env, m, args, _, _| attribute_method(env, m, &args, AttributeOperation::Attr));
crate::rust_method::rust_method!(nat_rust_module_attr_reader, |env, m, args, _, _| attribute_method(
    env,
    m,
    &args,
    AttributeOperation::Reader
));
crate::rust_method::rust_method!(nat_rust_module_attr_writer, |env, m, args, _, _| attribute_method(
    env,
    m,
    &args,
    AttributeOperation::Writer
));
crate::rust_method::rust_method!(nat_rust_module_attr_accessor, |env, m, args, _, _| attribute_method(
    env,
    m,
    &args,
    AttributeOperation::Accessor
));
crate::rust_method::rust_method!(nat_rust_module_module_function, |env, m, args, _, _| {
    nat_rust_module_function(env, m, args, args.len())
});
crate::rust_method::rust_method!(nat_rust_module_autoload_p, |env, m, args, _, _| {
    let inherit = args.len() < 2 || args.get(1).is_truthy();
    crate::constant::nat_rust_query_autoload(env, m, args.get(0), inherit)
});
crate::rust_method::rust_method!(nat_rust_module_const_set, |env, m, args, _, _| {
    crate::constant::nat_rust_assign_reflected_constant(env, m, args.get(0), args.get(1))
});

pub(crate) fn is_module(value: Value) -> bool {
    matches!(crate::object::type_of(value), crate::object::MODULE | crate::object::CLASS)
}

fn module_pointer(module: Value) -> *mut c_void {
    module.to_bits() as *mut c_void
}

fn ancestry_method(env: crate::env::EnvRef, module: Value, other: Value, reverse: bool, allow_equal: bool) -> RubyResult<Value> {
    if !is_module(other) {
        return crate::integer_methods::integer_error(env, c"TypeError", c"compared with non class/module");
    }
    let _lock = crate::gc::GcLock::new();
    let (left, right) = if reverse { (other, module) } else { (module, other) };
    let relation = compare_ancestors(ModuleRef::expect_ptr(module_pointer(left)), ModuleRef::expect_ptr(module_pointer(right)));
    Ok(match relation {
        AncestorRelation::Unrelated => Value::NIL,
        AncestorRelation::Descendant => Value::from_bool(true),
        AncestorRelation::Same => Value::from_bool(allow_equal),
        AncestorRelation::Ancestor => Value::from_bool(false),
    })
}

fn collect_ancestor_modules(module: Value, included_only: bool) -> RubyResult<Value> {
    let receiver = ModuleRef::expect_ptr(module_pointer(module));
    let owners = {
        let _lock = crate::gc::GcLock::new();
        ancestor_owners(receiver)
    };
    let (handle, result) = Gc::<ArrayObject>::create(owners.len())?;
    for owner in owners {
        if receiver.refined_target() == Some(owner) {
            break;
        }
        if included_only && (owner == receiver || !nat_rust_is_module_owner(owner.as_void())) {
            continue;
        }
        handle.push(owner.value());
    }
    Ok(result)
}

crate::rust_method::rust_method!(nat_rust_module_lt, |env, m, args, _, _| ancestry_method(env, m, args.get(0), false, false));
crate::rust_method::rust_method!(nat_rust_module_lte, |env, m, args, _, _| ancestry_method(env, m, args.get(0), false, true));
crate::rust_method::rust_method!(nat_rust_module_gt, |env, m, args, _, _| ancestry_method(env, m, args.get(0), true, false));
crate::rust_method::rust_method!(nat_rust_module_gte, |env, m, args, _, _| ancestry_method(env, m, args.get(0), true, true));
crate::rust_method::rust_method!(nat_rust_module_cmp, |_, m, args, _, _| {
    let other = args.get(0);
    if !is_module(other) {
        return Ok(Value::NIL);
    }
    let _lock = crate::gc::GcLock::new();
    Ok(match compare_ancestors(ModuleRef::expect_ptr(module_pointer(m)), ModuleRef::expect_ptr(module_pointer(other))) {
        AncestorRelation::Unrelated => Value::NIL,
        relation => Value::from_fixnum(relation as i64),
    })
});
crate::rust_method::rust_method!(nat_rust_module_case_equal, |_, m, args, _, _| {
    Ok(Value::from_bool(crate::object::value_is_a(args.get(0), m)))
});
crate::rust_method::rust_method!(nat_rust_module_ancestors, |_, m, _, _, _| collect_ancestor_modules(m, false));
crate::rust_method::rust_method!(nat_rust_module_included_modules, |_, m, _, _, _| collect_ancestor_modules(m, true));
crate::rust_method::rust_method!(nat_rust_module_include_p, |env, m, args, _, _| {
    let sought = args.get(0);
    if crate::object::type_of(sought) != crate::object::MODULE {
        let message = crate::format_start(c"wrong argument type ")?;
        let class = crate::send_with_arguments(env, sought, c"class", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[])?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected Module)")?])?;
        let error = crate::top_level_constant(env, c"TypeError")?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
        return crate::env::raise_exception(env, exception);
    }
    let _lock = crate::gc::GcLock::new();
    let next = ModuleRef::expect_ptr(module_pointer(m)).next_ancestor();
    Ok(Value::from_bool(sought.to_bits() != m.to_bits() && ancestors_include(next, ModuleRef::expect_ptr(module_pointer(sought)))))
});

crate::rust_method::rust_method!(nat_rust_module_name, |_, m, _, _, _| { nat_rust_module_name_string(m) });
crate::rust_method::rust_method!(nat_rust_module_to_s, |_, m, _, _, _| { nat_rust_module_inspect_string(m) });
crate::rust_method::rust_method!(nat_rust_noop_hook, |_, _, _, _, _| Ok(Value::NIL));

crate::rust_method::rust_method!(nat_rust_module_initialize_method, |env, m, _, _, block| {
    nat_rust_module_initialize(env, m, block.cell())
});
crate::rust_method::rust_method!(nat_rust_module_define_method_method, |env, m, args, _, block| {
    let has_source = args.len() == 2;
    let source = if has_source { args.get(1) } else { Value::NIL };
    nat_rust_module_define_method(env, m, args.get(0), source, has_source, block.cell())
});
crate::rust_method::rust_method!(nat_rust_module_eval_method, |env, m, args, _, block| {
    if block.is_null() {
        if !(1..=3).contains(&args.len()) {
            return crate::object::argument_count_error(env, args.len(), c"1..3");
        }
        return with_module_eval_scope(m, || crate::env::eval_string(env, m, m, args));
    }
    if args.len() != 0 {
        return crate::object::argument_count_error(env, args.len(), c"0");
    }
    module_outcome(|p| nat_rust_module_evaluate(env, m, None, block, p))
});
crate::rust_method::rust_method!(nat_rust_module_exec_method, |env, m, args, _, block| {
    module_outcome(|p| nat_rust_module_evaluate(env, m, args.native(), block, p))
});
crate::rust_method::rust_method!(nat_rust_main_define_method, |env, main, args, _, block| {
    let has_source = args.len() == 2;
    let source = if has_source { args.get(1) } else { Value::NIL };
    let class = crate::object::real_class(main);
    nat_rust_module_define_method(env, class, args.get(0), source, has_source, block.cell())
});
crate::rust_method::rust_method!(nat_rust_main_to_s, |_, _, _, _, _| crate::format_start(c"main"));

fn mark_ruby2_keywords(env: crate::env::EnvRef, owner: Value, args: crate::rust_method::MethodArgs) -> RubyResult<Value> {
    use crate::errors::Part;
    crate::assert_not_frozen_for(env, owner, owner)?;
    let module = module_pointer(owner);
    for index in 0..args.len() {
        let symbol = symbol_argument(env, args.get(index))?;
        let name = symbol.to_bits() as *mut c_void;
        let found = {
            let _lock = crate::gc::GcLock::new();
            let origin = prepend_origin(module);
            find_method(if origin.is_null() { module } else { origin }, name).or_else(|| {
                if nat_rust_is_module_owner(module) {
                    find_method(crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object), name)
                } else {
                    None
                }
            })
        };
        let Some((Some(method), _)) = found else {
            return undefined_method_error(env, module, name);
        };
        let outcome = if crate::method::method_owner(method) == module {
            crate::method::mark_ruby2_keywords(method)
        } else {
            Err(b"can only set in method defining module".as_slice())
        };
        if let Err(reason) = outcome {
            crate::errors::warn(
                env,
                &[
                    Part::Text(b"Skipping set of ruby2_keywords flag for "),
                    crate::symbol_object::name_part(symbol),
                    Part::Text(b" ("),
                    Part::Text(reason),
                    Part::Text(b")"),
                ],
            )?;
        }
    }
    Ok(Value::NIL)
}

crate::rust_method::rust_method!(nat_rust_module_ruby2_keywords, |env, owner, args, _, _| mark_ruby2_keywords(env, owner, args));
crate::rust_method::rust_method!(nat_rust_main_ruby2_keywords, |env, main, args, _, _| {
    mark_ruby2_keywords(env, crate::object::real_class(main), args)
});

pub(crate) const REFLECT_PRIVATE: u8 = 1;
pub(crate) const REFLECT_PROTECTED: u8 = 2;
pub(crate) const REFLECT_PUBLIC: u8 = 4;

fn include_inherited(inherit: Option<Value>) -> bool {
    inherit.map_or(true, |value| value.is_truthy())
}

pub(crate) fn collect_names(_env: crate::env::EnvRef, module: Value, include_super: bool, mask: u8) -> RubyResult<Value> {
    let receiver = ModuleRef::expect_ptr(module_pointer(module));
    let names = {
        let lock = crate::gc::GcLock::new();
        let mut seen = SymbolTable::new(16);
        let mut names = Vec::new();
        let mut current = Some(receiver);
        while let Some(node) = current {
            // A prepended receiver still owns the table of locally listed names.
            if node == receiver || !node.is_origin_hollow() {
                node.with_methods(&lock, |table| {
                    for entry in table.into_iter().flat_map(|table| table.entries()) {
                        if seen.insert(entry.name, ()).1 {
                            names.push(entry.name);
                        }
                    }
                });
            }
            if !include_super {
                break;
            }
            current = node.next_ancestor();
        }
        names
    };
    let (handle, result) = Gc::<ArrayObject>::create(0)?;
    for name in names {
        let bit = match find_method(receiver.as_void(), name) {
            Some((Some(_), 0)) => REFLECT_PRIVATE,
            Some((Some(_), 1)) => REFLECT_PROTECTED,
            Some((Some(_), _)) => REFLECT_PUBLIC,
            _ => 0,
        };
        if mask & bit != 0 {
            handle.push(Value::from_bits(name as u64));
        }
    }
    Ok(result)
}

fn optional(args: &crate::rust_method::MethodArgs) -> Option<Value> {
    if args.len() > 0 {
        Some(args.get(0))
    } else {
        None
    }
}

crate::rust_method::rust_method!(nat_rust_module_instance_methods, |env, m, args, _, _| {
    collect_names(env, m, include_inherited(optional(&args)), REFLECT_PUBLIC | REFLECT_PROTECTED)
});
crate::rust_method::rust_method!(nat_rust_module_private_instance_methods, |env, m, args, _, _| {
    collect_names(env, m, include_inherited(optional(&args)), REFLECT_PRIVATE)
});
crate::rust_method::rust_method!(nat_rust_module_protected_instance_methods, |env, m, args, _, _| {
    collect_names(env, m, include_inherited(optional(&args)), REFLECT_PROTECTED)
});
crate::rust_method::rust_method!(nat_rust_module_public_instance_methods, |env, m, args, _, _| {
    collect_names(env, m, include_inherited(optional(&args)), REFLECT_PUBLIC)
});
crate::rust_method::rust_method!(nat_rust_module_constants, |env, m, args, _, _| {
    let object = module_object(module_pointer(crate::top_level_constant(env, c"Object")?));
    let receiver = ModuleRef::expect_ptr(module_pointer(m));
    let inherit = include_inherited(optional(&args));
    let names = {
        let lock = crate::gc::GcLock::new();
        let mut names = Vec::new();
        let mut current = Some(receiver);
        while let Some(node) = current {
            if Some(node) == object && node != receiver {
                break;
            }
            if node == receiver || !node.is_origin_hollow() {
                node.with_constants(&lock, |table| names.extend(crate::constant::public_constant_names(&lock, table.as_deref())));
            }
            if !inherit {
                break;
            }
            current = node.next_ancestor();
        }
        names
    };
    let (handle, result) = Gc::<ArrayObject>::create(names.len())?;
    for name in names {
        handle.push(Value::from_bits(name as u64));
    }
    Ok(result)
});

/// `value` as a Symbol argument, like `symbol_argument`.
pub(crate) fn symbol_ref_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<crate::symbol_object::SymbolRef> {
    symbol_argument(env, value).map(crate::symbol_object::SymbolRef::expect)
}

/// `value` as a Symbol: a Symbol itself, or a String (or `to_str`) interned.
pub(crate) fn symbol_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    use crate::object::{type_of, INTEGER, STRING, SYMBOL};
    let value_type = type_of(value);
    let stringish = value_type == STRING || (value_type != INTEGER && value_type != SYMBOL && crate::responds_to(env, value, c"to_str")?);
    match value_type {
        SYMBOL => Ok(value),
        _ if stringish => {
            let string = crate::value::coerce_value(env, value, crate::value::ValueConversion::String)?;
            crate::string_object::intern_string(env, string)
        }
        _ => {
            let message = crate::send_with_arguments(env, value, c"inspect", &[])?;
            let message = crate::send_with_arguments(env, message, c"+", &[crate::format_start(c" is not a symbol nor a string")?])?;
            let error = crate::top_level_constant(env, c"TypeError")?;
            let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
            crate::env::raise_exception(env, exception)
        }
    }
}

fn text(env: crate::env::EnvRef, parts: &[Value]) -> RubyResult<Value> {
    let message = crate::format_start(c"")?;
    let mut index = 0;
    while let Some(&part) = parts.get(index) {
        let piece = crate::send_with_arguments(env, part, c"to_s", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[piece])?;
        index = index.wrapping_add(1);
    }
    Ok(message)
}

fn raise_name_error(env: crate::env::EnvRef, message: Value, name: Value) -> RubyResult<Value> {
    let error = crate::top_level_constant(env, c"NameError")?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
    let ivar = crate::value::intern_method_name(c"@name")?;
    crate::send_with_arguments(env, exception, c"instance_variable_set", &[ivar, name])?;
    crate::env::raise_exception(env, exception)
}

fn module_kind(module: Value) -> &'static core::ffi::CStr {
    if crate::object::type_of(module) == crate::object::CLASS {
        c"class"
    } else {
        c"module"
    }
}

fn caller_method(env: crate::env::EnvRef, module: Value, name: Value) -> Option<(crate::method::MethodRef, u32)> {
    let caller = crate::env::caller_or_self(env);
    let entry = refinement::lookup(caller, ModuleRef::expect(module).as_void(), crate::symbol_object::SymbolRef::expect(name))?;
    Some((entry.method?, entry.visibility))
}

fn defined_method(env: crate::env::EnvRef, module: Value, name: Value) -> RubyResult<(crate::method::MethodRef, u32)> {
    if let Some(found) = caller_method(env, module, name) {
        return Ok(found);
    }
    let owner = nat_rust_module_inspect_string(module)?;
    let message = text(
        env,
        &[
            crate::format_start(c"undefined method '")?,
            name,
            crate::format_start(c"' for ")?,
            crate::format_start(module_kind(module))?,
            crate::format_start(c" '")?,
            owner,
            crate::format_start(c"'")?,
        ],
    )?;
    Err(match raise_name_error(env, message, name) {
        Err(exit) => exit,
        Ok(_) => crate::abort(),
    })
}

crate::rust_method::rust_method!(nat_rust_module_method_defined_p, |env, m, args, _, _| {
    let include_private = args.len() == 3 && args.get(2).is_truthy();
    method_defined(env, m, args, |v| include_private || v != 0)
});
crate::rust_method::rust_method!(nat_rust_module_private_method_defined_p, |env, m, args, _, _| {
    method_defined(env, m, args, |v| v == 0)
});

crate::rust_method::rust_method!(nat_rust_module_public_method_defined_p, |env, m, args, _, _| {
    method_defined(env, m, args, |v| v == 2)
});
crate::rust_method::rust_method!(nat_rust_module_protected_method_defined_p, |env, m, args, _, _| {
    method_defined(env, m, args, |v| v == 1)
});

fn method_defined(
    env: crate::env::EnvRef,
    m: Value,
    args: crate::rust_method::MethodArgs,
    visible: impl FnOnce(u32) -> bool,
) -> RubyResult<Value> {
    let name = symbol_ref_argument(env, args.get(0))?;
    let module = ModuleRef::expect(m);
    let lock = crate::gc::GcLock::new();
    let entry = if args.len() < 2 || args.get(1).is_truthy() {
        lookup_method(&lock, module, name, None, &mut false)
    } else {
        module.method_entry(&lock, name)
    };
    Ok(Value::from_bool(entry.is_some_and(|entry| entry.method.is_some() && visible(entry.visibility))))
}

crate::rust_method::rust_method!(nat_rust_module_instance_method, |env, m, args, _, _| {
    let name = symbol_argument(env, args.get(0))?;
    let (method, _) = defined_method(env, m, name)?;
    crate::method_object::new_unbound_method(m, method)
});
crate::rust_method::rust_method!(nat_rust_module_public_instance_method, |env, m, args, _, _| {
    let name = symbol_argument(env, args.get(0))?;
    let (method, visibility) = defined_method(env, m, name)?;
    let restriction = match visibility {
        0 => c"' is private",
        1 => c"' is protected",
        _ => return crate::method_object::new_unbound_method(m, method),
    };
    let owner = nat_rust_module_inspect_string(m)?;
    let message = text(
        env,
        &[
            crate::format_start(c"method `")?,
            name,
            crate::format_start(c"' for ")?,
            crate::format_start(module_kind(m))?,
            crate::format_start(c" `")?,
            owner,
            crate::format_start(restriction)?,
        ],
    )?;
    raise_name_error(env, message, name)
});
crate::rust_method::rust_method!(nat_rust_kernel_method, |env, object, args, _, _| kernel_method(env, object, args.get(0), false));
crate::rust_method::rust_method!(nat_rust_kernel_public_method, |env, object, args, _, _| kernel_method(env, object, args.get(0), true));

fn kernel_method(env: crate::env::EnvRef, object: Value, argument: Value, public_only: bool) -> RubyResult<Value> {
    let name = symbol_argument(env, argument)?;
    let module = crate::object::singleton_or_class(object);
    if let Some((method, visibility)) = caller_method(env, module, name) {
        if public_only && visibility != PUBLIC_VISIBILITY {
            let restriction: &[u8] = if visibility == PRIVATE_VISIBILITY { b"private" } else { b"protected" };
            return crate::errors::raise_name_error(
                env,
                name,
                &[
                    crate::errors::Part::Text(restriction),
                    crate::errors::Part::Text(b" method '"),
                    crate::errors::Part::Display(name),
                    crate::errors::Part::Text(b"'"),
                ],
            );
        }
        return crate::method_object::new_method_object(object, method, None);
    }
    if crate::send_with_arguments(env, object, c"respond_to_missing?", &[name, Value::from_bool(!public_only)])?.is_truthy() {
        let missing = crate::value::intern_method_name(c"method_missing")?;
        if let (Some((method, _)), Some(name)) =
            (nat_rust_module_lookup_method(module, missing), crate::symbol_object::SymbolRef::from_value(name))
        {
            return crate::method_object::new_method_object(object, method, Some(name));
        }
    }
    let inspected = crate::send_with_arguments(env, name, c"inspect", &[])?;
    let class_name = nat_rust_module_inspect_string(crate::object::real_class(object))?;
    let message = text(
        env,
        &[
            crate::format_start(c"undefined method `")?,
            inspected,
            crate::format_start(c"' for ")?,
            class_name,
            crate::format_start(c":Class")?,
        ],
    )?;
    let error = crate::top_level_constant(env, c"NoMethodError")?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
    crate::env::raise_exception(env, exception)
}

fn optional_symbol(env: crate::env::EnvRef, value: Value) -> RubyResult<Option<Value>> {
    use crate::object::{type_of, INTEGER, STRING, SYMBOL};
    let value_type = type_of(value);
    if value_type == INTEGER {
        return Ok(None);
    }
    if value_type == SYMBOL {
        return Ok(Some(value));
    }
    if value_type == STRING || crate::responds_to(env, value, c"to_str")? {
        let string = crate::value::coerce_value(env, value, crate::value::ValueConversion::String)?;
        return crate::send_with_arguments(env, string, c"to_sym", &[]).map(Some);
    }
    Ok(None)
}

fn alias_name(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    if let Some(symbol) = optional_symbol(env, value)? {
        return Ok(symbol);
    }
    let inspected = crate::send_with_arguments(env, value, c"inspect", &[])?;
    let message = crate::send_with_arguments(env, inspected, c"+", &[crate::format_start(c" is not a symbol")?])?;
    let error = crate::top_level_constant(env, c"TypeError")?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
    crate::env::raise_exception(env, exception)
}

crate::rust_method::rust_method!(nat_rust_module_alias_method, |env, m, args, _, _| {
    let new_name = alias_name(env, args.get(0))?;
    let old_name = alias_name(env, args.get(1))?;
    nat_rust_make_method_alias(env, m, new_name.to_bits() as *mut c_void, old_name.to_bits() as *mut c_void)?;
    Ok(new_name)
});
crate::rust_method::rust_method!(nat_rust_module_class_variables, |_, m, args, _, _| {
    let inherit = if args.len() > 0 { args.get(0).is_truthy() } else { true };
    let lock = crate::gc::GcLock::new();
    let (_, result) = Gc::<ArrayObject>::create(0)?;
    let target = nat_rust_module_cvar_target(m);
    collect_class_variable_names(&lock, ModuleRef::expect_ptr(module_pointer(m)), module_object(target), inherit, result);
    Ok(result)
});

/// # Safety
///
/// `frame` is a live argument frame of `count` values.
unsafe fn main_visibility(
    env: crate::env::EnvRef,
    main: Value,
    frame: *const c_void,
    count: usize,
    visibility: u32,
    method: crate::bindings_support::MethodFn,
) -> RubyResult<Value> {
    if count == 0 {
        nat_rust_set_top_level_visibility(visibility);
        return Ok(Value::NIL);
    }
    let class = crate::object::real_class(main);
    module_outcome(|p| unsafe { method(env, class, frame, core::ptr::null(), None, p) })
}

crate::rust_method::rust_method!(nat_rust_main_private, |env, main, args, _, _| unsafe {
    main_visibility(env, main, args.frame(), args.len(), 0, nat_rust_module_private)
});
crate::rust_method::rust_method!(nat_rust_main_protected, |env, main, args, _, _| unsafe {
    main_visibility(env, main, args.frame(), args.len(), 1, nat_rust_module_protected)
});
crate::rust_method::rust_method!(nat_rust_main_public, |env, main, args, _, _| unsafe {
    main_visibility(env, main, args.frame(), args.len(), 2, nat_rust_module_public)
});
crate::rust_method::rust_method!(nat_rust_main_include, |env, main, args, _, _| {
    let class = crate::object::real_class(main);
    module_outcome(|p| unsafe { nat_rust_module_include(env, class, args.frame(), core::ptr::null(), None, p) })
});

fn query_constant(env: crate::env::EnvRef, receiver: Value, name: Value, inherit: bool, defined_only: bool) -> RubyResult<Value> {
    let is_symbol = crate::object::type_of(name) == crate::object::SYMBOL;
    let name = if is_symbol { name } else { crate::value::coerce_value(env, name, crate::value::ValueConversion::String)? };
    let source = if is_symbol { crate::send_with_arguments(env, name, c"to_s", &[])? } else { name };
    let encoding = crate::encoding::nat_rust_value_encoding(env, name);
    // Callbacks during lookup may mutate the caller's string, so walk a private copy.
    let bytes = crate::string_object::string_to_vec(source.to_bits() as *mut c_void);
    let object = crate::top_level_constant(env, c"Object")?;
    let basic_object = crate::top_level_constant(env, c"BasicObject")?;
    let result = crate::constant::nat_rust_query_constant_path(
        env,
        receiver,
        name,
        &bytes,
        is_symbol,
        encoding,
        inherit,
        defined_only,
        module_pointer(object),
        module_pointer(basic_object),
    )?;
    Ok(result)
}

pub(crate) fn nat_rust_module_const_query(
    env: crate::env::EnvRef,
    receiver: Value,
    name: Value,
    inherit: bool,
    defined_only: bool,
) -> RubyResult<Value> {
    query_constant(env, receiver, name, inherit, defined_only)
}

crate::rust_method::rust_method!(nat_rust_module_const_get, |env, m, args, _, _| {
    let inherit = if args.len() > 1 { args.get(1).is_truthy() } else { true };
    query_constant(env, m, args.get(0), inherit, false)
});
crate::rust_method::rust_method!(nat_rust_module_const_defined_p, |env, m, args, _, _| {
    let inherit = if args.len() > 1 { args.get(1).is_truthy() } else { true };
    query_constant(env, m, args.get(0), inherit, true)
});

crate::rust_method::rust_method!(nat_rust_module_nesting, |env, _, _, _, _| {
    let (handle, result) = Gc::<ArrayObject>::create(0)?;
    let mut scope = crate::env::caller_lexical_scope(env);
    while let Some(current) = scope {
        let (parent, module) = lexical_scope::links(current);
        handle.push(Value::from_bits(module as u64));
        scope = parent;
    }
    Ok(result)
});

fn splice(receiver: Value, source: Value, prepend: bool) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    let outcome = nat_rust_splice_mixin(module_pointer(receiver), module_pointer(source), prepend);
    // A failed allocation can leave earlier nodes in the chain.
    nat_rust_increment_method_cache_version();
    outcome.map(|_| ())
}

fn wrong_type(env: crate::env::EnvRef, value: Value, expected: &core::ffi::CStr) -> RubyResult<Value> {
    let owner = nat_rust_module_inspect_string(crate::object::real_class(value))?;
    let message = text(env, &[crate::format_start(c"wrong argument type ")?, owner, crate::format_start(expected)?])?;
    let error = crate::top_level_constant(env, c"TypeError")?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
    crate::env::raise_exception(env, exception)
}

fn mixin_feature(env: crate::env::EnvRef, source: Value, target: Value, prepend: bool) -> RubyResult<Value> {
    if crate::object::type_of(source) != crate::object::MODULE {
        return wrong_type(env, source, c" (expected Module)");
    }
    if !is_module(target) {
        return wrong_type(env, target, c" (expected Class)");
    }
    crate::assert_not_frozen(env, target)?;
    let cyclic = {
        let _lock = crate::gc::GcLock::new();
        ancestors_include(module_object(module_pointer(source)), ModuleRef::expect_ptr(module_pointer(target)))
    };
    if cyclic {
        let message = if prepend { c"cyclic prepend detected" } else { c"cyclic include detected" };
        return crate::integer_methods::integer_error(env, c"ArgumentError", message);
    }
    splice(target, source, prepend)?;
    Ok(source)
}

crate::rust_method::rust_method!(nat_rust_module_append_features, |env, m, args, _, _| mixin_feature(env, m, args.get(0), false));
crate::rust_method::rust_method!(nat_rust_module_prepend_features, |env, m, args, _, _| mixin_feature(env, m, args.get(0), true));
crate::rust_method::rust_method!(nat_rust_module_extend_object, |env, m, args, _, _| {
    let object = args.get(0);
    crate::assert_not_frozen(env, object)?;
    let singleton = crate::object::nat_rust_singleton_class(env, object)?;
    splice(singleton, m, false)?;
    Ok(object)
});
crate::rust_method::rust_method!(nat_rust_module_const_missing, |env, m, args, _, _| {
    let name = args.get(0);
    let name_text = crate::send_with_arguments(env, name, c"to_s", &[])?;
    let object = crate::top_level_constant(env, c"Object")?;
    let message = if m.to_bits() == object.to_bits() {
        text(env, &[crate::format_start(c"uninitialized constant ")?, name_text])?
    } else {
        let owner = nat_rust_module_inspect_string(m)?;
        text(env, &[crate::format_start(c"uninitialized constant ")?, owner, crate::format_start(c"::")?, name_text])?
    };
    let reported = if crate::object::type_of(name) == crate::object::SYMBOL { name } else { name_text };
    raise_name_error(env, message, reported)
});

fn raise_top_level_cvar(env: crate::env::EnvRef) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"RuntimeError", &[Part::Text(b"class variable access from toplevel")]);
    outcome
}

fn class_variable_error(env: crate::env::EnvRef, receiver: Value, name: *mut c_void, removing: bool, inherited: bool) -> RubyResult<Value> {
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
        crate::errors::raise_name_error(env, name, &parts)
    };
    outcome
}

fn method_body_error(env: crate::env::EnvRef, source: Value, owner: *mut c_void, error: MethodBodyError) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = match error {
        MethodBodyError::Missing => raise(env, c"ArgumentError", &[Part::Text(b"tried to create Proc object without a block")]),
        MethodBodyError::Invalid => {
            let parts = [Part::Text(b"wrong argument type "), Part::ClassOf(source), Part::Text(b" (expected Proc/Method/UnboundMethod)")];
            raise(env, c"TypeError", &parts)
        }
        MethodBodyError::SingletonOwner => raise(env, c"TypeError", &[Part::Text(b"can't bind singleton method to a different class")]),
        MethodBodyError::ClassOwner => {
            let parts = [Part::Text(b"bind argument must be a subclass of "), Part::Display(Value::from_bits(owner as u64))];
            raise(env, c"TypeError", &parts)
        }
    };
    outcome
}

fn nat_rust_validate_mixin_argument(env: crate::env::EnvRef, module: Value) -> RubyResult<u64> {
    use crate::errors::Part;
    let outcome: RubyResult<u64> = if crate::object::type_of(module) == crate::object::MODULE {
        Ok(0)
    } else {
        crate::errors::raise(
            env,
            c"TypeError",
            &[Part::Text(b"wrong argument type "), Part::ClassOf(module), Part::Text(b" (expected Module)")],
        )
    };
    outcome
}

// append_features/included, or prepend_features/prepended.
fn nat_rust_call_mixin_hook(env: crate::env::EnvRef, module: Value, target: Value, prepend: bool, after: bool) -> RubyResult<Value> {
    let hook = match (prepend, after) {
        (true, true) => c"prepended",
        (true, false) => c"prepend_features",
        (false, true) => c"included",
        (false, false) => c"append_features",
    };
    let outcome = crate::send_with_arguments(env, module, hook, &[target]);
    outcome
}

fn nat_rust_warn_attribute_boolean(env: crate::env::EnvRef) -> RubyResult<u64> {
    let outcome = crate::errors::verbose_warn(env, &[crate::errors::Part::Text(b"optional boolean argument is obsoleted")]).map(|_| 0);
    outcome
}

// An attr_* name: a Symbol (or String) naming a local or a constant.
fn nat_rust_attribute_name(env: crate::env::EnvRef, name: Value) -> RubyResult<Value> {
    use crate::errors::Part;
    let outcome = (|| {
        let symbol = symbol_argument(env, name)?;
        if !crate::symbol_object::is_local_name(symbol) && !crate::symbol_object::is_constant_name(symbol) {
            return crate::errors::raise_name_error(
                env,
                symbol,
                &[Part::Text(b"invalid attribute name '"), crate::symbol_object::name_part(symbol), Part::Text(b"'")],
            );
        }
        Ok(symbol)
    })();
    outcome
}

fn nat_rust_define_method_name(env: crate::env::EnvRef, name: Value) -> RubyResult<Value> {
    symbol_argument(env, name)
}

fn nat_rust_class_variable_name(env: crate::env::EnvRef, name: Value) -> RubyResult<u64> {
    use crate::errors::Part;
    let outcome = (|| {
        let symbol = symbol_argument(env, name)?;
        if !crate::symbol_object::is_class_variable_name(symbol) {
            return crate::errors::raise_name_error(
                env,
                symbol,
                &[Part::Text(b"`"), crate::symbol_object::name_part(symbol), Part::Text(b"' is not allowed as a class variable name")],
            );
        }
        Ok(symbol.to_bits())
    })();
    outcome
}

fn nat_rust_is_module_owner(owner: *const c_void) -> bool {
    crate::object::type_of(Value::from_bits(owner as u64)) == crate::object::MODULE
}

fn nat_rust_set_top_level_visibility(visibility: u32) {
    crate::global_env::global_env().set_top_level_method_visibility(visibility as c_int);
}

fn nat_rust_increment_method_cache_version() {
    crate::global_env::global_env().bump_method_cache_version();
}

#[repr(C)]
struct ModuleData {
    // Zero-filled cells start with no tables. Each module owns the tables
    // it allocates, and included classes access them through their owner.
    constants: Option<Box<Constants>>,
    identity: ModuleIdentity,
    ancestry: ModuleAncestry,
    method_cache: Option<Box<MethodCache>>,
    methods: Option<Box<MethodTable>>,
    class_vars: Option<Box<ClassVariables>>,
    definition_defaults: ModuleEvalDefaults,
    refinements: Option<Gc<ArrayObject>>,
    refinement_owner: Option<ModuleRef>,
}

#[repr(C)]
pub(crate) struct ModuleObject {
    base: crate::object::RObject,
    module: ModuleData,
}

unsafe impl crate::object::ObjectType for ModuleObject {
    const TYPE: c_int = crate::object::MODULE;
}

const _: () = assert!(core::mem::size_of::<ModuleData>() == 128 && core::mem::offset_of!(ModuleData, methods) == 88);
const _: () = assert!(core::mem::offset_of!(ModuleObject, module) == 48);
const _: () = assert!(core::mem::size_of::<ModuleObject>() == 176);

/// A module, class, or IClass. Classes and IClasses start with a
/// ModuleObject, so the module fields sit at the same place in all three.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct ModuleRef(Gc<ModuleObject>);

impl PartialEq for ModuleRef {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_ptr() == other.0.as_ptr()
    }
}

impl Eq for ModuleRef {}

impl ModuleRef {
    pub(crate) fn from_value(value: Value) -> Option<Self> {
        Gc::<ModuleObject>::from_value_of_types(value, &[crate::object::MODULE, crate::object::CLASS]).map(Self)
    }

    /// The module `value`; aborts for anything else.
    pub(crate) fn expect(value: Value) -> Self {
        Self::from_value(value).unwrap_or_else(|| crate::abort())
    }

    /// The module at `module`, a pointer from native code; aborts for anything else.
    pub(crate) fn expect_ptr(module: *const c_void) -> Self {
        module_object(module).unwrap_or_else(|| crate::abort())
    }

    fn data(self) -> *mut ModuleData {
        unsafe { core::ptr::addr_of_mut!((*self.0.as_ptr()).module) }
    }

    fn with_identity<R>(self, f: impl FnOnce(&mut ModuleIdentity) -> R) -> R {
        let _lock = crate::gc::GcLock::new();
        f(unsafe { &mut (*self.data()).identity })
    }

    /// Sets the module's own name (not its full path).
    pub(crate) fn set_name(self, name: &[u8]) {
        self.with_identity(|identity| identity.name = Some(name.into()));
    }

    pub(crate) fn ancestry(self) -> *mut ModuleAncestry {
        unsafe { core::ptr::addr_of_mut!((*self.data()).ancestry) }
    }

    pub(crate) fn as_void(self) -> *mut c_void {
        self.0.as_ptr().cast()
    }

    pub(crate) fn value(self) -> Value {
        self.0.value()
    }

    /// The next module in the ancestor chain.
    pub(crate) fn next_ancestor(self) -> Option<ModuleRef> {
        module_object(unsafe { (*self.ancestry()).next })
    }

    /// Visit the actual owners of include and prepend proxies. Prepend
    /// origins are stored separately and never appear in this list.
    pub(crate) fn each_includer(self, _lock: &crate::gc::GcLock, mut visit: impl FnMut(Value)) {
        let proxies = unsafe { &(*self.ancestry()).includers };
        for proxy in proxies.as_slice() {
            let owner = iclass_object::includer(proxy.to_bits() as *const c_void);
            if let Some(module) = module_object(owner) {
                if !nat_rust_cvar_singleton_scope(owner) && module.refinement_owner().is_none() {
                    visit(module.value());
                }
            }
        }
    }

    pub(crate) fn is_iclass(self) -> bool {
        is_iclass(self.as_void())
    }

    pub(crate) fn is_origin_hollow(self) -> bool {
        is_origin_hollow(self.as_void())
    }

    /// The module whose tables this one uses: an IClass's wrapped module,
    /// or itself.
    pub(crate) fn constant_owner(self) -> ModuleRef {
        module_object(nat_rust_constant_owner(self.as_void())).unwrap_or(self)
    }

    /// The constant `name` in this module's own table, and the module that
    /// owns it. The caller holds the lookup lock.
    pub(crate) fn probe_constant(
        self,
        lock: &crate::gc::GcLock,
        name: crate::symbol_object::SymbolRef,
    ) -> Option<(crate::constant::ConstantRef, ModuleRef)> {
        let owner = self.constant_owner();
        let constant = crate::constant::loading_constant(lock, owner, name)
            .or_else(|| owner.with_constants(lock, |table| table?.find(name.as_void()).map(|entry| entry.value)))?;
        Some((constant, owner))
    }

    pub(crate) fn constant(self, lock: &crate::gc::GcLock, name: crate::symbol_object::SymbolRef) -> Option<crate::constant::ConstantRef> {
        self.probe_constant(lock, name).map(|(constant, _)| constant)
    }

    // Lends the table this module stores constants in (an IClass's wrapped
    // module's), if it has one; the GC lock guards it. `use_table` must not
    // run Ruby code or reach this module's tables again.
    pub(crate) fn with_constants<R>(self, _lock: &crate::gc::GcLock, use_table: impl FnOnce(Option<&mut Constants>) -> R) -> R {
        let owner = self.constant_owner();
        use_table(unsafe { (*owner.data()).constants.as_deref_mut() })
    }

    pub(crate) fn set_constant(
        self,
        _lock: &crate::gc::GcLock,
        name: crate::symbol_object::SymbolRef,
        constant: crate::constant::ConstantRef,
    ) {
        let owner = self.constant_owner();
        let slot = unsafe { &mut (*owner.data()).constants };
        let table = slot.get_or_insert_with(|| Box::new(Constants::new(32)));
        let (entry, _) = table.insert(name.as_void(), constant);
        entry.value = constant;
        crate::constant::invalidate_cache();
    }

    // Lends this module's class-variable table (an IClass's wrapped module's),
    // with the same rules as `with_constants`.
    pub(crate) fn with_class_variables<R>(self, _lock: &crate::gc::GcLock, use_table: impl FnOnce(Option<&mut ClassVariables>) -> R) -> R {
        let owner = self.constant_owner();
        use_table(unsafe { (*owner.data()).class_vars.as_deref_mut() })
    }

    pub(crate) fn class_variable(self, lock: &crate::gc::GcLock, name: crate::symbol_object::SymbolRef) -> Option<Value> {
        self.with_class_variables(lock, |table| table?.get(name.as_void()))
    }

    pub(crate) fn set_class_variable(self, _lock: &crate::gc::GcLock, name: crate::symbol_object::SymbolRef, value: Value) {
        let owner = self.constant_owner();
        let slot = unsafe { &mut (*owner.data()).class_vars };
        let table = slot.get_or_insert_with(|| Box::new(ClassVariables::new()));
        table.set(name.as_void(), value);
    }

    pub(crate) fn remove_class_variable(self, lock: &crate::gc::GcLock, name: crate::symbol_object::SymbolRef) -> Option<Value> {
        self.with_class_variables(lock, |table| table?.remove(name.as_void()))
    }

    fn cached_method(self, _lock: &crate::gc::GcLock, version: u64, name: crate::symbol_object::SymbolRef) -> Option<TableMethod> {
        let cache = unsafe { (*self.data()).method_cache.as_deref() }?;
        cache.get(version, name.as_void())
    }

    fn cache_method(self, _lock: &crate::gc::GcLock, version: u64, name: crate::symbol_object::SymbolRef, entry: TableMethod) {
        let slot = unsafe { &mut (*self.data()).method_cache };
        let cache = slot.get_or_insert_with(|| Box::new(MethodCache::new(version)));
        cache.store(version, name.as_void(), entry);
    }

    // Lends this module's method table (an IClass's wrapped module's), with
    // the same rules as `with_constants`.
    pub(crate) fn with_methods<R>(self, _lock: &crate::gc::GcLock, use_table: impl FnOnce(Option<&MethodTable>) -> R) -> R {
        use_table(unsafe { (*self.constant_owner().data()).methods.as_deref() })
    }

    pub(crate) fn method_entry(self, lock: &crate::gc::GcLock, name: crate::symbol_object::SymbolRef) -> Option<TableMethod> {
        self.with_methods(lock, |table| table?.find(name.as_void()).map(|entry| entry.value))
    }

    pub(crate) fn set_method(
        self,
        _lock: &crate::gc::GcLock,
        name: crate::symbol_object::SymbolRef,
        method: Option<crate::method::MethodRef>,
        visibility: u32,
    ) {
        let slot = unsafe { &mut (*self.constant_owner().data()).methods };
        let table = slot.get_or_insert_with(|| Box::new(MethodTable::new(32)));
        let value = TableMethod { method, visibility };
        table.insert(name.as_void(), value).0.value = value;
    }

    /// remove_method (`remove`) or undef_method; false when there's no local
    /// method to remove.
    pub(crate) fn mutate_method(
        self,
        lock: &crate::gc::GcLock,
        name: crate::symbol_object::SymbolRef,
        remove: bool,
        visibility: u32,
    ) -> bool {
        if !remove {
            self.set_method(lock, name, None, visibility);
            return true;
        }
        let Some(table) = (unsafe { (*self.constant_owner().data()).methods.as_deref_mut() }) else { return false };
        if !table.find(name.as_void()).is_some_and(|entry| entry.value.method.is_some()) {
            return false;
        }
        table.unlink(name.as_void()).is_some()
    }

    pub(crate) fn take_constant(
        self,
        lock: &crate::gc::GcLock,
        name: crate::symbol_object::SymbolRef,
    ) -> Option<crate::constant::ConstantRef> {
        let removed = self.with_constants(lock, |table| table?.unlink(name.as_void()).map(|entry| entry.value))?;
        crate::constant::invalidate_cache();
        Some(removed)
    }
}

/// The constant `name` in `scope` and its ancestors, stopping at either
/// boundary, and the module that owns it. Hollow origins are skipped and
/// IClasses are searched in their includer's pass. The caller holds the
/// lookup lock.
pub(crate) fn find_in_constant_hierarchy(
    lock: &crate::gc::GcLock,
    mut scope: Option<ModuleRef>,
    name: crate::symbol_object::SymbolRef,
    object_boundary: Option<ModuleRef>,
    basic_object_boundary: Option<ModuleRef>,
) -> Option<(crate::constant::ConstantRef, ModuleRef)> {
    while let Some(start) = scope.filter(|scope| Some(*scope) != object_boundary && Some(*scope) != basic_object_boundary) {
        let mut module = Some(start);
        let mut next_scope = None;
        while let Some(current) = module {
            let (is_iclass, is_hollow) = (current.is_iclass(), current.is_origin_hollow());
            if current != start && !is_iclass {
                if next_scope.is_none() {
                    next_scope = Some(current);
                }
                // A hollow superclass starts the next scope, but its prepends
                // are still searched in this pass.
                if !is_hollow {
                    break;
                }
            }
            if !is_hollow {
                if let Some(found) = current.probe_constant(lock, name) {
                    return Some(found);
                }
            }
            module = current.next_ancestor();
        }
        scope = next_scope;
    }
    None
}

/// The value as a module, or a class, which extends one.
fn module_object(module: *const c_void) -> Option<ModuleRef> {
    ModuleRef::from_value(Value::from_bits(module as u64))
}

fn is_iclass(module: *mut c_void) -> bool {
    let value = Value::from_bits(module as u64);
    crate::object::type_of(value) == crate::object::CLASS && crate::class_object::class_kind(value).1
}

fn is_origin_hollow(module: *mut c_void) -> bool {
    let Some(object) = module_object(module) else { return false };
    let origin = unsafe { (*object.ancestry()).origin };
    !origin.is_null() && origin != module
}

// The module whose tables an IClass shares; any other module is its own.
pub(crate) fn nat_rust_constant_owner(module: *mut c_void) -> *mut c_void {
    if is_iclass(module) {
        unsafe {
            crate::iclass_object::nat_rust_iclass_wrapped(
                module.cast::<u8>().wrapping_add(core::mem::offset_of!(crate::iclass_object::IClassObject, data)).cast(),
            )
        }
    } else {
        module
    }
}

// `class << foo; @@x = 1; end` sets the class variable on foo: class
// variables skip singleton classes attached to modules.
pub(crate) fn nat_rust_module_cvar_target(module: Value) -> *mut c_void {
    if crate::object::type_of(module) == crate::object::CLASS {
        let (singleton, _, attached) = crate::class_object::class_kind(module);
        if singleton && !attached.is_null() {
            let attached_type = crate::object::type_of(Value::from_bits(attached as u64));
            if attached_type == crate::object::CLASS || attached_type == crate::object::MODULE {
                return attached;
            }
        }
    }
    module.to_bits() as *mut c_void
}

// The next module in `module`'s ancestor chain, or null at its end or for
// anything but a module.
pub(crate) fn ancestor_next(module: *mut c_void) -> *mut c_void {
    module_object(module).map_or(ptr::null_mut(), |module| unsafe { (*module.ancestry()).next })
}

fn nat_rust_read_mixin_node(node: *mut c_void) -> MixinNode {
    let owner = if is_origin_hollow(node) { core::ptr::null_mut() } else { nat_rust_constant_owner(node) };
    MixinNode { next: ancestor_next(node), owner, is_iclass: is_iclass(node) }
}

/// Whether `module` is a singleton class.
pub(crate) fn nat_rust_cvar_singleton_scope(module: *mut c_void) -> bool {
    let value = Value::from_bits(module as u64);
    crate::object::type_of(value) == crate::object::CLASS && crate::class_object::class_kind(value).0
}

crate::rust_method::rust_method!(nat_rust_module_singleton_class_p, |_, module, _, _, _| {
    Ok(Value::from_bool(nat_rust_cvar_singleton_scope(module.to_bits() as *mut c_void)))
});

// Runs `update` on the `private`/`module_function` defaults that a method
// definition in `receiver` uses: the innermost module_eval frame for
// `receiver` on the current fiber, else the module's own.
fn with_definition_defaults<R>(receiver: Value, update: impl FnOnce(&mut ModuleEvalDefaults) -> R) -> R {
    let module = ModuleRef::expect(receiver);
    let _lock = crate::gc::GcLock::new();
    if !crate::thread_object::current_fiber().is_null() {
        // module_eval frames stay linked from the fiber only while their
        // stack frame is live (EvalScopeGuard unlinks them).
        let mut scope = unsafe { crate::fiber_object::module_eval_slot().read() };
        while let Some(frame) = unsafe { scope.as_mut() } {
            if frame.receiver == module.as_void() {
                return update(&mut frame.defaults);
            }
            scope = frame.previous;
        }
    }
    update(unsafe { &mut (*module.data()).definition_defaults })
}

pub(crate) fn definition_defaults(receiver: Value) -> ModuleEvalDefaults {
    with_definition_defaults(receiver, |defaults| *defaults)
}

fn set_definition_defaults(receiver: Value, visibility: u32, module_function: bool) {
    with_definition_defaults(receiver, |defaults| *defaults = ModuleEvalDefaults { visibility: visibility as c_int, module_function });
}

/// Raises FrozenError when `receiver` is frozen.
pub(crate) fn check_module_mutable(env: crate::env::EnvRef, receiver: Value) -> RubyResult<()> {
    crate::assert_not_frozen_for(env, receiver, receiver)
}

/// Traces a module's or class's ModuleData, and for classes its ClassData and
/// an IClass's IClassData.
///
/// # Safety
///
/// `module` must be a live module or class.
pub(crate) unsafe fn trace_module_cell(module: *mut c_void, visitor: *mut c_void) {
    let data = unsafe { &*ModuleRef::expect_ptr(module).data() };
    unsafe { nat_rust_visit_cell(visitor, data.identity.owner) };
    if let Some(target) = data.refinement_owner {
        unsafe { nat_rust_visit_cell(visitor, target.as_void()) };
    }
    if let Some(list) = data.refinements {
        unsafe { nat_rust_visit_cell(visitor, list.as_ptr().cast()) };
    }
    unsafe { trace_ancestry(&data.ancestry, visitor) };
    if let Some(table) = &data.constants {
        unsafe { crate::constant::nat_rust_trace_constant_table(table, visitor) };
    }
    if let Some(table) = &data.methods {
        unsafe { crate::method::nat_rust_trace_method_table(table, visitor) };
    }
    if let Some(cache) = &data.method_cache {
        unsafe { cache.trace(visitor) };
    }
    if let Some(table) = &data.class_vars {
        unsafe { crate::class_variables::nat_rust_trace_cvars(table, visitor) };
    }
    let value = Value::from_bits(module as u64);
    if crate::object::type_of(value) == crate::object::CLASS {
        let class_data = crate::class_object::nat_rust_class_data(value);
        unsafe { crate::class_object::nat_rust_trace_class_data(class_data, visitor) };
        if is_iclass(module) {
            let iclass = module.cast::<u8>().wrapping_add(core::mem::offset_of!(crate::iclass_object::IClassObject, data)).cast();
            unsafe { crate::iclass_object::nat_rust_trace_iclass(iclass, visitor) };
        }
    }
}

/// Releases a module's or class's tables.
///
/// # Safety
///
/// `module` must be a module or class being destroyed.
pub(crate) unsafe fn drop_module_cell(module: *mut c_void) {
    let data = ModuleRef::expect_ptr(module).data();
    unsafe { data.drop_in_place() };
}

/// The method `name` resolves to from `module` and its visibility. The
/// method is null for an undefined (`undef_method`) entry; None means no
/// entry at all, including when `module` isn't a module or `name` isn't a
/// Symbol.
pub(crate) fn find_method(module: *mut c_void, name: *mut c_void) -> Option<(Option<crate::method::MethodRef>, u32)> {
    let lock = crate::gc::GcLock::new();
    let object = module_object(module)?;
    let name = crate::symbol_object::SymbolRef::from_value(Value::from_bits(name as u64))?;
    lookup_method(&lock, object, name, None, &mut false).map(|entry| (entry.method, entry.visibility))
}

/// The method named `name` that `module`'s ancestors define after
/// `anchor`, or null.
pub(crate) fn find_method_after(
    lock: &crate::gc::GcLock,
    module: *mut c_void,
    name: *mut c_void,
    anchor_name: *mut c_void,
    anchor: crate::method::MethodRef,
    anchor_found: &mut bool,
) -> Option<crate::method::MethodRef> {
    let anchor = Some((crate::symbol_object::SymbolRef::expect_ptr(anchor_name), anchor));
    lookup_method(lock, ModuleRef::expect_ptr(module), crate::symbol_object::SymbolRef::expect_ptr(name), anchor, anchor_found)
        .and_then(|entry| entry.method)
}

/// A defined method and its visibility.
pub(crate) fn nat_rust_module_lookup_method(module: Value, name: Value) -> Option<(crate::method::MethodRef, u32)> {
    match find_method(module.to_bits() as *mut c_void, name.to_bits() as *mut c_void) {
        Some((Some(found), visibility)) => Some((found, visibility)),
        _ => None,
    }
}

/// Raises NameError for a method `module` doesn't define.
pub(crate) fn undefined_method_error<T>(env: crate::env::EnvRef, module: *mut c_void, name: *mut c_void) -> RubyResult<T> {
    use crate::errors::Part;
    let symbol = Value::from_bits(name as u64);
    let module_value = Value::from_bits(module as u64);
    let kind: &[u8] = if crate::object::type_of(module_value) == crate::object::CLASS { b"' for class '" } else { b"' for module '" };
    let module_name = module_name(module, true)?.unwrap_or(Value::NIL);
    crate::errors::raise_name_error(
        env,
        symbol,
        &[
            Part::Text(b"undefined method '"),
            crate::symbol_object::name_part(symbol),
            Part::Text(kind),
            Part::Display(module_name),
            Part::Text(b"'"),
        ],
    )
}

// The method alias_method copies, after checking that the owner can change.
fn read_aliased_method(env: crate::env::EnvRef, owner: Value, name: *mut c_void) -> RubyResult<(crate::method::MethodRef, u32)> {
    crate::assert_not_frozen_for(env, owner, owner)?;
    let module = owner.to_bits() as *mut c_void;
    use crate::errors::{deprecation_warn, Part};
    let symbol = Value::from_bits(name as u64);
    if let Some((Some(method), visibility)) = find_method(module, name) {
        // Only prepends before this receiver's origin trigger the warning.
        let start = ModuleRef::expect(owner);
        if start.is_origin_hollow() {
            let mut current = start.next_ancestor();
            while let Some(node) = current {
                let source = node.constant_owner();
                if source == start {
                    break;
                }
                if source.as_void() == crate::method::method_owner(method) {
                    deprecation_warn(
                        env,
                        &[
                            Part::Text(b"aliasing "),
                            Part::Display(owner),
                            Part::Text(b"#"),
                            crate::symbol_object::name_part(symbol),
                            Part::Text(b" defined in a prepended module "),
                            Part::Display(source.value()),
                            Part::Text(b" is deprecated and will be removed in Ruby 4.3"),
                        ],
                    )?;
                    break;
                }
                current = node.next_ancestor();
            }
        }
        return Ok((method, visibility));
    }
    if nat_rust_is_module_owner(module) {
        let object = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object);
        if let Some((Some(method), visibility)) = find_method(object, name) {
            deprecation_warn(
                env,
                &[
                    Part::Text(b"the fallback to Object for alias of '"),
                    crate::symbol_object::name_part(symbol),
                    Part::Text(b"' in module '"),
                    Part::Display(owner),
                    Part::Text(b"' is deprecated and will be removed in Ruby 4.3"),
                ],
            )?;
            return Ok((method, visibility));
        }
    }
    undefined_method_error(env, module, name)
}

/// Sets the visibility of `name` in `receiver`, copying an inherited method
/// into it.
pub(crate) fn nat_rust_update_named_method_visibility(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    visibility: u32,
) -> RubyResult<u64> {
    let lock = crate::gc::GcLock::new();
    let module = receiver.to_bits() as *mut c_void;
    match find_method(module, name) {
        Some((Some(mut method), _)) => {
            // An inherited method gets a copy owned by this module, as an
            // alias so `super` still starts from its original definition.
            let inherited = crate::method::method_owner(method) != module;
            if inherited {
                method = crate::method::method_from_other(
                    crate::symbol_object::SymbolRef::expect_ptr(name),
                    ModuleRef::expect_ptr(module),
                    method,
                );
                crate::method::nat_rust_mark_method_alias(method);
            }
            {
                ModuleRef::expect_ptr(module).set_method(
                    &lock,
                    crate::symbol_object::SymbolRef::expect_ptr(name),
                    Some(method),
                    visibility,
                );
                nat_rust_increment_method_cache_version();
            }
            drop(lock);
            if inherited {
                notify_method_added(env, receiver, name)?;
            }
            Ok(0)
        }
        _ => undefined_method_error(env, module, name),
    }
}

/// remove_method (remove) or undef_method on `receiver`.
pub(crate) fn nat_rust_mutate_method_under_lock(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    remove: bool,
    require_inherited_lookup: bool,
) -> RubyResult<u64> {
    use crate::errors::Part;
    let lock = crate::gc::GcLock::new();
    let module = receiver.to_bits() as *mut c_void;
    let outcome = (|| {
        if require_inherited_lookup && !find_method(module, name).is_some_and(|(method, _)| method.is_some()) {
            return undefined_method_error(env, module, name);
        }
        if !ModuleRef::expect_ptr(module).mutate_method(&lock, crate::symbol_object::SymbolRef::expect_ptr(name), remove, PUBLIC_VISIBILITY)
        {
            let symbol = Value::from_bits(name as u64);
            let module_name = module_name(module, true)?.unwrap_or(Value::NIL);
            return crate::errors::raise_name_error(
                env,
                symbol,
                &[
                    Part::Text(b"method '"),
                    crate::symbol_object::name_part(symbol),
                    Part::Text(b"' not defined in "),
                    Part::Display(module_name),
                ],
            );
        }
        nat_rust_increment_method_cache_version();
        Ok(0)
    })();
    outcome
}

fn nat_rust_check_module_function_receiver(env: crate::env::EnvRef, owner: Value, named: bool) -> RubyResult<u64> {
    let outcome = if crate::object::type_of(owner) == crate::object::CLASS {
        crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(b"module_function must be called for modules")])
    } else if named {
        crate::assert_not_frozen_for(env, owner, owner).map(|()| 0)
    } else {
        Ok(0)
    };
    outcome
}

fn nat_rust_check_module_function_singleton(env: crate::env::EnvRef, owner: Value, singleton: Value) -> RubyResult<u64> {
    crate::assert_not_frozen_for(env, singleton, owner).map(|()| 0)
}

// Whether `receiver` is a proper descendant of `owner`.
fn method_body_inherits(receiver: *mut c_void, owner: *mut c_void) -> bool {
    let _lock = crate::gc::GcLock::new();
    owner != receiver && module_object(owner).is_some_and(|owner| ancestors_include(module_object(ancestor_next(receiver)), owner))
}

// module_function for one method: the method `name` resolves to from
// `owner` (or Object), copied to the singleton unless it is private and
// `copy` is false.
fn apply_module_function_under_lock(env: crate::env::EnvRef, owner: Value, name: *mut c_void, copy: bool) -> RubyResult<()> {
    let lock = crate::gc::GcLock::new();
    let module = owner.to_bits() as *mut c_void;
    let object = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object);
    let found = find_method(module, name).or_else(|| find_method(object, name));
    match found {
        Some((Some(method), visibility)) => {
            if copy {
                let singleton = export_method_body(env, owner, name, method, true)?;
                drop(lock);
                notify_method_added(env, singleton, name)?;
            } else if visibility != PRIVATE_VISIBILITY {
                insert_method_body(owner, name, method, PRIVATE_VISIBILITY);
            }
            Ok(())
        }
        _ => undefined_method_error(env, module, name),
    }
}

/// The block of a Proc or the method of a Method/UnboundMethod that
/// define_method was given.
pub(crate) fn nat_rust_read_method_body(source: Value) -> MethodBody {
    match crate::object::type_of(source) {
        crate::object::PROC => MethodBody::Proc(crate::proc_object::proc_block(source)),
        crate::object::METHOD | crate::object::UNBOUND_METHOD => {
            MethodBody::Method(crate::method_object::nat_rust_method_object_method(source))
        }
        _ => MethodBody::Invalid,
    }
}

fn nat_rust_reflect_cvar_locked(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    value: Value,
    operation: ClassVariableOperation,
) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let scope = nat_rust_module_cvar_target(receiver);
    nat_rust_apply_reflected_cvar(env, receiver, scope, name, value, operation)
}

// Installs `method` as `name` in `receiver` with the current definition
// defaults; `initialize` is always private. Returns `name`.
fn install_with_defaults(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    method: crate::method::MethodRef,
    visibility: Option<u32>,
) -> RubyResult<Value> {
    let initialize = crate::value::intern_method_name(c"initialize")?.to_bits() as *mut c_void == name;
    let defaults = definition_defaults(receiver);
    let visibility = visibility.unwrap_or(defaults.visibility as u32);
    nat_rust_install_method_body(env, receiver, name, method, visibility, initialize, defaults.module_function)?;
    Ok(Value::from_bits(name as u64))
}

/// define_method with a block; returns `name`.
pub(crate) fn define_block_body(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    block: crate::block::BlockRef,
    visibility: Option<u32>,
) -> RubyResult<Value> {
    crate::assert_not_frozen_for(env, receiver, receiver)?;
    if crate::env::is_refined_proc(crate::block::block_env(block)) {
        return crate::errors::raise(
            env,
            c"ArgumentError",
            &[crate::errors::Part::Text(b"can't define a method from a Proc with refinements")],
        );
    }
    let method = crate::method::method_from_block(crate::symbol_object::SymbolRef::expect_ptr(name), ModuleRef::expect(receiver), block);
    install_with_defaults(env, receiver, name, method, visibility)
}

// define_method with a Method or UnboundMethod.
fn define_copied_method_body(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    method: crate::method::MethodRef,
) -> RubyResult<Value> {
    crate::assert_not_frozen_for(env, receiver, receiver)?;
    let copy = crate::method::method_from_other(crate::symbol_object::SymbolRef::expect_ptr(name), ModuleRef::expect(receiver), method);
    install_with_defaults(env, receiver, name, copy, None)
}

/// Defines a native method `name` in `receiver`.
///
/// # Safety
///
/// `function` and `checked_function` are method bodies with the native
/// calling convention, and `parameters` is null or static descriptors.
pub(crate) unsafe fn nat_rust_define_native_method(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    scope: Option<crate::lexical_scope::ScopeRef>,
    function: *const c_void,
    arity: c_int,
    visibility: u32,
    parameters: *const c_void,
    checked_function: Option<crate::method::CheckedMethodFn>,
) -> RubyResult<Value> {
    crate::assert_not_frozen_for(env, receiver, receiver)?;
    let (file, line) = crate::env::env_file_line(env);
    let method = unsafe {
        crate::method::method_from_function(
            crate::symbol_object::SymbolRef::expect_ptr(name),
            ModuleRef::expect(receiver),
            scope,
            function,
            checked_function,
            arity,
            file,
            line,
            parameters,
        )
    };
    let initialize = crate::value::intern_method_name(c"initialize")?.to_bits() as *mut c_void == name;
    let module_function = definition_defaults(receiver).module_function;
    nat_rust_install_method_body(env, receiver, name, method, visibility, initialize, module_function)
}

/// Resets `private`/`module_function` defaults after a class body.
pub(crate) fn reset_definition_defaults(module: *mut c_void) {
    const PUBLIC: c_int = 2;
    if let Some(module) = module_object(module) {
        unsafe { (*module.data()).definition_defaults = ModuleEvalDefaults { visibility: PUBLIC, module_function: false } };
    }
}

const MODULE_SIZE: usize = core::mem::size_of::<ModuleObject>();

/// A new, empty module or class cell whose module tables are ready; the
/// caller finishes a class's own data.
pub(crate) fn allocate_module_cell(klass: *mut c_void, object_type: c_int, size: usize) -> RubyResult<Value> {
    extern "C" {
        fn memset(destination: *mut c_void, value: c_int, len: usize) -> *mut c_void;
    }
    let _lock = crate::gc::GcLock::new();
    let cell = crate::object::allocate_object(klass, object_type, size)?;
    let offset = core::mem::offset_of!(ModuleObject, module);
    unsafe { memset(cell.wrapping_add(offset).cast(), 0, size.wrapping_sub(offset)) };
    let module = cell.cast::<c_void>();
    let data = ModuleRef::expect_ptr(module).data();
    unsafe {
        data.write(ModuleData {
            refinements: None,
            refinement_owner: None,
            constants: None,
            identity: ModuleIdentity { owner: ptr::null_mut(), name: None, cyclic_name: false },
            ancestry: ModuleAncestry { next: ptr::null_mut(), origin: ptr::null_mut(), includers: ArrayStorage::empty() },
            method_cache: None,
            methods: None,
            class_vars: None,
            definition_defaults: ModuleEvalDefaults { visibility: PUBLIC_VISIBILITY as c_int, module_function: false },
        });
    }
    Ok(Value::from_bits(module as u64))
}

/// A new module of class `klass`.
pub(crate) fn create_module(klass: *mut c_void, object_type: c_int) -> RubyResult<Value> {
    allocate_module_cell(klass, object_type, MODULE_SIZE)
}

/// A copy of a module or class cell of `size` bytes, for dup and clone:
/// same owner, superclass, constants, methods, and class variables.
pub(crate) fn copy_module_cell(source: Value, size: usize) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let original = source.to_bits() as *mut c_void;
    let klass = crate::object::value_class(source);
    let object_type = crate::object::type_of(source);
    let copy = allocate_module_cell(klass, object_type, size)?;
    let (from, to) = (ModuleRef::expect_ptr(original).data(), ModuleRef::expect(copy).data());
    unsafe {
        let owner = module_owner(original);
        (*to).identity.owner = owner;
        set_chain_super(copy.to_bits() as *mut c_void, ancestor_next(original));
        (*to).constants = (*from).constants.clone();
        (*to).methods = (*from).methods.clone();
        (*to).class_vars = (*from).class_vars.clone();
    }
    Ok(copy)
}

pub(crate) fn copy_module(_env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    copy_module_cell(source, MODULE_SIZE)
}

/// Module.allocate.
pub(crate) fn construct_module(klass: Value) -> RubyResult<Value> {
    create_module(klass.to_bits() as *mut c_void, crate::object::MODULE)
}

/// Sets the module's own name (not its full path).
pub(crate) fn set_module_name_bytes(module: *mut c_void, name: &[u8]) {
    if let Some(module) = module_object(module) {
        module.set_name(name);
    }
}

/// Sets the module's own name (not its full path).
pub(crate) fn set_module_name(module: *mut c_void, name: &core::ffi::CStr) {
    set_module_name_bytes(module, name.to_bytes());
}

/// Points the module's ancestor chain at `next`, for wiring the core class
/// tree at startup.
pub(crate) fn set_chain_super(module: *mut c_void, next: *mut c_void) {
    if let Some(module) = module_object(module) {
        unsafe { (*module.ancestry()).next = next };
        crate::constant::invalidate_cache();
    }
}

/// Includes `source` in `receiver` unless it is already an ancestor.
pub(crate) fn splice_mixin(receiver: *mut c_void, source: *mut c_void) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    let outcome = nat_rust_splice_mixin(receiver, source, false);
    // A failed allocation can leave earlier nodes in the chain.
    nat_rust_increment_method_cache_version();
    outcome.map(|_| ())
}
