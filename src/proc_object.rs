use crate::{exception_object::matches_jump, method::nat_rust_method_exit_value, RubyResult, Status, Value};
use core::ffi::c_void;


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
        crate::block::nat_rust_run_block_checked(body, env, args, passed_block, Value::NIL, false, native_exception, payload)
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

// A Proc is an object header followed by this data. Rust lays the object
// out itself; there's no C++ class.
#[repr(C)]
struct ProcData {
    block: *mut c_void,
    break_point: i64,
}

const PROC_DATA_OFFSET: usize = 48;
const PROC_SIZE: usize = PROC_DATA_OFFSET + core::mem::size_of::<ProcData>();

fn proc_data(proc: Value) -> *mut ProcData {
    (proc.to_bits() as *mut u8).wrapping_add(PROC_DATA_OFFSET).cast()
}

fn allocate_proc(klass: *mut c_void, block: *mut c_void, break_point: i64, ne: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, crate::object::PROC, PROC_SIZE, ne)?;
    let proc = Value::from_bits(cell as u64);
    unsafe { proc_data(proc).write(ProcData { block, break_point }) };
    Ok(proc)
}

/// A new Proc for `block`. A lambda returns to `break_point` when it's
/// nonzero.
pub(crate) fn new_proc(block: *mut c_void, break_point: i64, ne: *mut c_void) -> RubyResult<Value> {
    allocate_proc(unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Proc) }, block, break_point, ne)
}

/// # Safety
///
/// `block` must be a live Block and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_new_proc(block: *mut c_void, break_point: i64, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(new_proc(block, break_point, native_exception), payload) }
}

/// Proc.allocate. Proc#initialize sets the block.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_proc(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate_proc(klass.to_bits() as *mut c_void, core::ptr::null_mut(), 0, native_exception), payload) }
}

/// A copy of a Proc sharing its block, for dup and clone.
///
/// # Safety
///
/// `source` must be a live Proc and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_proc_object(_: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let data = unsafe { &*proc_data(source) };
        let copy = allocate_proc(core::ptr::null_mut(), data.block, data.break_point, native_exception)?;
        unsafe {
            crate::object::nat_rust_copy_object_data(
                crate::object::object_header(copy.to_bits() as *const c_void),
                crate::object::object_header(source.to_bits() as *const c_void),
            )
        };
        Ok(copy)
    })();
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// `proc` must be a live Proc.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_proc_block(proc: Value) -> *mut c_void {
    unsafe { (*proc_data(proc)).block }
}

/// # Safety
///
/// `proc` must be a live Proc and `block` a live Block.
#[no_mangle]
unsafe extern "C" fn nat_rust_proc_set_block(proc: Value, block: *mut c_void) {
    unsafe { (*proc_data(proc)).block = block };
}

/// Calls a Proc. A lambda catches `return` at its break point.
///
/// # Safety
///
/// The environment, Proc, argument frame, and any passed block must stay live
/// across the call, and the outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_call_proc_object(
    env: *mut c_void, proc: Value, args: *mut c_void, passed_block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let parts = parts(proc);
    let target = if parts.lambda { parts.break_point } else { 0 };
    unsafe { nat_rust_call_proc(env, parts.block, args, passed_block, target, native_exception, payload) }
}

/// Calls a Proc with these arguments, catching a lambda's own return.
pub(crate) fn call_proc_values(env: *mut c_void, proc: Value, arguments: &[Value], native_exception: *mut c_void) -> RubyResult<Value> {
    let parts = parts(proc);
    let source = crate::args::ArgsSource::tagged(arguments);
    let args = unsafe { crate::args::Args::push(&source, arguments.len(), false, native_exception) }?;
    let mut payload = 0;
    let mut status = unsafe {
        crate::nat_rust_yield(env, parts.block, args.start(), args.len(), Value::NIL, false, native_exception, &mut payload)
    };
    if parts.lambda && parts.break_point != 0 && matches!(status, Status::RubyException) && unsafe { matches_jump(payload, parts.break_point) } {
        let exception = payload;
        status = unsafe { nat_rust_method_exit_value(env, exception, native_exception, &mut payload) };
    }
    crate::read_value_outcome(status, payload)
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let block = unsafe { (*proc_data(Value::from_bits(object as u64))).block };
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(block as u64), native_exception, payload) }
}

