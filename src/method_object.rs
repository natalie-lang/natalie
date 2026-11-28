use crate::{value::nat_rust_send_missing, Status, Value};
use core::ffi::c_void;

/// # Safety
///
/// The bound receiver, method, environment, argument frame and any supplied
/// block or missing-method symbol must stay live across dispatch. Both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_call_bound_method(
    env: *mut c_void,
    receiver: Value,
    method: *const c_void,
    missing_name: *mut c_void,
    args: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if missing_name.is_null() {
        unsafe { crate::method::nat_rust_invoke_bound_method(env, receiver, method, args, block, native_exception, payload) }
    } else {
        unsafe { nat_rust_send_missing(env, receiver, missing_name, args, block, core::ptr::null_mut(), native_exception, payload) }
    }
}

#[repr(C)]
struct MethodParts {
    receiver: Value,
    module_or_class: Value,
    owner: Value,
    method: *const c_void,
    original: *const c_void,
    missing_name: *mut c_void,
    arity: i32,
}

extern "C" {
    fn nat_rust_module_inspect_string(module: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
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
    method: *const c_void,
    receiver: Value,
    module_or_class: Value,
    missing_name: *mut c_void,
}

const METHOD_DATA_OFFSET: usize = 48;
const METHOD_OBJECT_SIZE: usize = METHOD_DATA_OFFSET + core::mem::size_of::<MethodData>();

fn method_data(object: Value) -> *mut MethodData {
    (object.to_bits() as *mut u8).wrapping_add(METHOD_DATA_OFFSET).cast()
}

fn allocate_method_object(builtin: crate::object::BuiltinClass, kind: core::ffi::c_int, data: MethodData, ne: *mut c_void) -> crate::RubyResult<Value> {
    let klass = unsafe { crate::object::nat_rust_builtin_class(builtin) };
    let cell = crate::object::allocate_object(klass, kind, METHOD_OBJECT_SIZE, ne)?;
    let object = Value::from_bits(cell as u64);
    unsafe { method_data(object).write(data) };
    Ok(object)
}

/// A new Method bound to `receiver`, with the missing method's name when it
/// came from respond_to_missing?.
pub(crate) fn new_method_object(receiver: Value, method: *const c_void, missing_name: *mut c_void, ne: *mut c_void) -> crate::RubyResult<Value> {
    let data = MethodData { method, receiver, module_or_class: Value::NIL, missing_name };
    allocate_method_object(crate::object::BuiltinClass::Method, METHOD, data, ne)
}

pub(crate) fn new_unbound_method(module: Value, method: *const c_void, ne: *mut c_void) -> crate::RubyResult<Value> {
    let data = MethodData { method, receiver: Value::NIL, module_or_class: module, missing_name: core::ptr::null_mut() };
    allocate_method_object(crate::object::BuiltinClass::UnboundMethod, UNBOUND_METHOD, data, ne)
}

/// A copy of an UnboundMethod, for dup and clone.
///
/// # Safety
///
/// `source` must be a live UnboundMethod and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_unbound_method(_: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = unsafe { method_data(source).read() };
    unsafe { crate::write_value_outcome(new_unbound_method(data.module_or_class, data.method, native_exception), payload) }
}

/// The Method behind a Method or UnboundMethod object.
///
/// # Safety
///
/// `object` must be a live Method or UnboundMethod.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_object_method(object: Value) -> *const c_void {
    unsafe { (*method_data(object)).method }
}

/// The receiver a Method object is bound to.
///
/// # Safety
///
/// `object` must be a live Method.
#[no_mangle]
unsafe extern "C" fn nat_rust_method_object_receiver(object: Value) -> Value {
    unsafe { (*method_data(object)).receiver }
}

