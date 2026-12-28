use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{Status, Value};
use core::ffi::c_void;

pub(crate) fn nat_rust_call_bound_method(
    env: crate::env::EnvRef,
    receiver: Value,
    method: crate::method::MethodRef,
    missing_name: Option<crate::symbol_object::SymbolRef>,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    match missing_name {
        None => crate::method::nat_rust_invoke_bound_method(env, receiver, method, args, block, payload),
        Some(name) => crate::value::send_missing(env, receiver, name, args, block, None, payload),
    }
}

#[repr(C)]
struct MethodParts {
    receiver: Value,
    module_or_class: Value,
    owner: Value,
    method: crate::method::MethodRef,
    original: Option<crate::method::MethodRef>,
    missing_name: Option<crate::symbol_object::SymbolRef>,
    arity: i32,
}

const METHOD: core::ffi::c_int = 23;
const UNBOUND_METHOD: core::ffi::c_int = 40;

// A Method or UnboundMethod is an object header followed by this data. Rust
// lays the object out itself; there's no C++ class. A Method has a receiver
// and, when it came from respond_to_missing?, the missing method's name; an
// UnboundMethod has the module it came from.
#[repr(C)]
#[derive(Clone, Copy)]
struct MethodData {
    method: crate::method::MethodRef,
    receiver: Value,
    module_or_class: Value,
    missing_name: Option<crate::symbol_object::SymbolRef>,
}

#[repr(C)]
struct MethodObject {
    base: crate::object::RObject,
    data: MethodData,
}

unsafe impl crate::object::ObjectType for MethodObject {
    const TYPE: core::ffi::c_int = crate::object::METHOD;
}

const _: () = assert!(core::mem::offset_of!(MethodObject, data) == 48);
const METHOD_OBJECT_SIZE: usize = core::mem::size_of::<MethodObject>();

fn method_data(object: Value) -> MethodData {
    let Some(object) =
        crate::object::Gc::<MethodObject>::from_value_of_types(object, &[crate::object::METHOD, crate::object::UNBOUND_METHOD])
    else {
        crate::abort()
    };
    unsafe { (*object.as_ptr()).data }
}

fn allocate_method_object(builtin: crate::object::BuiltinClass, kind: core::ffi::c_int, data: MethodData) -> crate::RubyResult<Value> {
    let klass = crate::object::nat_rust_builtin_class(builtin);
    let cell = crate::object::allocate_object(klass, kind, METHOD_OBJECT_SIZE)?;
    let object = Value::from_bits(cell as u64);
    unsafe { core::ptr::addr_of_mut!((*cell.cast::<MethodObject>()).data).write(data) };
    Ok(object)
}

/// A new Method bound to `receiver`, with the missing method's name when it
/// came from respond_to_missing?.
pub(crate) fn new_method_object(
    receiver: Value,
    method: crate::method::MethodRef,
    missing_name: Option<crate::symbol_object::SymbolRef>,
) -> crate::RubyResult<Value> {
    let data = MethodData { method, receiver, module_or_class: Value::NIL, missing_name };
    allocate_method_object(crate::object::BuiltinClass::Method, METHOD, data)
}

pub(crate) fn new_unbound_method(module: Value, method: crate::method::MethodRef) -> crate::RubyResult<Value> {
    let data = MethodData { method, receiver: Value::NIL, module_or_class: module, missing_name: None };
    allocate_method_object(crate::object::BuiltinClass::UnboundMethod, UNBOUND_METHOD, data)
}

/// A copy of an UnboundMethod, for dup and clone.
pub(crate) fn copy_unbound_method(_: crate::env::EnvRef, source: Value) -> crate::RubyResult<Value> {
    let data = method_data(source);
    allocate_method_object(crate::object::BuiltinClass::UnboundMethod, UNBOUND_METHOD, data)
}

/// The Method behind a Method or UnboundMethod object.
pub(crate) fn nat_rust_method_object_method(object: Value) -> crate::method::MethodRef {
    method_data(object).method
}

