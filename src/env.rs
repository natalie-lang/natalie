use crate::{
    array_storage::{nat_rust_array_storage_resize, ArrayStorage},
    backtrace::BacktraceData, block::calling_environment, exception_object::is_local_jump,
    nat_rust_visit_cell, nat_rust_visit_value, read_outcome, throw_catch_exception::catch_tags_equal,
    write_outcome, RubyExit, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};
use core::mem::MaybeUninit;
use core::ptr::null_mut;

// Native accessors use this layout directly during the transition.
#[repr(C)]
pub(crate) struct EnvReferences {
    vars: *mut c_void,
    outer: *mut c_void,
    block: *mut c_void,
    this_block: *mut c_void,
    caller: *mut c_void,
    method: *const c_void,
    lexical_scope: *mut c_void,
    module: *mut c_void,
    exception: *mut c_void,
    last_match: Value,
    catch_tag: Value,
    has_match: bool,
    has_catch: bool,
}

const _: () = assert!(core::mem::size_of::<EnvReferences>() == 96);
const _: () = assert!(core::mem::align_of::<EnvReferences>() == 8);
const _: () = assert!(core::mem::offset_of!(EnvReferences, last_match) == 72);
const _: () = assert!(core::mem::offset_of!(EnvReferences, has_match) == 88);

#[repr(C)]
#[derive(Clone, Copy)]
struct EnvLocation {
    file: *const c_char,
    line: usize,
    transparent: bool,
    main: bool,
}

const _: () = assert!(core::mem::size_of::<EnvLocation>() == 24);
const _: () = assert!(core::mem::offset_of!(EnvLocation, transparent) == 16);

extern "C" {
    fn nat_rust_env_references(env: *const c_void) -> *const EnvReferences;
    fn nat_rust_env_prepare_raised_exception(
        env: *mut c_void,
        exception: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_local_variables_storage(variables: *mut c_void) -> *mut ArrayStorage;
    fn nat_rust_new_local_variables(
        size: usize,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_env_read_location(env: *mut c_void, location: *mut EnvLocation);
    fn nat_rust_capture_backtrace_frame(
        data: *mut c_void,
        file: *const c_char,
        line: usize,
        blocks: usize,
        method: *const c_void,
        module: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

impl EnvReferences {
    fn new(outer: *mut c_void) -> Self {
        Self {
            vars: null_mut(),
            outer,
            block: null_mut(),
            this_block: null_mut(),
            caller: null_mut(),
            method: core::ptr::null(),
            lexical_scope: null_mut(),
            module: null_mut(),
            exception: null_mut(),
            last_match: Value::NIL,
            catch_tag: Value::NIL,
            has_match: false,
            has_catch: false,
        }
    }
}

/// # Safety
///
/// The destination must point to writable native storage for an Env payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_env_references(
    destination: *mut EnvReferences,
    outer: *mut c_void,
) {
    unsafe { destination.write(EnvReferences::new(outer)) };
}

/// # Safety
///
/// The source must be a live Env payload and the destination writable storage
/// for the new Env.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_capture_env_references(
    destination: *mut EnvReferences,
    source: *const EnvReferences,
) {
    let source = unsafe { &*source };
    // A capture shares locals and lexical context. Dynamic links and
    // handlers are established by the next invocation.
    unsafe {
        destination.write(EnvReferences {
            vars: source.vars,
            block: source.block,
            method: source.method,
            lexical_scope: source.lexical_scope,
            module: source.module,
            ..EnvReferences::new(source.outer)
        })
    };
}

/// # Safety
///
/// The environment and its shared locals must be live. The caller holds the
/// native GC lock.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_var_get(
    references: *const EnvReferences,
    index: usize,
) -> Value {
    let variables = unsafe { (*references).vars };
    if variables.is_null() {
        return Value::NIL;
    }
    let storage = unsafe { &*nat_rust_local_variables_storage(variables) };
    storage.get(index).unwrap_or(Value::NIL)
}

unsafe fn set_variable(
    references: *mut EnvReferences,
    index: usize,
    allocate: bool,
    value: Value,
    native_exception: *mut c_void,
) -> RubyResult<bool> {
    let Some(size) = index.checked_add(1) else {
        return Ok(false);
    };
    let mut variables = unsafe { (*references).vars };
    if variables.is_null() {
        if !allocate {
            return Ok(false);
        }
        let mut payload = 0;
        let status = unsafe { nat_rust_new_local_variables(size, native_exception, &mut payload) };
        variables = read_outcome(status, payload)? as *mut c_void;
        unsafe { (*references).vars = variables };
    }

    let storage = unsafe { nat_rust_local_variables_storage(variables) };
    if unsafe { (*storage).len() } < size {
        if !allocate {
            return Ok(false);
        }
        unsafe { nat_rust_array_storage_resize(storage, size, Value::NIL) };
    }
    unsafe { (*storage).replace(index, value) };
    Ok(true)
}

/// # Safety
///
/// The caller holds the native GC lock and keeps the environment and value
/// live across allocation. The outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_var_set(
    references: *mut EnvReferences,
    index: usize,
    allocate: bool,
    value: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = unsafe { set_variable(references, index, allocate, value, native_exception) };
    unsafe { write_outcome(result.map(u64::from), payload) }
}

