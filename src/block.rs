use crate::{nat_rust_visit_cell, nat_rust_visit_value, throw_catch_exception, Status, Value};
use core::ffi::c_void;
use core::sync::atomic::{AtomicU64, Ordering};

// Inline payload in the native Block cell.
pub(crate) struct BlockReferences {
    env: crate::env::EnvRef,
    calling_env: Option<crate::env::EnvRef>,
    receiver: Value,
    refinement_key: Option<crate::object::Gc<crate::ArrayObject>>,
}

const _: () = assert!(core::mem::size_of::<BlockReferences>() <= 32);
const _: () = assert!(core::mem::align_of::<BlockReferences>() <= 8);

pub(crate) fn block_receiver(block: BlockRef) -> Value {
    unsafe { (*block_data(block)).references.receiver }
}

/// # Safety
///
/// `references` points to initialized BlockReferences, and `visitor` comes from
/// the collector.
pub(crate) unsafe fn nat_rust_trace_block_references(references: *const BlockReferences, visitor: *mut c_void) {
    let references = unsafe { &*references };
    unsafe { nat_rust_visit_cell(visitor, references.env.as_void()) };
    unsafe { nat_rust_visit_cell(visitor, crate::gc::cell_ptr(references.calling_env)) };
    if let Some(key) = references.refinement_key {
        unsafe { nat_rust_visit_value(visitor, key.value()) };
    }
    unsafe { nat_rust_visit_value(visitor, references.receiver) }
}

pub(crate) fn calling_environment(block: BlockRef) -> Option<crate::env::EnvRef> {
    unsafe { (*block_data(block)).references.calling_env }
}

/// # Safety
///
/// For a RubyThrow outcome, the payload must point to a live throw cell.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_is_block_redo(status: Status, payload: u64, redo_point: i64) -> bool {
    matches!(status, Status::RubyThrow) && throw_catch_exception::matches_jump(payload, redo_point)
}

/// The body of a block made by `native_block`: it gets the block's self and
/// the data value given when the block was made.
pub(crate) type NativeBlockBody = unsafe extern "C" fn(crate::env::EnvRef, Value, Value, &mut u64) -> crate::Status;

/// The body of a native block: the Rust function and its data value live in
/// locals 0 and 1 of the block's closure.
///
/// # Safety
///
/// `env` is the frame of a block made by `native_block`, so its closure's
/// locals 0 and 1 hold a `NativeBlockBody` address and its data value.
unsafe extern "C" fn run_native_block_body(
    env: crate::env::EnvRef,
    receiver: Value,
    _args: *mut c_void,
    _block: Option<BlockRef>,
    payload: &mut u64,
) -> crate::Status {
    let Some(closure) = crate::env::env_outer(env) else { crate::abort() };
    let address = crate::env::env_variable(closure, 0).as_fixnum().unwrap_or(0) as usize;
    let data = crate::env::env_variable(closure, 1);
    let body: NativeBlockBody = unsafe { core::mem::transmute(address) };
    unsafe { body(env, receiver, data, payload) }
}

/// A Proc-style block, such as an Enumerator size callback, whose body is
/// a Rust function.
/// A Proc-style block run by `function` (a CheckedMethodFn) in `env`.
///
/// # Safety
///
/// `env` is a live Env cell and `parameters` null or static descriptors.
pub(crate) unsafe fn checked_block(
    receiver: Value,
    env: crate::env::EnvRef,
    function: crate::method::CheckedMethodFn,
    arity: core::ffi::c_int,
    parameters: *const c_void,
) -> BlockRef {
    allocate_block(env, receiver, function, arity, parameters)
}

/// Rebinds the block's `self`.
pub(crate) fn set_block_receiver(block: BlockRef, receiver: Value) {
    unsafe { (*block_data(block)).references.receiver = receiver };
}

/// The environment a block captured.
pub(crate) fn block_env(block: BlockRef) -> crate::env::EnvRef {
    unsafe { (*block_data(block)).references.env }
}

pub(crate) fn native_block(receiver: Value, body: NativeBlockBody, data: Value, arity: core::ffi::c_int) -> BlockRef {
    let _lock = crate::gc::GcLock::new();
    let closure = crate::env::nat_rust_allocate_env(None);
    {
        crate::env::set_env_variable(closure, 0, Value::from_fixnum(body as usize as i64));
        crate::env::set_env_variable(closure, 1, data);
    }
    allocate_block(closure, receiver, run_native_block_body, arity, core::ptr::null())
}