/// Calls a Method object, for Method#to_proc blocks.
fn nat_rust_call_method_object(
    env: crate::env::EnvRef,
    object: Value,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let data = method_data(object);
    nat_rust_call_bound_method(env, data.receiver, data.method, data.missing_name, args, block, payload)
}

/// # Safety
///
/// `object` is a live Method or UnboundMethod cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let data = method_data(Value::from_bits(object as u64));
    let values = [
        Value::from_bits(data.method.as_void() as u64),
        data.receiver,
        data.module_or_class,
        data.missing_name.map_or(Value::from_bits(0), |name| name.value()),
    ];
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        unsafe { crate::nat_rust_visit_value(visitor, value) };
        index = index.wrapping_add(1);
    }
}

fn parts(object: Value) -> MethodParts {
    let data = method_data(object);
    let (arity, owner, original) = crate::method::method_info(data.method);
    MethodParts {
        receiver: data.receiver,
        module_or_class: data.module_or_class,
        owner,
        method: data.method,
        original,
        missing_name: data.missing_name,
        arity: if data.missing_name.is_some() { -1 } else { arity },
    }
}

fn value_type(value: Value) -> core::ffi::c_int {
    crate::object::type_of(value)
}

fn outcome(call: impl FnOnce(&mut u64) -> Status) -> crate::RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn call_method(
    env: crate::env::EnvRef,
    method: Value,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
) -> crate::RubyResult<Value> {
    let parts = parts(method);
    outcome(|p| nat_rust_call_bound_method(env, parts.receiver, parts.method, parts.missing_name, args, block, p))
}

fn bind_method(env: crate::env::EnvRef, unbound: Value, receiver: Value) -> crate::RubyResult<Value> {
    let parts = parts(unbound);
    if value_type(parts.owner) == crate::object::CLASS && !crate::object::value_is_a(receiver, parts.owner) {
        let message = crate::format_start(c"bind argument must be an instance of ")?;
        let name = crate::module_object::nat_rust_module_inspect_string(parts.owner)?;
        crate::send_with_arguments(env, message, c"<<", &[name])?;
        let class = crate::top_level_constant(env, c"TypeError")?;
        let exception = crate::send_with_arguments(env, class, c"new", &[message])?;
        return crate::env::raise_exception(env, exception);
    }
    new_method_object(receiver, parts.method, parts.missing_name)
}

/// The body of a Method#to_proc lambda, whose closure holds the Method.
///
/// # Safety
///
/// `env` is the frame of a Method#to_proc block, so its closure's local 0
/// holds the Method. `args` points to a live native argument frame and `block`
/// (if any) is live.
unsafe extern "C" fn run_method_proc(
    env: crate::env::EnvRef,
    _receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let object = crate::block::closure_value(env, 0);
    unsafe { nat_rust_call_method_object(env, object, crate::args::frame(args), block, payload) }
}

