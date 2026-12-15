use crate::{exception_object::matches_jump, nat_rust_visit_cell, nat_rust_visit_value, Status, Value};
use core::ffi::c_void;
use core::sync::atomic::{AtomicU64, Ordering};

// Inline payload in the native Block cell.
pub(crate) struct BlockReferences {
    env: crate::env::EnvRef,
    calling_env: Option<crate::env::EnvRef>,
    receiver: Value,
}

const _: () = assert!(core::mem::size_of::<BlockReferences>() <= 24);
const _: () = assert!(core::mem::align_of::<BlockReferences>() <= 8);

// Construction receives uninitialized storage. The other entry points
// receive live payloads and valid output slots where applicable.
fn init_block_references(block: BlockRef, env: crate::env::EnvRef, receiver: Value) {
    unsafe { block_references(block).write(BlockReferences { env, calling_env: None, receiver }) };
}

/// # Safety
///
/// `references` holds initialized BlockReferences that nothing uses afterward.
pub(crate) unsafe fn nat_rust_drop_block_references(references: *mut BlockReferences) {
    unsafe { references.drop_in_place() };
}

pub(crate) fn block_receiver(block: BlockRef) -> Value {
    unsafe { (*block_references(block)).receiver }
}

/// # Safety
///
/// `references` points to initialized BlockReferences, and `visitor` comes from
/// the collector.
pub(crate) unsafe fn nat_rust_trace_block_references(references: *const BlockReferences, visitor: *mut c_void) {
    let references = unsafe { &*references };
    unsafe { nat_rust_visit_cell(visitor, references.env.as_void()) };
    unsafe { nat_rust_visit_cell(visitor, crate::gc::cell_ptr(references.calling_env)) };
    unsafe { nat_rust_visit_value(visitor, references.receiver) }
}

type BlockCallback = unsafe extern "C" fn(*mut c_void, Value, &mut u64) -> Status;

pub(crate) fn calling_environment(block: BlockRef) -> Option<crate::env::EnvRef> {
    unsafe { (*block_references(block)).calling_env }
}

// Keep these tags in sync with the LLVM bridge.
#[repr(u32)]
pub(crate) enum BlockJump {
    Propagate = 0,
    Redo = 1,
    Return = 2,
}

/// # Safety
///
/// For a Ruby exception outcome, the payload must point to a live exception.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_is_block_redo(status: Status, payload: u64, redo_point: i64) -> bool {
    matches!(status, Status::RubyException) && matches_jump(payload, redo_point)
}

pub(crate) fn nat_rust_block_jump(exception: u64, redo_point: i64, return_point: i64) -> BlockJump {
    if redo_point != 0 && matches_jump(exception, redo_point) {
        BlockJump::Redo
    } else if return_point != 0 && matches_jump(exception, return_point) {
        BlockJump::Return
    } else {
        BlockJump::Propagate
    }
}

/// # Safety
///
/// The block payload, invocation, fiber, optional receiver, and output slots
/// must remain live for the entire call. The callback captures native
/// exceptions before returning.
pub(crate) unsafe fn nat_rust_run_block(
    references: *const BlockReferences,
    invocation: *mut c_void,
    fiber: *mut c_void,
    call: BlockCallback,
    receiver: Value,
    has_receiver: bool,
    payload: &mut u64,
) -> Status {
    loop {
        let invocation_receiver = if has_receiver { receiver } else { unsafe { (*references).receiver } };
        let status = unsafe { call(invocation, invocation_receiver, payload) };
        if !matches!(status, Status::Ok) || !crate::fiber_object::nat_rust_take_block_redo(fiber) {
            return status;
        }
    }
}

fn block_references(block: BlockRef) -> *mut BlockReferences {
    unsafe { core::ptr::addr_of_mut!((*block_data(block)).references) }.cast()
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
    has_return: bool,
    parameters: *const c_void,
) -> BlockRef {
    let _lock = crate::gc::GcLock::new();
    let block = allocate_block();
    let block_data = block_data(block);
    unsafe {
        (*block_data).checked_function = Some(function);
        (*block_data).arity = arity;
        (*block_data).has_return = has_return;
        (*block_data).parameters = parameters;
        init_block_references(block, env, receiver);
    }
    block
}

/// Rebinds the block's `self`.
pub(crate) fn set_block_receiver(block: BlockRef, receiver: Value) {
    unsafe { (*block_references(block)).receiver = receiver };
}

/// The environment a block captured.
pub(crate) fn block_env(block: BlockRef) -> crate::env::EnvRef {
    unsafe { (*block_references(block)).env }
}