/// Calls a Method object, for Method#to_proc blocks.
///
/// # Safety
///
/// The environment, Method object, argument frame, and block must stay live
/// across the call, and the outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_call_method_object(
    env: *mut c_void, object: Value, args: *mut c_void, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let data = unsafe { method_data(object).read() };
    unsafe { nat_rust_call_bound_method(env, data.receiver, data.method, data.missing_name, args, block, native_exception, payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = unsafe { method_data(Value::from_bits(object as u64)).read() };
    let values = [Value::from_bits(data.method as u64), data.receiver, data.module_or_class, Value::from_bits(data.missing_name as u64)];
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        let status = unsafe { crate::nat_rust_visit_value(visitor, value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

fn parts(object: Value) -> MethodParts {
    let data = unsafe { method_data(object).read() };
    let mut owner = Value::NIL;
    let mut original = core::ptr::null();
    let arity = unsafe { crate::method::nat_rust_method_info(data.method, &mut owner, &mut original) };
    MethodParts {
        receiver: data.receiver,
        module_or_class: data.module_or_class,
        owner,
        method: data.method,
        original,
        missing_name: data.missing_name,
        arity,
    }
}

fn value_type(value: Value) -> core::ffi::c_int {
    unsafe { crate::object::nat_rust_value_type(value) }
}

fn outcome(call: impl FnOnce(*mut u64) -> Status) -> crate::RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn call_method(env: *mut c_void, method: Value, args: *mut c_void, block: *mut c_void, ne: *mut c_void) -> crate::RubyResult<Value> {
    let parts = parts(method);
    outcome(|p| unsafe { nat_rust_call_bound_method(env, parts.receiver, parts.method, parts.missing_name, args, block, ne, p) })
}

fn bind_method(env: *mut c_void, unbound: Value, receiver: Value, ne: *mut c_void) -> crate::RubyResult<Value> {
    let parts = parts(unbound);
    if value_type(parts.owner) == crate::object::CLASS && !unsafe { crate::object::nat_rust_value_is_a(receiver, parts.owner) } {
        let message = crate::format_start(c"bind argument must be an instance of ", ne)?;
        let name = outcome(|p| unsafe { nat_rust_module_inspect_string(parts.owner, ne, p) })?;
        crate::send_with_arguments(env, message, c"<<", &[name], ne)?;
        let class = crate::top_level_constant(env, c"TypeError", ne)?;
        let exception = crate::send_with_arguments(env, class, c"new", &[message], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    new_method_object(receiver, parts.method, core::ptr::null_mut(), ne)
}

// The body of a Method#to_proc lambda, whose closure holds the Method.
unsafe extern "C" fn run_method_proc(
    env: *mut c_void, _receiver: Value, args: *mut c_void, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let object = unsafe { crate::block::closure_value(env, 0) };
    unsafe { nat_rust_call_method_object(env, object, args, block, native_exception, payload) }
}

crate::rust_method::rust_method!(nat_rust_method_to_proc, |_, method, _, _, _, ne| {
    let data = unsafe { method_data(method).read() };
    let callee = data.method;
    let closure = crate::block::closure_env(&[method]);
    unsafe {
        crate::env::set_env_lexical_scope(closure, crate::method::method_lexical_scope(callee));
        let (file, line) = crate::method::method_location(callee);
        if !file.is_null() {
            crate::env::set_location(closure, file, line);
        }
    }
    let arity = unsafe { crate::method::method_arity(callee) };
    let parameters = unsafe { crate::method::nat_rust_method_descriptors(callee) };
    let block = unsafe { crate::block::checked_block(data.receiver, closure, run_method_proc, arity, false, parameters.cast()) };
    unsafe { crate::block::set_block_type(block, crate::block::METHOD_PROC_BLOCK) };
    crate::proc_object::new_proc(block, 0, ne)
});
crate::rust_method::rust_method!(nat_rust_method_call_method, |env, method, args, _, block, ne| {
    call_method(env, method, args.frame().cast_mut(), block, ne)
});
crate::rust_method::rust_method!(nat_rust_method_object_eq, |_, method, args, _, _, _| {
    let other = args.get(0);
    if value_type(other) != METHOD {
        return Ok(Value::from_bool(false));
    }
    let (left, right) = (parts(method), parts(other));
    let same_method = left.method == right.method || (!left.original.is_null() && left.original == right.method);
    Ok(Value::from_bool(left.receiver.to_bits() == right.receiver.to_bits() && same_method))
});
crate::rust_method::rust_method!(nat_rust_method_object_owner, |_, method, _, _, _, _| Ok(parts(method).owner));
crate::rust_method::rust_method!(nat_rust_method_object_arity, |_, method, _, _, _, _| Ok(Value::from_fixnum(parts(method).arity as i64)));
crate::rust_method::rust_method!(nat_rust_method_object_name_method, |_, method, _, _, _, ne| outcome(|p| unsafe { crate::method::nat_rust_method_symbol(parts(method).method, ne, p) }));
crate::rust_method::rust_method!(nat_rust_unbound_method_eq, |_, method, args, _, _, _| {
    let other = args.get(0);
    if value_type(other) != UNBOUND_METHOD {
        return Ok(Value::from_bool(false));
    }
    let (left, right) = (parts(method), parts(other));
    Ok(Value::from_bool(left.module_or_class.to_bits() == right.module_or_class.to_bits() && left.method == right.method))
});
crate::rust_method::rust_method!(nat_rust_unbound_method_bind, |env, method, args, _, _, ne| bind_method(env, method, args.get(0), ne));
crate::rust_method::rust_method!(nat_rust_unbound_method_bind_call, |env, method, args, _, block, ne| {
    let frame = args.frame().cast_mut();
    let receiver = unsafe { crate::args::shift_native_argument(frame) };
    let bound = bind_method(env, method, receiver, ne)?;
    call_method(env, bound, frame, block, ne)
});

const METHOD_NAME: u8 = 0;
const METHOD_ORIGINAL_NAME: u8 = 1;
const METHOD_FILE: u8 = 2;

fn method_text(method: *const c_void, kind: u8, ne: *mut c_void) -> crate::RubyResult<Value> {
    outcome(|p| unsafe { crate::method::nat_rust_method_text(method, kind, ne, p) })
}

fn module_name(module: Value, ne: *mut c_void) -> crate::RubyResult<Value> {
    outcome(|p| unsafe { nat_rust_module_inspect_string(module, ne, p) })
}

fn joined(env: *mut c_void, parts: &[Value], ne: *mut c_void) -> crate::RubyResult<Value> {
    let text = crate::format_start(c"", ne)?;
    let mut index = 0;
    while let Some(&part) = parts.get(index) {
        let piece = crate::send_with_arguments(env, part, c"to_s", &[], ne)?;
        crate::send_with_arguments(env, text, c"<<", &[piece], ne)?;
        index = index.wrapping_add(1);
    }
    Ok(text)
}

crate::rust_method::rust_method!(nat_rust_method_object_hash, |_, method, _, _, _, ne| {
    let name = method_text(parts(method).method, METHOD_ORIGINAL_NAME, ne)?;
    let pointer = name.to_bits() as *mut c_void;
    let digest = unsafe { crate::kernel_module::djb2(crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) };
    Ok(Value::from_fixnum(digest as i64))
});
crate::rust_method::rust_method!(nat_rust_method_object_source_location, |_, method, _, _, _, ne| {
    let parts = parts(method);
    let source = if parts.original.is_null() { parts.method } else { parts.original };
    let file = method_text(source, METHOD_FILE, ne)?;
    if file.is_nil() {
        return Ok(Value::NIL);
    }
    let line = Value::from_fixnum(unsafe { crate::method::nat_rust_method_line(source) } as i64);
    let (handle, result) = crate::array_object::ArrayHandle::create(2, ne)?;
    let _lock = crate::gc::GcLock::new();
    unsafe {
        handle.push_locked(file);
        handle.push_locked(line);
    }
    Ok(result)
});
crate::rust_method::rust_method!(nat_rust_method_object_inspect, |env, method, _, _, _, ne| {
    let parts = parts(method);
    let name = if parts.missing_name.is_null() {
        method_text(parts.method, METHOD_NAME, ne)?
    } else {
        Value::from_bits(parts.missing_name as u64)
    };
    let (mut is_class, mut is_singleton) = (false, false);
    unsafe { crate::method::nat_rust_method_body_owner(parts.method.cast_mut(), &mut is_class, &mut is_singleton) };
    if is_singleton {
        let receiver = crate::send_with_arguments(env, parts.receiver, c"inspect", &[], ne)?;
        return joined(env, &[crate::format_start(c"#<Method: ", ne)?, receiver, crate::format_start(c".", ne)?, name, crate::format_start(c"(*)>", ne)?], ne);
    }
    let owner = module_name(parts.owner, ne)?;
    joined(env, &[crate::format_start(c"#<Method: ", ne)?, owner, crate::format_start(c"#", ne)?, name, crate::format_start(c"(*)>", ne)?], ne)
});
crate::rust_method::rust_method!(nat_rust_unbound_method_inspect, |env, method, _, _, _, ne| {
    let parts = parts(method);
    let name = method_text(parts.method, METHOD_NAME, ne)?;
    let owner = module_name(parts.owner, ne)?;
    if parts.owner.to_bits() != parts.module_or_class.to_bits() {
        let module = module_name(parts.module_or_class, ne)?;
        return joined(
            env,
            &[crate::format_start(c"#<UnboundMethod: ", ne)?, module, crate::format_start(c"(", ne)?, owner, crate::format_start(c")#", ne)?, name, crate::format_start(c"(*)>", ne)?],
            ne,
        );
    }
    joined(env, &[crate::format_start(c"#<UnboundMethod: ", ne)?, owner, crate::format_start(c"#", ne)?, name, crate::format_start(c"(*)>", ne)?], ne)
});
crate::rust_method::rust_method!(nat_rust_method_object_unbind, |_, method, _, _, _, ne| {
    let parts = parts(method);
    let module = crate::object::singleton_or_class(parts.receiver);
    new_unbound_method(module, parts.method, ne)
});

pub(crate) fn parameters_array(
    descriptors: *const crate::method::ParamDescriptor, arity: i32, as_proc: bool, ne: *mut c_void,
) -> crate::RubyResult<Value> {
    let (_, array) = crate::array_object::ArrayHandle::create(0, ne)?;
    let mut detail = 0;
    let status = unsafe { crate::method::nat_rust_method_parameters(descriptors, arity, as_proc, array.to_bits() as *mut c_void, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    Ok(array)
}

pub(crate) fn block_parameters(block: *const c_void, arity: i32, as_proc: bool, ne: *mut c_void) -> crate::RubyResult<Value> {
    parameters_array(unsafe { crate::block::nat_rust_block_descriptors(block) }, arity, as_proc, ne)
}

crate::rust_method::rust_method!(nat_rust_method_object_parameters, |_, method, _, _, _, ne| {
    let parts = parts(method);
    parameters_array(unsafe { crate::method::nat_rust_method_descriptors(parts.method) }, parts.arity, false, ne)
});