crate::rust_method::rust_method!(nat_rust_method_to_proc, |_, method, _, _, _| {
    let data = method_data(method);
    let callee = data.method;
    let closure = crate::block::closure_env(&[method]);
    unsafe {
        crate::env::set_env_lexical_scope(closure, crate::method::method_lexical_scope(callee));
        let (file, line) = crate::method::method_location(callee);
        if !file.is_null() {
            // The closure holds the Method, whose method owns `file` (a
            // NUL-terminated buffer that never changes).
            crate::env::set_location(closure, file, line);
        }
    }
    let arity = crate::method::method_arity(callee);
    let parameters = crate::method::nat_rust_method_descriptors(callee);
    let block = unsafe { crate::block::checked_block(data.receiver, closure, run_method_proc, arity, parameters.cast()) };
    crate::block::set_block_type(block, crate::block::METHOD_PROC_BLOCK);
    crate::proc_object::new_proc(Some(block))
});
crate::rust_method::rust_method!(nat_rust_method_call_method, |env, method, args, _, block| {
    args.with_native(|frame| call_method(env, method, frame, block.cell()))
});
crate::rust_method::rust_method!(nat_rust_method_object_eq, |_, method, args, _, _| {
    let other = args.get(0);
    if value_type(other) != METHOD {
        return Ok(Value::from_bool(false));
    }
    let (left, right) = (parts(method), parts(other));
    let same_method = left.method == right.method
        || left.original == Some(right.method)
        || (left.owner.to_bits() == right.owner.to_bits() && crate::c_extension::same_method(left.method, right.method));
    Ok(Value::from_bool(left.receiver.to_bits() == right.receiver.to_bits() && same_method))
});
crate::rust_method::rust_method!(nat_rust_method_object_owner, |_, method, _, _, _| Ok(parts(method).owner));
crate::rust_method::rust_method!(nat_rust_method_object_receiver, |_, method, _, _, _| Ok(method_data(method).receiver));
crate::rust_method::rust_method!(nat_rust_method_object_arity, |_, method, _, _, _| Ok(Value::from_fixnum(parts(method).arity as i64)));
crate::rust_method::rust_method!(nat_rust_method_object_name_method, |_, method, _, _, _| {
    let parts = parts(method);
    match parts.missing_name {
        Some(name) => Ok(name.value()),
        None => crate::method::nat_rust_method_symbol(parts.method),
    }
});
crate::rust_method::rust_method!(nat_rust_unbound_method_eq, |_, method, args, _, _| {
    let other = args.get(0);
    if value_type(other) != UNBOUND_METHOD {
        return Ok(Value::from_bool(false));
    }
    let (left, right) = (parts(method), parts(other));
    if left.module_or_class.to_bits() != right.module_or_class.to_bits() {
        return Ok(Value::from_bool(false));
    }
    let left_method = crate::method::nat_rust_root_method(left.method);
    let right_method = crate::method::nat_rust_root_method(right.method);
    Ok(Value::from_bool(
        left_method == right_method
            || (left.owner.to_bits() == right.owner.to_bits() && crate::c_extension::same_method(left_method, right_method)),
    ))
});
crate::rust_method::rust_method!(nat_rust_unbound_method_bind, |env, method, args, _, _| bind_method(env, method, args.get(0)));
crate::rust_method::rust_method!(nat_rust_unbound_method_bind_call, |env, method, args, _, block| {
    args.with_native(|frame| {
        let bound = bind_method(env, method, frame.shift())?;
        call_method(env, bound, frame, block.cell())
    })
});

const METHOD_NAME: u8 = 0;
const METHOD_ORIGINAL_NAME: u8 = 1;
const METHOD_FILE: u8 = 2;

fn method_text(method: crate::method::MethodRef, kind: u8) -> crate::RubyResult<Value> {
    crate::method::nat_rust_method_text(method, kind)
}

fn module_name(module: Value) -> crate::RubyResult<Value> {
    crate::module_object::nat_rust_module_inspect_string(module)
}

fn joined(env: crate::env::EnvRef, parts: &[Value]) -> crate::RubyResult<Value> {
    let text = crate::format_start(c"")?;
    let mut index = 0;
    while let Some(&part) = parts.get(index) {
        let piece = crate::send_with_arguments(env, part, c"to_s", &[])?;
        crate::send_with_arguments(env, text, c"<<", &[piece])?;
        index = index.wrapping_add(1);
    }
    Ok(text)
}

crate::rust_method::rust_method!(nat_rust_method_object_hash, |_, method, _, _, _| {
    let name = method_text(parts(method).method, METHOD_ORIGINAL_NAME)?;
    let pointer = name.to_bits() as *mut c_void;
    let digest = crate::string_object::with_string_bytes(pointer, crate::kernel_module::djb2);
    Ok(Value::from_fixnum(digest as i64))
});
pub(crate) fn source_range(method: Value) -> Option<&'static crate::env::SourceRange> {
    let parts = parts(method);
    if parts.missing_name.is_some() {
        return None;
    }
    crate::method::method_source_range(parts.original.unwrap_or(parts.method))
}

crate::rust_method::rust_method!(nat_rust_method_object_source_range, |env, method, _, _, _| {
    crate::proc_object::new_source_range(env, source_range(method))
});