pub(crate) fn native_block(receiver: Value, body: NativeBlockBody, data: Value, arity: core::ffi::c_int) -> BlockRef {
    let _lock = crate::gc::GcLock::new();
    let closure = crate::env::nat_rust_allocate_env(None);
    {
        crate::env::set_env_variable(closure, 0, Value::from_fixnum(body as usize as i64));
        crate::env::set_env_variable(closure, 1, data);
    }
    let block = allocate_block();
    let block_data = block_data(block);
    let run: crate::method::CheckedMethodFn = run_native_block_body;
    unsafe {
        (*block_data).checked_function = Some(run);
        (*block_data).arity = arity;
        init_block_references(block, closure, receiver);
    }
    block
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
    references: [u64; 3],
    function: *const c_void,
    checked_function: Option<crate::method::CheckedMethodFn>,
    arity: core::ffi::c_int,
    has_return: bool,
    block_type: u8,
    parameters: *const c_void,
    break_fiber: AtomicU64,
    lambda_return: i64,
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
const BLOCK_SIZE: usize = core::mem::size_of::<BlockCell>();

/// An empty Block cell for a constructor to fill in.
fn allocate_block() -> BlockRef {
    let cell = crate::gc::nat_rust_heap_allocate(BLOCK_SIZE);
    if cell.is_null() {
        crate::abort();
    }
    unsafe {
        cell.write(<BlockCell as crate::gc::CellType>::KIND);
        core::ptr::addr_of_mut!((*cell.cast::<BlockCell>()).data).write(BlockData {
            references: [0; 3],
            function: core::ptr::null(),
            checked_function: None,
            arity: 0,
            has_return: false,
            block_type: 0,
            parameters: core::ptr::null(),
            break_fiber: AtomicU64::new(0),
            lambda_return: 0,
        });
    }
    unsafe { BlockRef::new_unchecked(cell.cast()) }
}

const _: () = assert!(core::mem::size_of::<BlockReferences>() <= core::mem::size_of::<[u64; 3]>());
const _: () = assert!(core::mem::size_of::<BlockData>() == 72);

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

pub(crate) fn with_break_target(
    env: crate::env::EnvRef,
    block: Option<BlockRef>,
    payload: &mut u64,
    call: impl FnOnce(&mut u64) -> Status,
) -> Status {
    let Some(block) = block else { return call(payload) };
    let owner = unsafe { &(*block_data(block)).break_fiber };
    if owner.compare_exchange(0, crate::env::current_fiber_id(), Ordering::AcqRel, Ordering::Relaxed).is_err() {
        return call(payload);
    }
    let status = call(payload);
    core::hint::black_box(block);
    owner.store(0, Ordering::Release);
    if matches!(status, Status::RubyException) && matches_jump(*payload, block.as_ptr() as i64) {
        return crate::method::nat_rust_method_exit_value(env, *payload, payload);
    }
    status
}

pub(crate) fn nat_rust_block_descriptors(block: BlockRef) -> *const crate::method::ParamDescriptor {
    unsafe { (*block_data(block)).parameters.cast() }
}

/// Makes a block run with lambda semantics.
pub(crate) fn nat_rust_block_make_lambda(block: BlockRef, return_point: i64) {
    unsafe { (*block_data(block)).lambda_return = return_point };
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

/// A block's closure environment, receiver, arity, and whether it has
/// lambda semantics.
pub(crate) fn block_summary(block: BlockRef) -> (crate::env::EnvRef, Value, i32, bool) {
    let references = block_references(block);
    let data = unsafe { &*block_data(block) };
    unsafe { ((*references).env, (*references).receiver, data.arity, data.block_type != 0) }
}

/// What define_method copies from a block into a new Method.
pub(crate) struct BlockMethodParts {
    pub(crate) env: crate::env::EnvRef,
    pub(crate) receiver: Value,
    pub(crate) function: *const c_void,
    pub(crate) checked_function: Option<crate::method::CheckedMethodFn>,
    pub(crate) arity: core::ffi::c_int,
    pub(crate) has_return: bool,
    pub(crate) from_method: bool,
    pub(crate) parameters: *const c_void,
}

pub(crate) fn block_method_parts(block: BlockRef) -> BlockMethodParts {
    let references = block_references(block);
    let data = unsafe { &*block_data(block) };
    BlockMethodParts {
        env: unsafe { (*references).env },
        receiver: unsafe { (*references).receiver },
        function: data.function,
        checked_function: data.checked_function,
        arity: data.arity,
        has_return: data.has_return,
        from_method: data.block_type == 2,
        parameters: data.parameters,
    }
}

/// The env a block was most recently called from, or null.
pub(crate) fn block_calling_env(block: BlockRef) -> Option<crate::env::EnvRef> {
    unsafe { (*block_references(block)).calling_env }
}

pub(crate) fn set_block_calling_env(block: BlockRef, env: Option<crate::env::EnvRef>) {
    unsafe { (*block_references(block)).calling_env = env };
}

#[repr(C)]
struct BlockInvocation {
    callee: BlockRef,
    env: crate::env::EnvRef,
    args: *const c_void,
    passed_block: Option<BlockRef>,
}

/// # Safety
///
/// `context` points to a live BlockInvocation whose callee, env, argument
/// frame, and passed block are live.
unsafe extern "C" fn call_block_body(context: *mut c_void, receiver: Value, payload: &mut u64) -> Status {
    let invocation = unsafe { &*context.cast::<BlockInvocation>() };
    let data = unsafe { &*block_data(invocation.callee) };
    if let Some(function) = data.checked_function {
        return unsafe { function(invocation.env, receiver, invocation.args.cast_mut(), invocation.passed_block, payload) };
    }
    crate::method::missing_checked_entry()
}

/// Runs `block` with a native `Args` frame in a new frame under its
/// captured environment, retrying on `redo`.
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
    let references = block_references(block);
    let captured = unsafe { (*references).env };
    let scope = crate::env::env_lexical_scope(captured);
    let mut frame = crate::env::StackEnv::block_frame(Some(captured), Some(env), Some(block), scope);
    args.drop_empty_keywords();
    let mut invocation = BlockInvocation { callee: block, env: frame.as_env(), args: args.as_ptr(), passed_block };
    let fiber = crate::thread_object::current_fiber();
    let status = unsafe {
        nat_rust_run_block(references, core::ptr::addr_of_mut!(invocation).cast(), fiber, call_block_body, receiver, has_receiver, payload)
    };
    // A lambda keeps its return target when passed as a block, including
    // when instance_exec changes the receiver.
    let target = unsafe { (*block_data(block)).lambda_return };
    if target != 0 && matches!(status, Status::RubyException) && matches_jump(*payload, target) {
        return crate::method::nat_rust_method_exit_value(env, *payload, payload);
    }
    status
}