/// # Safety
///
/// The Env payload and its caller chain must be live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_env_exception(
    mut references: *const EnvReferences,
) -> *mut c_void {
    loop {
        let env = unsafe { &*references };
        if !env.exception.is_null() || env.caller.is_null() {
            return env.exception;
        }
        references = unsafe { nat_rust_env_references(env.caller) };
    }
}

/// # Safety
///
/// The environment and its caller chain must be live.
pub(crate) unsafe fn current_exception(env: *const c_void) -> *mut c_void {
    let references = unsafe { nat_rust_env_references(env) };
    unsafe { nat_rust_find_env_exception(references) }
}

/// # Safety
///
/// The environment and exception must be live. The native exception slot
/// must be writable.
pub(crate) unsafe fn raise_prepared(
    env: *mut c_void,
    exception: u64,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut result = 0;
    let status = unsafe {
        nat_rust_env_prepare_raised_exception(
            env,
            exception as *mut c_void,
            native_exception,
            &mut result,
        )
    };
    read_outcome(status, result)?;
    Err(RubyExit::Exception(exception))
}

pub(crate) struct ExceptionScope {
    env: *mut c_void,
    previous: *mut c_void,
}

impl ExceptionScope {
    /// # Safety
    ///
    /// The environment must be live and writable and the exception payload
    /// valid. The environment and saved exception must outlive the scope.
    pub(crate) unsafe fn enter(env: *mut c_void, exception: u64, in_ensure: bool) -> Self {
        let previous = unsafe { current_exception(env) };
        if !in_ensure || !unsafe { is_local_jump(exception) } {
            let references = unsafe { nat_rust_env_references(env) }.cast_mut();
            unsafe { (*references).exception = exception as *mut c_void };
        }
        Self { env, previous }
    }
}

impl Drop for ExceptionScope {
    fn drop(&mut self) {
        let references = unsafe { nat_rust_env_references(self.env) }.cast_mut();
        unsafe { (*references).exception = self.previous };
    }
}

// Yield and current-method lookup follow captured outer environments.
unsafe fn lookup_outer(
    mut current: *mut c_void,
    field: impl Fn(&EnvReferences) -> *const c_void,
) -> *const c_void {
    while !current.is_null() {
        let env = unsafe { &*nat_rust_env_references(current) };
        let value = field(env);
        if !value.is_null() {
            return value;
        }
        current = env.outer;
    }
    core::ptr::null()
}

/// # Safety
///
/// The environment and its outer chain must be live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_current_method(env: *mut c_void) -> *const c_void {
    unsafe { lookup_outer(env, |references| references.method) }
}

/// # Safety
///
/// The environment and its outer chain must be live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_nearest_block(env: *mut c_void) -> *mut c_void {
    unsafe { lookup_outer(env, |references| references.block.cast_const()) }.cast_mut()
}

/// # Safety
///
/// The environment and each block's calling environment must be live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_non_block_frame(mut current: *mut c_void) -> *mut c_void {
    loop {
        let env = unsafe { &*nat_rust_env_references(current) };
        if env.this_block.is_null() {
            return current;
        }
        let calling = unsafe { calling_environment(env.this_block) };
        if calling.is_null() {
            return current;
        }
        current = calling;
    }
}

/// # Safety
///
/// The environment and its block callers must be live. A non-null presence
/// slot must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_last_match(
    current: *mut c_void,
    present: *mut bool,
) -> Value {
    let frame = unsafe { nat_rust_env_non_block_frame(current) };
    let data = unsafe { &*nat_rust_env_references(frame) };
    if !present.is_null() {
        unsafe { present.write(data.has_match) };
    }
    if data.has_match { data.last_match } else { Value::NIL }
}