crate::rust_method::rust_method!(nat_rust_method_object_source_location, |_, method, _, _, _| {
    let parts = parts(method);
    if parts.missing_name.is_some() {
        return Ok(Value::NIL);
    }
    let source = parts.original.unwrap_or(parts.method);
    let file = method_text(source, METHOD_FILE)?;
    if file.is_nil() {
        return Ok(Value::NIL);
    }
    let line = Value::from_fixnum(crate::method::nat_rust_method_line(source) as i64);
    let (handle, result) = Gc::<ArrayObject>::create(2)?;
    let _lock = crate::gc::GcLock::new();
    handle.push(file);
    handle.push(line);
    Ok(result)
});
crate::rust_method::rust_method!(nat_rust_method_object_inspect, |env, method, _, _, _| {
    let parts = parts(method);
    let name = match parts.missing_name {
        None => method_text(parts.method, METHOD_NAME)?,
        Some(name) => name.value(),
    };
    let (mut is_class, mut is_singleton) = (false, false);
    crate::method::nat_rust_method_body_owner(parts.method, &mut is_class, &mut is_singleton);
    if is_singleton {
        let receiver = crate::send_with_arguments(env, parts.receiver, c"inspect", &[])?;
        return joined(
            env,
            &[crate::format_start(c"#<Method: ")?, receiver, crate::format_start(c".")?, name, crate::format_start(c"(*)>")?],
        );
    }
    let owner = module_name(parts.owner)?;
    joined(env, &[crate::format_start(c"#<Method: ")?, owner, crate::format_start(c"#")?, name, crate::format_start(c"(*)>")?])
});
crate::rust_method::rust_method!(nat_rust_unbound_method_inspect, |env, method, _, _, _| {
    let parts = parts(method);
    let name = method_text(parts.method, METHOD_NAME)?;
    let owner = module_name(parts.owner)?;
    if parts.owner.to_bits() != parts.module_or_class.to_bits() {
        let module = module_name(parts.module_or_class)?;
        return joined(
            env,
            &[
                crate::format_start(c"#<UnboundMethod: ")?,
                module,
                crate::format_start(c"(")?,
                owner,
                crate::format_start(c")#")?,
                name,
                crate::format_start(c"(*)>")?,
            ],
        );
    }
    joined(env, &[crate::format_start(c"#<UnboundMethod: ")?, owner, crate::format_start(c"#")?, name, crate::format_start(c"(*)>")?])
});
crate::rust_method::rust_method!(nat_rust_method_object_unbind, |_, method, _, _, _| {
    let parts = parts(method);
    let data = MethodData {
        method: parts.method,
        receiver: Value::NIL,
        module_or_class: crate::object::singleton_or_class(parts.receiver),
        missing_name: parts.missing_name,
    };
    allocate_method_object(crate::object::BuiltinClass::UnboundMethod, UNBOUND_METHOD, data)
});

/// # Safety
///
/// `descriptors` is null or static parameter descriptors.
pub(crate) unsafe fn parameters_array(
    descriptors: *const crate::method::ParamDescriptor,
    arity: i32,
    as_proc: bool,
) -> crate::RubyResult<Value> {
    let (handle, array) = Gc::<ArrayObject>::create(0)?;
    unsafe { crate::method::nat_rust_method_parameters(descriptors, arity, as_proc, handle) }?;
    Ok(array)
}

pub(crate) fn block_parameters(block: Option<crate::block::BlockRef>, arity: i32, as_proc: bool) -> crate::RubyResult<Value> {
    unsafe { parameters_array(block.map_or(core::ptr::null(), crate::block::nat_rust_block_descriptors), arity, as_proc) }
}

crate::rust_method::rust_method!(nat_rust_method_object_parameters, |_, method, _, _, _| {
    let parts = parts(method);
    let descriptors =
        if parts.missing_name.is_some() { core::ptr::null() } else { crate::method::nat_rust_method_descriptors(parts.method) };
    unsafe { parameters_array(descriptors, parts.arity, false) }
});
