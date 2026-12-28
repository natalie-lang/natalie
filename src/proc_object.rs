use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{RubyResult, Status, Value};
use core::ffi::c_void;

#[repr(C)]
struct ProcParts {
    block: Option<crate::block::BlockRef>,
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
    block: Option<crate::block::BlockRef>,
}

#[repr(C)]
struct ProcObject {
    base: crate::object::RObject,
    data: ProcData,
}

unsafe impl crate::object::ObjectType for ProcObject {
    const TYPE: core::ffi::c_int = crate::object::PROC;
}

const _: () = assert!(core::mem::offset_of!(ProcObject, data) == 48);
const PROC_SIZE: usize = core::mem::size_of::<ProcObject>();

// The data of a Proc; aborts for anything else.
fn proc_data(proc: Value) -> *mut ProcData {
    let Some(object) = crate::object::Gc::<ProcObject>::from_value_of_types(proc, &[crate::object::PROC]) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).data) as *mut ProcData }
}

fn allocate_proc(klass: *mut c_void, block: Option<crate::block::BlockRef>) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, crate::object::PROC, PROC_SIZE)?;
    let proc = Value::from_bits(cell as u64);
    unsafe { proc_data(proc).write(ProcData { block }) };
    Ok(proc)
}

/// A new Proc for `block`.
pub(crate) fn new_proc(block: Option<crate::block::BlockRef>) -> RubyResult<Value> {
    allocate_proc(crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Proc), block)
}

/// Proc.allocate. Proc#initialize sets the block.
pub(crate) fn construct_proc(klass: Value) -> RubyResult<Value> {
    allocate_proc(klass.to_bits() as *mut c_void, None)
}

/// A copy of a Proc sharing its block, for dup and clone.
pub(crate) fn copy_proc(_: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let block = proc_block(source);
    let copy = allocate_proc(core::ptr::null_mut(), block)?;
    crate::object::copy_object_header(copy, source);
    Ok(copy)
}

crate::rust_method::rust_method!(nat_rust_proc_refined, |env, proc, args, _, _| {
    if args.len() == 0 {
        return Ok(proc);
    }
    let Some(block) = proc_block(proc).filter(|&b| crate::env::is_compiled_closure(crate::block::block_env(b))) else {
        return crate::errors::raise(
            env,
            c"ArgumentError",
            &[crate::errors::Part::Text(b"can't apply refinements to a Proc without a Ruby block")],
        );
    };
    let base = crate::env::block_refinements(crate::block::block_env(block));
    let active = crate::module_object::refinement::with_providers(env, base, (0..args.len()).map(|i| args.get(i)))?;
    // Equality uses the original block and every provider in order, including
    // duplicates and modules that currently define no refinements.
    let _lock = crate::gc::GcLock::new();
    let key = match crate::block::refinement_key(block) {
        Some(previous) => previous.copy()?,
        None => {
            let key = Gc::<ArrayObject>::create(args.len() + 1)?.0;
            key.push(new_proc(Some(block))?);
            key
        }
    };
    for i in 0..args.len() {
        key.push(args.get(i));
    }
    let copy = crate::block::refined_block(block, active, key);
    allocate_proc(crate::object::value_class(proc), Some(copy))
});

crate::rust_method::rust_method!(nat_rust_proc_binding, |env, proc, _, _, _| {
    let Some(block) = proc_block(proc) else {
        return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"Can't create Binding from C level Proc")]);
    };
    let callback = crate::block::block_env(block);
    let frame = crate::env::env_outer(callback).unwrap_or(callback);
    crate::env::new_binding(frame, crate::block::block_receiver(block))
});

fn nat_rust_proc_set_block(proc: Value, block: Option<crate::block::BlockRef>) {
    unsafe { (*proc_data(proc)).block = block };
}