// The caller must be able to update the live environment's match fields.
unsafe fn write_match(current: *mut c_void, value: Value, present: bool) {
    let frame = unsafe { nat_rust_env_non_block_frame(current) };
    let data = unsafe { nat_rust_env_references(frame) }.cast_mut();
    unsafe {
        (*data).last_match = value;
        (*data).has_match = present;
    }
}

/// # Safety
///
/// The environment's non-block frame must be live and writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_set_last_match(current: *mut c_void, value: Value) {
    unsafe { write_match(current, value, !value.is_nil()) };
}

/// # Safety
///
/// The source and caller frames must be live, and the destination's non-block
/// match fields must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_propagate_last_match(current: *mut c_void) {
    let source = unsafe { nat_rust_env_non_block_frame(current) };
    let (caller, value, present) = {
        let data = unsafe { &*nat_rust_env_references(source) };
        (data.caller, data.last_match, data.has_match)
    };
    if !caller.is_null() {
        unsafe { write_match(caller, value, present) };
    }
}

unsafe fn location(env: *mut c_void) -> EnvLocation {
    let mut location = MaybeUninit::uninit();
    unsafe { nat_rust_env_read_location(env, location.as_mut_ptr()) };
    unsafe { location.assume_init() }
}

unsafe fn backtrace_label(
    mut current: *mut c_void,
    mut info: EnvLocation,
) -> (usize, *const c_void, *mut c_void) {
    let mut blocks = 0usize;
    loop {
        let env = unsafe { &*nat_rust_env_references(current) };
        if !info.transparent || env.outer.is_null() {
            if info.main {
                break;
            }
            if !env.method.is_null() || !env.module.is_null() {
                return (blocks, env.method, env.module);
            }
            if env.outer.is_null() {
                break;
            }
            blocks = blocks.wrapping_add(1);
        }
        current = env.outer;
        info = unsafe { location(current) };
    }
    (blocks, core::ptr::null(), null_mut())
}

/// # Safety
///
/// The caller and outer chains, the output Backtrace cell, and the outcome
/// slots must remain live for the capture.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_capture_backtrace(
    mut current: *mut c_void,
    data: *mut BacktraceData,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    while !current.is_null() {
        let info = unsafe { location(current) };
        if !info.file.is_null() {
            let (blocks, method, module) = unsafe { backtrace_label(current, info) };
            let status = unsafe {
                nat_rust_capture_backtrace_frame(
                    data.cast(), info.file, info.line, blocks, method, module,
                    native_exception, payload,
                )
            };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
        current = unsafe { (*nat_rust_env_references(current)).caller };
    }
    Status::Ok
}

/// # Safety
///
/// The environment, its caller and outer chains, the tag, and the native
/// exception slot must stay live throughout the lookup.
pub(crate) unsafe fn has_catch(
    mut current: *const c_void,
    tag: Value,
    native_exception: *mut c_void,
) -> RubyResult<bool> {
    loop {
        let env = unsafe { &*nat_rust_env_references(current) };
        if env.has_catch && unsafe { catch_tags_equal(tag, env.catch_tag, native_exception) }? {
            return Ok(true);
        }
        // Search the caller before a distinct outer environment.
        let next = if env.caller.is_null() {
            env.outer
        } else if env.outer.is_null() || env.caller == env.outer {
            env.caller
        } else {
            if unsafe { has_catch(env.caller, tag, native_exception) }? {
                return Ok(true);
            }
            env.outer
        };
        if next.is_null() {
            return Ok(false);
        }
        current = next;
    }
}

/// # Safety
///
/// The Env references and visitor must be live and the outcome slots valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_env_references(
    references: *const EnvReferences,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let references = unsafe { &*references };
    let mut children: &[*mut c_void] = &[
        references.vars,
        references.outer,
        references.block,
        references.this_block,
        references.caller,
        references.method.cast_mut(),
        references.lexical_scope,
        references.module,
    ];
    while let Some((&child, rest)) = children.split_first() {
        let status = unsafe { nat_rust_visit_cell(visitor, child, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        children = rest;
    }
    if references.has_match {
        let status =
            unsafe { nat_rust_visit_value(visitor, references.last_match, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    let status =
        unsafe { nat_rust_visit_cell(visitor, references.exception, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    if references.has_catch {
        return unsafe {
            nat_rust_visit_value(visitor, references.catch_tag, native_exception, payload)
        };
    }
    Status::Ok
}