/// `receiver.enum_for(method, *arguments)` with `size` as its size block.
pub(crate) fn sized_enumerator(
    env: crate::env::EnvRef,
    receiver: Value,
    method: &core::ffi::CStr,
    arguments: &[Value],
    size: Option<NativeBlockBody>,
    data: Value,
) -> crate::RubyResult<Value> {
    let name = crate::value::intern_method_name(method)?;
    let mut all = [Value::NIL; 3];
    let mut count: usize = 0;
    for slot in all.iter_mut() {
        let value = if count == 0 { Some(name) } else { arguments.get(count.wrapping_sub(1)).copied() };
        match value {
            Some(value) => *slot = value,
            None => break,
        }
        count = count.wrapping_add(1);
    }
    let block = match size {
        Some(body) => Some(native_block(receiver, body, data, 0)),
        None => None,
    };
    crate::send_with_block(env, receiver, c"enum_for", all.get(..count).unwrap_or(&[]), block)
}

/// A Block cell: the cell header, then this. C++ (block.hpp) mirrors it as
/// `Block::Data` and fills it in after `nat_rust_allocate_block`.
#[repr(C)]
pub(crate) struct BlockData {
    references: BlockReferences,
    checked_function: Option<crate::method::CheckedMethodFn>,
    arity: core::ffi::c_int,
    block_type: u8,
    parameters: *const c_void,
    break_fiber: AtomicU64,
}

const BLOCK_KIND: u8 = 2;
#[repr(C)]
pub(crate) struct BlockCell {
    header: crate::gc::CellHeader,
    data: BlockData,
}

unsafe impl crate::gc::CellType for BlockCell {
    const KIND: u8 = BLOCK_KIND;
}

pub(crate) type BlockRef = crate::gc::CellRef<BlockCell>;

const _: () = assert!(core::mem::offset_of!(BlockCell, data) == 8);

fn allocate_block(
    env: crate::env::EnvRef,
    receiver: Value,
    function: crate::method::CheckedMethodFn,
    arity: core::ffi::c_int,
    parameters: *const c_void,
) -> BlockRef {
    crate::gc::allocate_cell::<BlockCell>(|cell| unsafe {
        core::ptr::addr_of_mut!((*cell).data).write(BlockData {
            references: BlockReferences { env, calling_env: None, receiver, refinement_key: None },
            checked_function: Some(function),
            arity,
            block_type: 0,
            parameters,
            break_fiber: AtomicU64::new(0),
        });
    })
}

const _: () = assert!(core::mem::offset_of!(BlockData, references) == 0);
const _: () = assert!(!core::mem::needs_drop::<BlockData>());
const _: () = assert!(core::mem::size_of::<BlockData>() == 64);

fn block_data(block: BlockRef) -> *mut BlockData {
    unsafe { core::ptr::addr_of_mut!((*block.as_ptr()).data) }
}

/// The block's call site may receive a break while it is active on this fiber.
pub(crate) fn break_target(block: BlockRef) -> i64 {
    let owner = unsafe { &(*block_data(block)).break_fiber }.load(Ordering::Acquire);
    if owner != 0 && owner == crate::env::current_fiber_id() {
        block.as_ptr() as i64
    } else {
        0
    }
}

pub(crate) fn with_break_target(block: Option<BlockRef>, payload: &mut u64, call: impl FnOnce(&mut u64) -> Status) -> Status {
    let Some(block) = block else { return call(payload) };
    let owner = unsafe { &(*block_data(block)).break_fiber };
    if owner.compare_exchange(0, crate::env::current_fiber_id(), Ordering::AcqRel, Ordering::Relaxed).is_err() {
        return call(payload);
    }
    let status = call(payload);
    core::hint::black_box(block);
    owner.store(0, Ordering::Release);
    throw_catch_exception::consume_jump(status, payload, block.as_ptr() as i64)
}

pub(crate) fn nat_rust_block_descriptors(block: BlockRef) -> *const crate::method::ParamDescriptor {
    unsafe { (*block_data(block)).parameters.cast() }
}

/// Makes a block run with lambda semantics.
pub(crate) fn nat_rust_block_make_lambda(block: BlockRef) {
    set_block_type(block, LAMBDA_BLOCK);
}

pub(crate) const LAMBDA_BLOCK: u8 = 1;
/// Method#to_proc: lambda semantics with a bound receiver.
pub(crate) const METHOD_PROC_BLOCK: u8 = 2;

pub(crate) fn set_block_type(block: BlockRef, block_type: u8) {
    unsafe { (*block_data(block)).block_type = block_type };
}

/// A closure environment holding `values`, for a block whose Rust body
/// reads them back with `closure_value`.
pub(crate) fn closure_env(values: &[Value]) -> crate::env::EnvRef {
    let _lock = crate::gc::GcLock::new();
    let closure = crate::env::nat_rust_allocate_env(None);
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        crate::env::set_env_variable(closure, index, value);
        index = index.wrapping_add(1);
    }
    closure
}