/// Calls a Proc. A lambda catches `return` at its break point.
fn nat_rust_call_proc_object(
    env: crate::env::EnvRef,
    proc: Value,
    args: &crate::args::NativeArgs,
    passed_block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let block = proc_block(proc);
    crate::block::nat_rust_run_block_checked(block, env, args, passed_block, Value::NIL, false, payload)
}

/// Calls a Proc with these arguments, catching a lambda's own return.
pub(crate) fn call_proc_values(env: crate::env::EnvRef, proc: Value, arguments: &[Value]) -> RubyResult<Value> {
    let block = proc_block(proc);
    let args = crate::args::Args::push_values(arguments, false)?;
    let mut payload = 0;
    let status = crate::nat_rust_yield(env, block, args.start(), args.len(), Value::NIL, false, &mut payload);
    crate::read_value_outcome(status, payload)
}

/// # Safety
///
/// `object` is a live Proc cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let block = proc_block(Value::from_bits(object as u64));
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(crate::gc::cell_ptr(block) as u64)) }
}

#[repr(C)]
struct BlockParts {
    file: *const core::ffi::c_char,
    line: usize,
    self_value: Value,
    arity: i32,
    lambda: bool,
}

fn parts(proc: Value) -> ProcParts {
    let mut parts = ProcParts { block: None, file: core::ptr::null(), line: 0, self_value: Value::NIL, arity: 0, lambda: false };
    let data = unsafe { &*proc_data(proc) };
    parts.block = data.block;
    if let Some(data_block) = data.block {
        let mut block = BlockParts { file: core::ptr::null(), line: 0, self_value: Value::NIL, arity: 0, lambda: false };
        block_parts(data_block, &mut block);
        parts.file = block.file;
        parts.line = block.line;
        parts.self_value = block.self_value;
        parts.arity = block.arity;
        parts.lambda = block.lambda;
    }
    parts
}

pub(crate) fn proc_arity(proc: Value) -> i32 {
    parts(proc).arity
}