#[repr(C)]
struct BlockParts {
    file: *const core::ffi::c_char,
    line: usize,
    self_value: Value,
    arity: i32,
    lambda: bool,
}

extern "C" {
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
    let data = unsafe { &*proc_data(proc) };
    parts.block = data.block;
    parts.break_point = data.break_point;
    if !data.block.is_null() {
        let mut block = BlockParts { file: core::ptr::null(), line: 0, self_value: Value::NIL, arity: 0, lambda: false };
        unsafe { block_parts(data.block, &mut block) };
        parts.file = block.file;
        parts.line = block.line;
        parts.self_value = block.self_value;
        parts.arity = block.arity;
        parts.lambda = block.lambda;
    }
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

/// The Block a Proc wraps.
pub(crate) fn proc_block(proc: Value) -> *mut c_void {
    unsafe { (*proc_data(proc)).block }
}

pub(crate) fn proc_from_block(block: *mut c_void, lambda: bool, ne: *mut c_void) -> RubyResult<Value> {
    if lambda {
        unsafe { crate::block::nat_rust_block_make_lambda(block) };
    }
    new_proc(block, 0, ne)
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
    unsafe { nat_rust_proc_set_block(proc, block) };
    Ok(proc)
});
// The body Proc#ruby2_keywords installs: passes keywords to the original
// block (held in the closure) as a trailing ruby2_keywords Hash.
unsafe extern "C" fn run_ruby2_keywords(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, ne: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let cursor = unsafe { &mut (*args.cast::<crate::args::NativeArgs>()).cursor };
        let keywords = cursor.keyword_hash();
        if keywords.is_some() {
            unsafe { crate::args::nat_rust_remove_keyword_arg(cursor) };
        }
        let as_method = !unsafe { crate::env::env_method(env) }.is_null();
        let mut detail = 0;
        let status = unsafe { crate::args::nat_rust_project_block_args(env, cursor.start(), cursor.size(true), 0, -1, true, as_method, ne, &mut detail) };
        let arguments = crate::read_value_outcome(status, detail)?;
        let Some(list) = crate::array_object::ArrayHandle::from_value(arguments) else { return Ok(Value::NIL) };
        if let Some(hash) = keywords.filter(|&hash| crate::hash_object::hash_len(hash) > 0) {
            let hash = crate::hash_object::ruby2_keywords_hash(env, hash, ne)?;
            let _lock = crate::gc::GcLock::new();
            unsafe { list.push_locked(hash) };
        }
        let original = unsafe { crate::block::closure_value(env, 0) };
        unsafe { crate::block::set_block_receiver(proc_block(original), receiver) };
        let frame = unsafe { crate::args::Args::push(&crate::args::ArgsSource::array(arguments), list.len(), false, ne) }?;
        let mut call_args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let mut detail = 0;
        let status = unsafe { nat_rust_call_proc_object(env, original, core::ptr::addr_of_mut!(call_args).cast(), block, ne, &mut detail) };
        crate::read_value_outcome(status, detail)
    })();
    unsafe { crate::write_value_outcome(outcome, payload) }
}

crate::rust_method::rust_method!(nat_rust_proc_ruby2_keywords, |_, proc, _, _, _, ne| {
    let original = new_proc(proc_block(proc), 0, ne)?;
    let closure = crate::block::closure_env(&[original]);
    let block = unsafe { crate::block::checked_block(proc, closure, run_ruby2_keywords, -1, false, core::ptr::null()) };
    unsafe { nat_rust_proc_set_block(proc, block) };
    Ok(proc)
});

unsafe fn block_parts(block: *mut c_void, parts: *mut BlockParts) {
    let (env, self_value, arity, lambda) = unsafe { crate::block::block_summary(block) };
    let (file, line) = if env.is_null() { (core::ptr::null(), 0) } else { unsafe { crate::env::env_file_line(env) } };
    unsafe { parts.write(BlockParts { file, line, self_value, arity, lambda }) };
}
