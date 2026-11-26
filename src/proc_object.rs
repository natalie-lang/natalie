use crate::{exception_object::matches_jump, method::nat_rust_method_exit_value, RubyResult, Status, Value};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_proc_run_block(
        env: *mut c_void,
        body: *mut c_void,
        args: *mut c_void,
        passed_block: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The environment, body, argument frame and any passed block must stay
/// live across callbacks. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_call_proc(
    env: *mut c_void,
    body: *mut c_void,
    args: *mut c_void,
    passed_block: *mut c_void,
    jump_target: i64,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let status = unsafe {
        nat_rust_proc_run_block(env, body, args, passed_block, native_exception, payload)
    };
    if jump_target != 0 && matches!(status, Status::RubyException) {
        let exception = unsafe { *payload };
        if unsafe { matches_jump(exception, jump_target) } {
            return unsafe { nat_rust_method_exit_value(env, exception, native_exception, payload) };
        }
    }
    status
}

#[repr(C)]
struct ProcParts {
    block: *mut c_void,
    break_point: i64,
    file: *const core::ffi::c_char,
    line: usize,
    self_value: Value,
    arity: i32,
    lambda: bool,
}

extern "C" {
    fn nat_rust_proc_parts(proc: Value, parts: *mut ProcParts);
    fn nat_rust_proc_from_block(block: *mut c_void, lambda: bool, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_module_inspect_string(module: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn strlen(text: *const core::ffi::c_char) -> usize;
}

fn parts(proc: Value) -> ProcParts {
    let mut parts = ProcParts {
        block: core::ptr::null_mut(),
        break_point: 0,
        file: core::ptr::null(),
        line: 0,
        self_value: Value::NIL,
        arity: 0,
        lambda: false,
    };
    unsafe { nat_rust_proc_parts(proc, &mut parts) };
    parts
}

fn outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn is_proc(value: Value) -> bool {
    let value_type = unsafe { crate::object::nat_rust_value_type(value) };
    value_type == crate::object::PROC
}

fn file_text(file: *const core::ffi::c_char, ne: *mut c_void) -> RubyResult<Value> {
    let length = unsafe { strlen(file) };
    crate::string_object::string_from_bytes(file.cast(), length, unsafe { crate::string_object::nat_rust_binary_encoding() }, ne)
}

fn append(env: *mut c_void, text: Value, part: Value, ne: *mut c_void) -> RubyResult<()> {
    let piece = crate::send_with_arguments(env, part, c"to_s", &[], ne)?;
    crate::send_with_arguments(env, text, c"<<", &[piece], ne)?;
    Ok(())
}

pub(crate) fn proc_from_block(block: *mut c_void, lambda: bool, ne: *mut c_void) -> RubyResult<Value> {
    outcome(|p| unsafe { nat_rust_proc_from_block(block, lambda, ne, p) })
}

crate::rust_method::rust_method!(nat_rust_proc_call_method, |env, proc, args, _, block, ne| {
    let parts = parts(proc);
    let target = if parts.lambda { parts.break_point } else { 0 };
    outcome(|p| unsafe { nat_rust_call_proc(env, parts.block, args.frame().cast_mut(), block, target, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_proc_lambda_p, |_, proc, _, _, _, _| Ok(Value::from_bool(parts(proc).lambda)));
crate::rust_method::rust_method!(nat_rust_proc_arity, |_, proc, _, _, _, _| Ok(Value::from_fixnum(parts(proc).arity as i64)));
crate::rust_method::rust_method!(nat_rust_proc_to_proc, |_, proc, _, _, _, _| Ok(proc));
crate::rust_method::rust_method!(nat_rust_proc_eq, |_, proc, args, _, _, _| {
    let other = args.get(0);
    Ok(Value::from_bool(is_proc(other) && parts(other).block == parts(proc).block))
});
crate::rust_method::rust_method!(nat_rust_proc_source_location, |_, proc, _, _, _, ne| {
    let parts = parts(proc);
    if parts.file.is_null() {
        return Ok(Value::NIL);
    }
    let file = file_text(parts.file, ne)?;
    let (handle, result) = crate::array_object::ArrayHandle::create(2, ne)?;
    let _lock = crate::gc::GcLock::new();
    unsafe {
        handle.push_locked(file);
        handle.push_locked(Value::from_fixnum(parts.line as i64));
    }
    Ok(result)
});
crate::rust_method::rust_method!(nat_rust_proc_to_s, |env, proc, _, _, _, ne| {
    let parts = parts(proc);
    let class_name = outcome(|p| unsafe { nat_rust_module_inspect_string(crate::object::real_class(proc), ne, p) })?;
    let text = crate::string_object::string_from_bytes(b"#<".as_ptr(), 2, unsafe { crate::string_object::nat_rust_binary_encoding() }, ne)?;
    append(env, text, class_name, ne)?;
    append(env, text, crate::format_start(c":", ne)?, ne)?;
    append(env, text, crate::kernel_module::hex_text(proc.to_bits(), ne)?, ne)?;
    if !parts.file.is_null() {
        append(env, text, crate::format_start(c" ", ne)?, ne)?;
        append(env, text, file_text(parts.file, ne)?, ne)?;
        append(env, text, crate::format_start(c":", ne)?, ne)?;
        append(env, text, Value::from_fixnum(parts.line as i64), ne)?;
    }
    if parts.lambda {
        append(env, text, crate::format_start(c" (lambda)", ne)?, ne)?;
    }
    if unsafe { crate::object::nat_rust_value_type(parts.self_value) } == crate::object::SYMBOL {
        append(env, text, crate::format_start(c" (&:", ne)?, ne)?;
        append(env, text, parts.self_value, ne)?;
        append(env, text, crate::format_start(c")", ne)?, ne)?;
    }
    append(env, text, crate::format_start(c">", ne)?, ne)?;
    Ok(text)
});

crate::rust_method::rust_method!(nat_rust_proc_parameters, |_, proc, _, keywords, _, ne| {
    let parts = parts(proc);
    if parts.block.is_null() {
        return Ok(crate::array_object::ArrayHandle::create(0, ne)?.1);
    }
    let mut as_proc = !parts.lambda;
    if let Some(lambda) = keywords.get(0) {
        if !lambda.is_nil() {
            as_proc = !lambda.is_truthy();
        }
    }
    crate::method_object::block_parameters(parts.block, parts.arity, as_proc, ne)
});

crate::rust_method::rust_method!(nat_rust_proc_initialize, |_, proc, _, _, block, _| {
    extern "C" {
        fn nat_rust_proc_set_block(proc: Value, block: *mut c_void);
    }
    unsafe { nat_rust_proc_set_block(proc, block) };
    Ok(proc)
});