fn outcome(call: impl FnOnce(&mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

pub(crate) fn is_proc(value: Value) -> bool {
    let value_type = crate::object::type_of(value);
    value_type == crate::object::PROC
}

/// # Safety
///
/// `file` is a NUL-terminated string.
unsafe fn file_text(file: *const core::ffi::c_char) -> RubyResult<Value> {
    crate::string_object::string_from_slice(
        unsafe { core::ffi::CStr::from_ptr(file) }.to_bytes(),
        crate::encoding::nat_rust_binary_encoding(),
    )
}

fn append(env: crate::env::EnvRef, text: Value, part: Value) -> RubyResult<()> {
    let piece = crate::send_with_arguments(env, part, c"to_s", &[])?;
    crate::send_with_arguments(env, text, c"<<", &[piece])?;
    Ok(())
}

/// The Block a Proc wraps.
pub(crate) fn proc_block(proc: Value) -> Option<crate::block::BlockRef> {
    unsafe { (*proc_data(proc)).block }
}

pub(crate) fn proc_from_block(block: Option<crate::block::BlockRef>, lambda: bool) -> RubyResult<Value> {
    if let (true, Some(block)) = (lambda, block) {
        crate::block::nat_rust_block_make_lambda(block);
    }
    new_proc(block)
}

crate::rust_method::rust_method!(nat_rust_proc_call_method, |env, proc, args, _, block| {
    args.with_native(|frame| outcome(|p| nat_rust_call_proc_object(env, proc, frame, block.cell(), p)))
});
crate::rust_method::rust_method!(nat_rust_proc_lambda_p, |_, proc, _, _, _| Ok(Value::from_bool(parts(proc).lambda)));
crate::rust_method::rust_method!(nat_rust_proc_arity, |_, proc, _, _, _| Ok(Value::from_fixnum(proc_arity(proc) as i64)));
crate::rust_method::rust_method!(nat_rust_proc_to_proc, |_, proc, _, _, _| Ok(proc));
fn proc_identity(proc: Value) -> (Option<crate::block::BlockRef>, Option<Gc<ArrayObject>>) {
    let block = proc_block(proc);
    match block.and_then(crate::block::refinement_key) {
        Some(key) => (key.get(0).and_then(proc_block), Some(key)),
        None => (block, None),
    }
}

crate::rust_method::rust_method!(nat_rust_proc_hash, |_, proc, _, _, _| {
    let (source, key) = proc_identity(proc);
    let mut bits = crate::gc::cell_ptr(source) as u64;
    if let Some(key) = key {
        for i in 1..key.len() {
            bits = bits.rotate_left(13) ^ key.get(i).unwrap().to_bits();
        }
    }
    Ok(Value::from_fixnum(crate::value::identity_hash(bits) as i64 >> 1))
});

crate::rust_method::rust_method!(nat_rust_proc_eq, |_, proc, args, _, _| {
    let other = args.get(0);
    if !is_proc(other) {
        return Ok(Value::from_bool(false));
    }
    let (a, left) = proc_identity(proc);
    let (b, right) = proc_identity(other);
    Ok(Value::from_bool(
        a == b
            && match (left, right) {
                (None, None) => true,
                (Some(x), Some(y)) => {
                    x.len() == y.len() && (1..x.len()).all(|i| x.get(i).unwrap().to_bits() == y.get(i).unwrap().to_bits())
                }
                _ => false,
            },
    ))
});
pub(crate) fn new_source_range(env: crate::env::EnvRef, range: Option<&'static crate::env::SourceRange>) -> RubyResult<Value> {
    let Some(range) = range else { return Ok(Value::NIL) };
    let ruby = crate::top_level_constant(env, c"Ruby")?;
    let name = crate::value::intern_method_name(c"SourceRange")?;
    let klass = crate::module_object::nat_rust_module_const_query(env, ruby, name, false, false)?;
    let path = unsafe { crate::ext::string_from_c_ptr(range.path) }?;
    let absolute = if range.absolute_path.is_null() { Value::NIL } else { unsafe { crate::ext::string_from_c_ptr(range.absolute_path) }? };
    crate::send_with_arguments(
        env,
        klass,
        c"build",
        &[
            path,
            absolute,
            Value::from_fixnum(range.start_line as i64),
            Value::from_fixnum(range.start_column as i64),
            Value::from_fixnum(range.end_line as i64),
            Value::from_fixnum(range.end_column as i64),
        ],
    )
}

crate::rust_method::rust_method!(nat_rust_proc_source_range, |env, proc, _, _, _| {
    let Some(block) = proc_block(proc) else { return Ok(Value::NIL) };
    let parts = crate::block::block_method_parts(block);
    let range = if parts.from_method {
        // Method#to_proc wraps the original Method in a native trampoline.
        crate::method_object::source_range(crate::env::env_variable(parts.env, 0))
    } else {
        crate::env::source_range(parts.env)
    };
    new_source_range(env, range)
});

crate::rust_method::rust_method!(nat_rust_proc_source_location, |_, proc, _, _, _| {
    let parts = parts(proc);
    if parts.file.is_null() {
        return Ok(Value::NIL);
    }
    let file = unsafe { file_text(parts.file) }?;
    let (handle, result) = Gc::<ArrayObject>::create(2)?;
    let _lock = crate::gc::GcLock::new();
    handle.push(file);
    handle.push(Value::from_fixnum(parts.line as i64));
    Ok(result)
});
crate::rust_method::rust_method!(nat_rust_proc_to_s, |env, proc, _, _, _| {
    let parts = parts(proc);
    let class_name = crate::module_object::nat_rust_module_inspect_string(crate::object::real_class(proc))?;
    let text = crate::string_object::string_from_slice(b"#<", crate::encoding::nat_rust_binary_encoding())?;
    append(env, text, class_name)?;
    append(env, text, crate::format_start(c":")?)?;
    append(env, text, crate::kernel_module::hex_text(proc.to_bits())?)?;
    if !parts.file.is_null() {
        append(env, text, crate::format_start(c" ")?)?;
        append(env, text, unsafe { file_text(parts.file) }?)?;
        append(env, text, crate::format_start(c":")?)?;
        append(env, text, Value::from_fixnum(parts.line as i64))?;
    }
    if parts.lambda {
        append(env, text, crate::format_start(c" (lambda)")?)?;
    }
    if crate::object::type_of(parts.self_value) == crate::object::SYMBOL {
        append(env, text, crate::format_start(c" (&:")?)?;
        append(env, text, parts.self_value)?;
        append(env, text, crate::format_start(c")")?)?;
    }
    append(env, text, crate::format_start(c">")?)?;
    Ok(text)
});

crate::rust_method::rust_method!(nat_rust_proc_parameters, |_, proc, _, keywords, _| {
    let parts = parts(proc);
    if parts.block.is_none() {
        return Ok(Gc::<ArrayObject>::create(0)?.1);
    }
    let mut as_proc = !parts.lambda;
    if let Some(lambda) = keywords.get(0) {
        if !lambda.is_nil() {
            as_proc = !lambda.is_truthy();
        }
    }
    crate::method_object::block_parameters(parts.block, parts.arity, as_proc)
});

crate::rust_method::rust_method!(nat_rust_proc_initialize, |env, proc, _, _, block| {
    if block.is_null() {
        return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"tried to create Proc object without a block")]);
    }
    nat_rust_proc_set_block(proc, block.cell());
    Ok(proc)
});
/// The body Proc#ruby2_keywords installs: passes keywords to the original
/// block (held in the closure) as a trailing ruby2_keywords Hash.
///
/// # Safety
///
/// `env` is the frame of a block made by Proc#ruby2_keywords, so its closure's
/// local 0 holds the original Proc. `args` points to a live native argument
/// frame that nothing else references during the call.
unsafe extern "C" fn run_ruby2_keywords(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        let cursor = unsafe { &mut (*args.cast::<crate::args::NativeArgs>()).cursor };
        let keywords = cursor.keyword_hash();
        if keywords.is_some() {
            cursor.remove_keyword();
        }
        let as_method = crate::env::env_method(env).is_some();
        let mut detail = 0;
        let status = crate::args::nat_rust_project_block_args(env, cursor.start(), cursor.size(true), 0, -1, true, as_method, &mut detail);
        let arguments = crate::read_value_outcome(status, detail)?;
        let Some(list) = Gc::<ArrayObject>::from_value(arguments) else { return Ok(Value::NIL) };
        if let Some(hash) = keywords.filter(|&hash| crate::hash_object::hash_len(hash) > 0) {
            let hash = crate::hash_object::ruby2_keywords_hash(env, hash)?;
            let _lock = crate::gc::GcLock::new();
            list.push(hash);
        }
        let original = crate::block::closure_value(env, 0);
        if let Some(original_block) = proc_block(original) {
            crate::block::set_block_receiver(original_block, receiver);
        }
        let frame = crate::args::Args::push_array(arguments, false)?;
        let call_args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let mut detail = 0;
        let status = nat_rust_call_proc_object(env, original, &call_args, block, &mut detail);
        crate::read_value_outcome(status, detail)
    })();
    crate::write_value_outcome(outcome, payload)
}

crate::rust_method::rust_method!(nat_rust_proc_ruby2_keywords, |_, proc, _, _, _| {
    let original = new_proc(proc_block(proc))?;
    let closure = crate::block::closure_env(&[original]);
    let block = unsafe { crate::block::checked_block(proc, closure, run_ruby2_keywords, -1, core::ptr::null()) };
    nat_rust_proc_set_block(proc, Some(block));
    Ok(proc)
});

fn block_parts(block: crate::block::BlockRef, parts: &mut BlockParts) {
    let (env, self_value, arity, lambda) = crate::block::block_summary(block);
    let (file, line) = crate::env::env_file_line(env);
    *parts = BlockParts { file, line, self_value, arity, lambda };
}
