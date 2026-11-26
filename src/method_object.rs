use crate::{value::nat_rust_send_missing, Status, Value};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_invoke_bound_method(
        env: *mut c_void,
        receiver: Value,
        method: *const c_void,
        args: *mut c_void,
        block: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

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
        unsafe { nat_rust_invoke_bound_method(env, receiver, method, args, block, native_exception, payload) }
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
    fn nat_rust_method_object_parts(object: Value, parts: *mut MethodParts);
    fn nat_rust_method_object_name(object: Value) -> Value;
    fn nat_rust_method_object_create(receiver: Value, method: *const c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_args_shift_first(env: *mut c_void, args: *mut c_void) -> Value;
    fn nat_rust_module_inspect_string(module: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

const METHOD: core::ffi::c_int = 23;
const UNBOUND_METHOD: core::ffi::c_int = 40;

fn parts(object: Value) -> MethodParts {
    let mut parts = MethodParts {
        receiver: Value::NIL,
        module_or_class: Value::NIL,
        owner: Value::NIL,
        method: core::ptr::null(),
        original: core::ptr::null(),
        missing_name: core::ptr::null_mut(),
        arity: 0,
    };
    unsafe { nat_rust_method_object_parts(object, &mut parts) };
    parts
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
    outcome(|p| unsafe { nat_rust_method_object_create(receiver, parts.method, ne, p) })
}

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
crate::rust_method::rust_method!(nat_rust_method_object_name_method, |_, method, _, _, _, _| Ok(unsafe { nat_rust_method_object_name(method) }));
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
    let receiver = unsafe { nat_rust_args_shift_first(env, frame) };
    let bound = bind_method(env, method, receiver, ne)?;
    call_method(env, bound, frame, block, ne)
});
