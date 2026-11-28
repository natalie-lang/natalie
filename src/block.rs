use crate::{
    exception_object::matches_jump, nat_rust_visit_cell, nat_rust_visit_value, Status, Value,
};
use core::ffi::c_void;

// Inline payload in the native Block cell.
pub(crate) struct BlockReferences {
    env: *mut c_void,
    calling_env: *mut c_void,
    receiver: Value,
}

const _: () = assert!(core::mem::size_of::<BlockReferences>() <= 24);
const _: () = assert!(core::mem::align_of::<BlockReferences>() <= 8);

// Construction receives uninitialized storage. The other entry points
// receive live payloads and valid output slots where applicable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_block_references(
    references: *mut BlockReferences,
    receiver: Value,
) {
    unsafe {
        references.write(BlockReferences {
            env: core::ptr::null_mut(),
            calling_env: core::ptr::null_mut(),
            receiver,
        })
    };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_block_references(references: *mut BlockReferences) {
    unsafe { references.drop_in_place() };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_block_env(references: *const BlockReferences) -> *mut c_void {
    unsafe { (*references).env }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_block_env(
    references: *mut BlockReferences,
    env: *mut c_void,
) {
    unsafe { (*references).env = env };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_block_calling_env(
    references: *const BlockReferences,
) -> *mut c_void {
    unsafe { (*references).calling_env }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_block_calling_env(
    references: *mut BlockReferences,
    env: *mut c_void,
) {
    unsafe { (*references).calling_env = env };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_block_receiver(references: *const BlockReferences) -> Value {
    unsafe { (*references).receiver }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_block_receiver(
    references: *mut BlockReferences,
    receiver: Value,
) {
    unsafe { (*references).receiver = receiver };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_block_references(
    references: *const BlockReferences,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let references = unsafe { &*references };
    let status = unsafe { nat_rust_visit_cell(visitor, references.env, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status =
        unsafe { nat_rust_visit_cell(visitor, references.calling_env, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_value(visitor, references.receiver, native_exception, payload) }
}

type BlockCallback =
    unsafe extern "C" fn(*mut c_void, Value, *mut c_void, *mut u64) -> Status;

extern "C" {
}

/// # Safety
///
/// The address must identify a live native Block.
pub(crate) unsafe fn calling_environment(block: *const c_void) -> *mut c_void {
    let references = unsafe { block_references(block).cast::<BlockReferences>() };
    unsafe { (*references).calling_env }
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
pub(crate) unsafe extern "C" fn nat_rust_is_block_redo(
    status: Status,
    payload: u64,
    redo_point: i64,
) -> bool {
    matches!(status, Status::RubyException)
        && unsafe { matches_jump(payload, redo_point) }
}

/// # Safety
///
/// The exception payload points to a live Ruby exception.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_block_jump(
    exception: u64,
    redo_point: i64,
    return_point: i64,
) -> BlockJump {
    if redo_point != 0 && unsafe { matches_jump(exception, redo_point) } {
        BlockJump::Redo
    } else if return_point != 0 && unsafe { matches_jump(exception, return_point) } {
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
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_run_block(
    references: *const BlockReferences,
    invocation: *mut c_void,
    fiber: *mut c_void,
    call: BlockCallback,
    receiver: Value,
    has_receiver: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    loop {
        let invocation_receiver = if has_receiver {
            receiver
        } else {
            unsafe { (*references).receiver }
        };
        let status = unsafe { call(invocation, invocation_receiver, native_exception, payload) };
        if !matches!(status, Status::Ok) || !crate::fiber_object::nat_rust_take_block_redo(fiber) {
            return status;
        }
    }
}

// object_layout.cpp checks this offset.
unsafe fn block_references(block: *const c_void) -> *const c_void {
    (block as *const u8).wrapping_add(8) as *const c_void
}

/// The body of a block made by `native_block`: it gets the block's self and
/// the data value given when the block was made.
pub(crate) type NativeBlockBody = unsafe extern "C" fn(*mut c_void, Value, Value, *mut c_void, *mut u64) -> crate::Status;

// The body of a native block: the Rust function and its data value live in
// locals 0 and 1 of the block's closure.
unsafe extern "C" fn run_native_block_body(
    env: *mut c_void, receiver: Value, _args: *mut c_void, _block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> crate::Status {
    let closure = unsafe { crate::env::env_outer(env) };
    let address = unsafe { crate::env::env_variable(closure, 0) }.as_fixnum().unwrap_or(0) as usize;
    let data = unsafe { crate::env::env_variable(closure, 1) };
    let body: NativeBlockBody = unsafe { core::mem::transmute(address) };
    unsafe { body(env, receiver, data, native_exception, payload) }
}

/// A Proc-style block, such as an Enumerator size callback, whose body is
/// a Rust function.
/// A Proc-style block run by `function` (a CheckedMethodFn) in `env`.
///
/// # Safety
///
/// `env` is a live Env cell and `parameters` null or static descriptors.
pub(crate) unsafe fn checked_block(
    receiver: Value, env: *mut c_void, function: crate::method::CheckedMethodFn, arity: core::ffi::c_int, has_return: bool,
    parameters: *const c_void,
) -> *mut c_void {
    let _lock = crate::gc::GcLock::new();
    let block = unsafe { nat_rust_allocate_block() };
    let block_data = block_data(block);
    unsafe {
        (*block_data).checked_function = function as *const c_void;
        (*block_data).arity = arity;
        (*block_data).has_return = has_return;
        (*block_data).parameters = parameters;
        nat_rust_init_block_references(block_data.cast(), receiver);
        (*block_data.cast::<BlockReferences>()).env = env;
    }
    block
}

/// Rebinds the block's `self`.
///
/// # Safety
///
/// `block` is a live Block cell.
pub(crate) unsafe fn set_block_receiver(block: *mut c_void, receiver: Value) {
    unsafe { (*block_data(block).cast::<BlockReferences>()).receiver = receiver };
}

/// The environment a block captured.
pub(crate) unsafe fn block_env(block: *const c_void) -> *mut c_void {
    unsafe { (*block_data(block).cast::<BlockReferences>()).env }
}

pub(crate) fn native_block(receiver: Value, body: NativeBlockBody, data: Value, arity: core::ffi::c_int) -> *mut c_void {
    let _lock = crate::gc::GcLock::new();
    let closure = crate::env::nat_rust_allocate_env(core::ptr::null_mut());
    unsafe {
        crate::env::set_env_variable(closure, 0, Value::from_fixnum(body as usize as i64));
        crate::env::set_env_variable(closure, 1, data);
    }
    let block = unsafe { nat_rust_allocate_block() };
    let block_data = block_data(block);
    let run: crate::method::CheckedMethodFn = run_native_block_body;
    unsafe {
        (*block_data).checked_function = run as *const c_void;
        (*block_data).arity = arity;
        nat_rust_init_block_references(block_data.cast(), receiver);
        (*block_data.cast::<BlockReferences>()).env = closure;
    }
    block
}

/// `receiver.enum_for(method, *arguments)` with `size` as its size block.
pub(crate) fn sized_enumerator(
    env: *mut c_void, receiver: Value, method: &core::ffi::CStr, arguments: &[Value], size: Option<NativeBlockBody>, data: Value,
    native_exception: *mut c_void,
) -> crate::RubyResult<Value> {
    let name = crate::value::intern_method_name(method, native_exception)?;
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
        Some(body) => native_block(receiver, body, data, 0),
        None => core::ptr::null_mut(),
    };
    crate::send_with_block(env, receiver, c"enum_for", all.get(..count).unwrap_or(&[]), block, native_exception)
}

/// A Block cell: the cell header, then this. C++ (block.hpp) mirrors it as
/// `Block::Data` and fills it in after `nat_rust_allocate_block`.
#[repr(C)]
pub(crate) struct BlockData {
    references: [u64; 3],
    function: *const c_void,
    checked_function: *const c_void,
    arity: core::ffi::c_int,
    has_return: bool,
    block_type: u8,
    parameters: *const c_void,
}

const BLOCK_KIND: u8 = 2;
const BLOCK_DATA_OFFSET: usize = 8;
const BLOCK_SIZE: usize = BLOCK_DATA_OFFSET + core::mem::size_of::<BlockData>();

/// A zeroed Block cell for C++ to fill in.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_allocate_block() -> *mut c_void {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    let cell = unsafe { nat_rust_heap_allocate(BLOCK_SIZE) };
    if cell.is_null() {
        unsafe { abort() };
    }
    unsafe {
        cell.write(BLOCK_KIND);
        cell.wrapping_add(BLOCK_DATA_OFFSET).cast::<BlockData>().write(BlockData {
            references: [0; 3],
            function: core::ptr::null(),
            checked_function: core::ptr::null(),
            arity: 0,
            has_return: false,
            block_type: 0,
            parameters: core::ptr::null(),
        });
    }
    cell.cast()
}

const _: () = assert!(core::mem::size_of::<BlockReferences>() <= core::mem::size_of::<[u64; 3]>());
const _: () = assert!(core::mem::size_of::<BlockData>() == 56);

fn block_data(block: *const c_void) -> *mut BlockData {
    block.cast::<u8>().wrapping_add(BLOCK_DATA_OFFSET).cast_mut().cast()
}

/// # Safety
///
/// `block` must be a live Block.
pub(crate) unsafe fn nat_rust_block_descriptors(block: *const c_void) -> *const crate::method::ParamDescriptor {
    unsafe { (*block_data(block)).parameters.cast() }
}

/// Makes a block run with lambda semantics.
///
/// # Safety
///
/// `block` must be a live Block.
pub(crate) unsafe fn nat_rust_block_make_lambda(block: *mut c_void) {
    unsafe { set_block_type(block, LAMBDA_BLOCK) };
}

pub(crate) const LAMBDA_BLOCK: u8 = 1;
/// Method#to_proc: lambda semantics with a bound receiver.
pub(crate) const METHOD_PROC_BLOCK: u8 = 2;

/// # Safety
///
/// `block` is a live Block cell.
pub(crate) unsafe fn set_block_type(block: *mut c_void, block_type: u8) {
    unsafe { (*block_data(block)).block_type = block_type };
}

/// A closure environment holding `values`, for a block whose Rust body
/// reads them back with `closure_value`.
pub(crate) fn closure_env(values: &[Value]) -> *mut c_void {
    let _lock = crate::gc::GcLock::new();
    let closure = crate::env::nat_rust_allocate_env(core::ptr::null_mut());
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        unsafe { crate::env::set_env_variable(closure, index, value) };
        index = index.wrapping_add(1);
    }
    closure
}

/// Value `index` of the closure environment of the block running in `env`.
///
/// # Safety
///
/// `env` is the frame of a block built on `closure_env`.
pub(crate) unsafe fn closure_value(env: *mut c_void, index: usize) -> Value {
    unsafe { crate::env::env_variable(crate::env::env_outer(env), index) }
}

/// A block's closure environment, receiver, arity, and whether it has
/// lambda semantics.
///
/// # Safety
///
/// `block` must be a live Block cell.
pub(crate) unsafe fn block_summary(block: *const c_void) -> (*mut c_void, Value, i32, bool) {
    let references = block_data(block).cast::<BlockReferences>();
    let data = unsafe { &*block_data(block) };
    unsafe { ((*references).env, (*references).receiver, data.arity, data.block_type != 0) }
}

/// What define_method copies from a block into a new Method.
pub(crate) struct BlockMethodParts {
    pub(crate) env: *mut c_void,
    pub(crate) receiver: Value,
    pub(crate) function: *const c_void,
    pub(crate) checked_function: *const c_void,
    pub(crate) arity: core::ffi::c_int,
    pub(crate) has_return: bool,
    pub(crate) from_method: bool,
    pub(crate) parameters: *const c_void,
}

/// # Safety
///
/// `block` must be a live Block cell.
pub(crate) unsafe fn block_method_parts(block: *const c_void) -> BlockMethodParts {
    let references = block_data(block).cast::<BlockReferences>();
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
///
/// # Safety
///
/// `block` must be a live Block cell.
pub(crate) unsafe fn block_calling_env(block: *const c_void) -> *mut c_void {
    unsafe { (*block_data(block).cast::<BlockReferences>()).calling_env }
}

/// # Safety
///
/// `block` must be a live Block cell.
pub(crate) unsafe fn set_block_calling_env(block: *mut c_void, env: *mut c_void) {
    unsafe { (*block_data(block).cast::<BlockReferences>()).calling_env = env };
}

#[repr(C)]
struct BlockInvocation {
    callee: *mut c_void,
    env: *mut c_void,
    args: *mut c_void,
    passed_block: *mut c_void,
}

unsafe extern "C" fn call_block_body(context: *mut c_void, receiver: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let invocation = unsafe { &*context.cast::<BlockInvocation>() };
    let data = unsafe { &*block_data(invocation.callee) };
    if !data.checked_function.is_null() {
        let function: crate::method::CheckedMethodFn = unsafe { core::mem::transmute(data.checked_function) };
        return unsafe { function(invocation.env, receiver, invocation.args, invocation.passed_block, native_exception, payload) };
    }
    unsafe {
        crate::method::nat_rust_call_native_method_fn(
            data.function, invocation.env, receiver, invocation.args, invocation.passed_block, native_exception, payload,
        )
    }
}

/// Runs `block` with a native `Args` frame in a new frame under its
/// captured environment, retrying on `redo`.
///
/// # Safety
///
/// `block`, `env`, `args`, and `passed_block` (if not null) must be live and
/// the output slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_run_block_checked(
    block: *mut c_void, env: *mut c_void, args: *mut c_void, passed_block: *mut c_void, receiver: Value, has_receiver: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let references = block_data(block).cast::<BlockReferences>();
    let captured = unsafe { (*references).env };
    let scope = unsafe { crate::env::env_lexical_scope(captured) };
    let mut frame = crate::env::StackEnv::block_frame(captured, env, block, scope);
    unsafe { crate::args::drop_empty_native_keywords(args) };
    let mut invocation = BlockInvocation { callee: block, env: frame.as_env(), args, passed_block };
    let fiber = crate::thread_object::current_fiber();
    unsafe {
        nat_rust_run_block(
            references, core::ptr::addr_of_mut!(invocation).cast(), fiber, call_block_body, receiver, has_receiver, native_exception, payload,
        )
    }
}