/// Value `index` of the closure environment of the block running in `env`.
pub(crate) fn closure_value(env: crate::env::EnvRef, index: usize) -> Value {
    let Some(closure) = crate::env::env_outer(env) else { crate::abort() };
    crate::env::env_variable(closure, index)
}

/// Share the compiled body, parameters and captured locals. The new block
/// gets fresh invocation state and a private refinement context.
pub(crate) fn refined_block(
    block: BlockRef,
    active: crate::object::Gc<crate::ArrayObject>,
    key: crate::object::Gc<crate::ArrayObject>,
) -> BlockRef {
    let parts = block_method_parts(block);
    let closure = crate::env::refined_closure(parts.env, active);
    let copy =
        allocate_block(closure, parts.receiver, parts.checked_function.unwrap_or_else(|| crate::abort()), parts.arity, parts.parameters);
    unsafe { (*block_data(copy)).references.refinement_key = Some(key) };
    if block_is_lambda(block) {
        nat_rust_block_make_lambda(copy);
    }
    copy
}

pub(crate) fn refinement_key(block: BlockRef) -> Option<crate::object::Gc<crate::ArrayObject>> {
    unsafe { (*block_data(block)).references.refinement_key }
}

pub(crate) fn block_is_lambda(block: BlockRef) -> bool {
    unsafe { (*block_data(block)).block_type != 0 }
}

/// A block's closure environment, receiver, arity, and whether it has
/// lambda semantics.
pub(crate) fn block_summary(block: BlockRef) -> (crate::env::EnvRef, Value, i32, bool) {
    let data = unsafe { &*block_data(block) };
    (data.references.env, data.references.receiver, data.arity, data.block_type != 0)
}

/// What define_method copies from a block into a new Method.
pub(crate) struct BlockMethodParts {
    pub(crate) env: crate::env::EnvRef,
    pub(crate) receiver: Value,
    pub(crate) checked_function: Option<crate::method::CheckedMethodFn>,
    pub(crate) arity: core::ffi::c_int,
    pub(crate) from_method: bool,
    pub(crate) parameters: *const c_void,
}

pub(crate) fn block_method_parts(block: BlockRef) -> BlockMethodParts {
    let data = unsafe { &*block_data(block) };
    BlockMethodParts {
        env: data.references.env,
        receiver: data.references.receiver,
        checked_function: data.checked_function,
        arity: data.arity,
        from_method: data.block_type == 2,
        parameters: data.parameters,
    }
}

/// The env a block was most recently called from, or null.
pub(crate) fn block_calling_env(block: BlockRef) -> Option<crate::env::EnvRef> {
    calling_environment(block)
}

pub(crate) fn set_block_calling_env(block: BlockRef, env: Option<crate::env::EnvRef>) {
    unsafe { (*block_data(block)).references.calling_env = env };
}

/// Runs `block` with a native `Args` frame in a new frame under its
/// captured environment.
pub(crate) fn nat_rust_run_block_checked(
    block: Option<BlockRef>,
    env: crate::env::EnvRef,
    args: &crate::args::NativeArgs,
    passed_block: Option<BlockRef>,
    receiver: Value,
    has_receiver: bool,
    payload: &mut u64,
) -> Status {
    let Some(block) = block else { crate::abort() };
    let receiver = if has_receiver { receiver } else { block_receiver(block) };
    run_block(block, env, args, passed_block, receiver, None, payload)
}

#[inline(always)]
pub(crate) fn run_block(
    block: BlockRef,
    env: crate::env::EnvRef,
    args: &crate::args::NativeArgs,
    passed_block: Option<BlockRef>,
    receiver: Value,
    refinements: Option<crate::object::Gc<crate::ArrayObject>>,
    payload: &mut u64,
) -> Status {
    if passed_block.is_some() {
        if let Err(exit) = crate::method::check_block_argument(env, nat_rust_block_descriptors(block)) {
            return crate::write_value_outcome(Err(exit), payload);
        }
    }
    let captured = block_env(block);
    let scope = crate::env::env_lexical_scope(captured);
    let mut frame = crate::env::StackEnv::block_frame(Some(captured), Some(env), Some(block), scope);
    args.drop_empty_keywords();
    let Some(function) = (unsafe { (*block_data(block)).checked_function }) else { crate::method::missing_checked_entry() };
    if refinements.is_some() {
        crate::env::set_refinements(frame.as_env(), refinements);
    }
    unsafe { function(frame.as_env(), receiver, args.as_ptr().cast_mut(), passed_block, payload) }
}
