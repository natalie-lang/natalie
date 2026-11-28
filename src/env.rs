use crate::{
    array_storage::{nat_rust_array_storage_resize, ArrayStorage},
    backtrace::BacktraceData, block::calling_environment, exception_object::is_local_jump,
    instance_variables::allocate,
    nat_rust_visit_cell, nat_rust_visit_value, read_outcome, throw_catch_exception::catch_tags_equal,
    write_outcome, RubyExit, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};
use core::mem::MaybeUninit;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicU64, Ordering};

// Native accessors use this layout directly during the transition.
#[repr(C)]
pub(crate) struct EnvReferences {
    pub(crate) vars: *mut c_void,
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
    match_scope: *mut c_void,
    match_fiber: u64,
    has_match: bool,
    has_catch: bool,
}

const _: () = assert!(core::mem::size_of::<EnvReferences>() == 112);
const _: () = assert!(core::mem::align_of::<EnvReferences>() == 8);
const _: () = assert!(core::mem::offset_of!(EnvReferences, last_match) == 72);
const _: () = assert!(core::mem::offset_of!(EnvReferences, has_match) == 104);

#[repr(C)]
struct ForeignMatch {
    scope: *mut c_void,
    value: Value,
    next: *mut ForeignMatch,
}

// Keep this layout in sync with fiber_object.hpp.
#[repr(C)]
pub(crate) struct FiberMatchScopes {
    id: u64,
    foreign: *mut ForeignMatch,
}

const _: () = assert!(core::mem::size_of::<FiberMatchScopes>() == 16);
static NEXT_MATCH_FIBER: AtomicU64 = AtomicU64::new(2);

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
    fn nat_rust_env_prepare_raised_exception(
        env: *mut c_void,
        exception: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn free(address: *mut c_void);
}

// An Env cell: the cell header, then these fields. object_layout.cpp checks
// the offsets.
#[repr(C)]
struct EnvData {
    references: EnvReferences,
    file: *const c_char,
    line: usize,
    transparent: bool,
}

const ENV_DATA_OFFSET: usize = 8;

fn env_data(env: *const c_void) -> *mut EnvData {
    env.cast::<u8>().wrapping_add(ENV_DATA_OFFSET).cast_mut().cast()
}

/// Sets the frame the environment was called from.
pub(crate) unsafe fn set_env_caller(env: *mut c_void, caller: *mut c_void) {
    unsafe { (*nat_rust_env_references(env).cast_mut()).caller = caller };
}

/// Sets the lexical scope constants and `def` resolve in.
pub(crate) unsafe fn set_env_lexical_scope(env: *mut c_void, scope: *mut c_void) {
    unsafe { (*nat_rust_env_references(env).cast_mut()).lexical_scope = scope };
}

/// Hides the environment from backtraces and `__method__`: it holds adapter
/// state rather than a Ruby frame.
pub(crate) unsafe fn set_env_transparent(env: *mut c_void) {
    unsafe { (*env_data(env)).transparent = true };
}

/// The method the environment's frame runs, or null outside a method.
pub(crate) unsafe fn env_method(env: *mut c_void) -> *const c_void {
    unsafe { (*nat_rust_env_references(env)).method }
}

/// The file and line the environment is at.
pub(crate) unsafe fn env_location(env: *mut c_void) -> (*const c_char, usize) {
    let data = unsafe { &*env_data(env) };
    (data.file, data.line)
}

pub(crate) unsafe fn set_location(env: *mut c_void, file: *const c_char, line: usize) {
    let data = unsafe { &mut *env_data(env) };
    data.file = file;
    data.line = line;
}

pub(crate) unsafe fn nat_rust_env_references(env: *const c_void) -> *const EnvReferences {
    env_data(env).cast()
}

unsafe fn nat_rust_env_read_location(env: *mut c_void, location: *mut EnvLocation) {
    let data = unsafe { &*env_data(env) };
    let main = env == unsafe { (*crate::global_env::global_env_data()).main_env };
    unsafe { location.write(EnvLocation { file: data.file, line: data.line, transparent: data.transparent, main }) };
}

// The environment pointer must refer to a live invocation frame.
pub(crate) unsafe fn caller_environment(env: *mut c_void) -> *mut c_void {
    unsafe { (*nat_rust_env_references(env)).caller }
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
            match_scope: null_mut(),
            match_fiber: 0,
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
    _native_exception: *mut c_void,
) -> RubyResult<bool> {
    let Some(size) = index.checked_add(1) else {
        return Ok(false);
    };
    let mut variables = unsafe { (*references).vars };
    if variables.is_null() {
        if !allocate {
            return Ok(false);
        }
        variables = nat_rust_allocate_local_variables(size);
        unsafe { (*references).vars = variables };
    }

    let storage = nat_rust_local_variables_storage(variables);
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

unsafe fn lexical_match_scope(mut current: *mut c_void) -> *mut c_void {
    loop {
        let env = unsafe { nat_rust_env_references(current) };
        // A captured scope may be read from another thread while its owner
        // updates the inline match value.
        let scope = unsafe { (*env).match_scope };
        if !scope.is_null() {
            return scope;
        }
        let outer = unsafe { (*env).outer };
        if unsafe { (*env).this_block.is_null() } || outer.is_null() {
            return current;
        }
        current = outer;
    }
}

fn current_match_fiber() -> (*mut FiberMatchScopes, u64) {
    let scopes = crate::fiber_object::current_match_scopes().cast::<FiberMatchScopes>();
    if scopes.is_null() {
        return (scopes, 1); // Bootstrap code can run before the main fiber exists.
    }
    let mut id = unsafe { (*scopes).id };
    if id == 0 {
        id = NEXT_MATCH_FIBER.fetch_add(1, Ordering::Relaxed);
        unsafe { (*scopes).id = id };
    }
    (scopes, id)
}

/// # Safety
///
/// The native caller holds the GC lock. The destination is a live heap Env.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_share_match_scope(captured: *mut c_void, current: *mut c_void) {
    let scope = unsafe { lexical_match_scope(current) };
    let source = unsafe { nat_rust_env_references(scope) }.cast_mut();
    let destination = unsafe { nat_rust_env_references(captured) }.cast_mut();
    if unsafe { (*source).match_fiber } != 0 {
        unsafe { (*destination).match_scope = scope };
        return;
    }
    let (_, id) = current_match_fiber();
    // Reuse the first heap environment that captures the scope. A closure
    // can then outlive the stack frame where its match state began.
    unsafe {
        (*destination).match_fiber = id;
        (*destination).last_match = (*source).last_match;
        (*destination).has_match = (*source).has_match;
        (*source).match_scope = captured;
        (*source).last_match = Value::NIL;
        (*source).has_match = false;
    }
}

unsafe fn read_match(current: *mut c_void) -> (Value, bool) {
    let scope = unsafe { lexical_match_scope(current) };
    let data = unsafe { nat_rust_env_references(scope) };
    let owner = unsafe { (*data).match_fiber };
    if owner == 0 {
        return unsafe { ((*data).last_match, (*data).has_match) };
    }
    let (scopes, id) = current_match_fiber();
    if id == owner {
        return unsafe { ((*data).last_match, (*data).has_match) };
    }
    if !scopes.is_null() {
        let mut entry = unsafe { (*scopes).foreign };
        while let Some(record) = unsafe { entry.as_ref() } {
            if record.scope == scope {
                return (record.value, true);
            }
            entry = record.next;
        }
    }
    (Value::NIL, false)
}

/// # Safety
///
/// The environment and its lexical scope must be live. A non-null presence
/// slot must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_last_match(
    current: *mut c_void,
    present: *mut bool,
) -> Value {
    let (value, has_match) = unsafe { read_match(current) };
    if !present.is_null() {
        unsafe { present.write(has_match) };
    }
    if has_match { value } else { Value::NIL }
}


unsafe fn write_foreign_match(scopes: *mut FiberMatchScopes, scope: *mut c_void, value: Value, present: bool) {
    let _lock = crate::gc::GcLock::new();
    let mut link = unsafe { &raw mut (*scopes).foreign };
    while let Some(entry) = unsafe { (*link).as_mut() } {
        if entry.scope == scope {
            if present {
                entry.value = value;
            } else {
                let previous = unsafe { *link };
                unsafe {
                    link.write(entry.next);
                    free(previous.cast());
                }
            }
            return;
        }
        link = &raw mut entry.next;
    }
    if present {
        unsafe { link.write(allocate(ForeignMatch { scope, value, next: null_mut() })) };
    }
}

// The caller must be able to update the live environment's match fields.
unsafe fn write_match(current: *mut c_void, value: Value, present: bool) {
    let scope = unsafe { lexical_match_scope(current) };
    let data = unsafe { nat_rust_env_references(scope) }.cast_mut();
    let owner = unsafe { (*data).match_fiber };
    if owner != 0 {
        let (scopes, id) = current_match_fiber();
        if owner != id && !scopes.is_null() {
            unsafe { write_foreign_match(scopes, scope, value, present) };
            return;
        }
    }
    unsafe {
        (*data).last_match = value;
        (*data).has_match = present;
    }
}

/// # Safety
///
/// The environment's lexical match scope must be live and writable.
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
    let caller = unsafe { (*nat_rust_env_references(source)).caller };
    if !caller.is_null() {
        let (value, present) = unsafe { read_match(current) };
        unsafe { write_match(caller, value, present) };
    }
}

/// # Safety
///
/// The fiber is being destroyed and no code is using its match scopes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_fiber_match_scopes(scopes: *mut FiberMatchScopes) {
    let mut entry = unsafe { (*scopes).foreign };
    while !entry.is_null() {
        let next = unsafe { (*entry).next };
        unsafe { free(entry.cast()) };
        entry = next;
    }
}

/// # Safety
///
/// The GC holds the lock, the fiber is live, and outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_fiber_match_scopes(
    scopes: *const FiberMatchScopes, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let mut entry = unsafe { (*scopes).foreign };
    while let Some(record) = unsafe { entry.as_ref() } {
        let status = unsafe { nat_rust_visit_cell(visitor, record.scope, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        let status = unsafe { nat_rust_visit_value(visitor, record.value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        entry = record.next;
    }
    Status::Ok
}

/// # Safety
///
/// The environment is a live invocation frame.
pub(crate) unsafe fn env_file_line(env: *mut c_void) -> (*const c_char, usize) {
    let location = unsafe { location(env) };
    (location.file, location.line)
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
            let label = match unsafe { backtrace_frame_label(method, module, native_exception) } {
                Ok(label) => label,
                Err(exit) => return unsafe { crate::write_outcome(Err(exit), payload) },
            };
            extern "C" {
                fn strlen(text: *const core::ffi::c_char) -> usize;
            }
            unsafe {
                crate::backtrace::nat_rust_push_backtrace_frame(
                    data, info.file, strlen(info.file), label.data.cast(), label.length, blocks, info.line,
                )
            };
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
        references.match_scope,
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

crate::rust_method::rust_method!(nat_rust_binding_source_location, |_, binding, _, _, _, ne| {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
        fn nat_rust_undump_utf8_encoding() -> *mut c_void;
    }
    let env = binding_env(binding.to_bits() as *const c_void);
    let (file, line) = unsafe { ((*env).file, (*env).line) };
    let length = if file.is_null() { 0 } else { unsafe { strlen(file) } };
    let bytes = if file.is_null() { b"".as_ptr() } else { file.cast::<u8>() };
    let path = crate::string_object::string_from_bytes(bytes, length, unsafe { nat_rust_undump_utf8_encoding() }, ne)?;
    let (handle, result) = crate::array_object::ArrayHandle::create(2, ne)?;
    let _lock = crate::gc::GcLock::new();
    unsafe {
        handle.push_locked(path);
        handle.push_locked(Value::from_fixnum(line as i64));
    }
    Ok(result)
});

// The environment pointer must refer to a live invocation frame.
pub(crate) unsafe fn caller_lexical_scope(env: *mut c_void) -> *mut c_void {
    unsafe { (*nat_rust_env_references(caller_environment(env))).lexical_scope }
}

crate::rust_call::rust_call!(nat_rust_propagate_last_match, |env, _, _, _| {
    unsafe { nat_rust_env_propagate_last_match(env) };
    Ok(Value::NIL)
});

// An Env on the Rust stack, laid out like the C++ Env (a Cell header, the
// references, then the location fields); object_layout.cpp checks the
// layout. Like C++ stack Envs, the collector finds it by scanning the stack.
#[repr(C)]
pub(crate) struct StackEnv {
    kind: u8,
    stack_marked: bool,
    references: EnvReferences,
    file: *const core::ffi::c_char,
    line: usize,
    code_location_transparent: bool,
}

const _: () = assert!(core::mem::size_of::<StackEnv>() == 144);
const _: () = assert!(core::mem::offset_of!(StackEnv, references) == 8);
const _: () = assert!(core::mem::offset_of!(StackEnv, file) == 120);
const _: () = assert!(core::mem::offset_of!(StackEnv, line) == 128);
const _: () = assert!(core::mem::offset_of!(StackEnv, code_location_transparent) == 136);

// CellKind::Env in gc/cell.hpp.
const ENV_CELL_KIND: u8 = 4;

impl StackEnv {
    /// A frame with no outer environment or caller, like the root of a
    /// fiber's stack.
    pub(crate) fn detached() -> Self {
        StackEnv {
            kind: ENV_CELL_KIND,
            stack_marked: false,
            references: EnvReferences::new(null_mut()),
            file: core::ptr::null(),
            line: 0,
            code_location_transparent: false,
        }
    }

    /// The frame `Kernel#catch` runs its block in: a child of `outer`,
    /// called from it, that catches `tag`.
    pub(crate) fn catch_frame(outer: *mut c_void, tag: Value) -> Self {
        let mut references = EnvReferences::new(outer);
        references.caller = outer;
        references.catch_tag = tag;
        references.has_catch = true;
        StackEnv {
            kind: ENV_CELL_KIND,
            stack_marked: false,
            references,
            file: core::ptr::null(),
            line: 0,
            code_location_transparent: false,
        }
    }

    /// The frame a class or module body, or a loaded file, runs in: called
    /// from `caller`, resolving constants in `scope`.
    pub(crate) fn body_frame(caller: *mut c_void, scope: *mut c_void, module: *mut c_void, file: *const core::ffi::c_char) -> Self {
        let mut references = EnvReferences::new(null_mut());
        references.caller = caller;
        references.lexical_scope = scope;
        references.module = module;
        StackEnv { kind: ENV_CELL_KIND, stack_marked: false, references, file, line: 0, code_location_transparent: false }
    }

    /// The frame a method body runs in: a child of the method's closure
    /// (if any), called from `caller`, at the caller's location.
    pub(crate) fn method_frame(
        outer: *mut c_void, caller: *mut c_void, method: *const c_void, scope: *mut c_void, block: *mut c_void,
        file: *const core::ffi::c_char, line: usize,
    ) -> Self {
        let mut references = EnvReferences::new(outer);
        references.caller = caller;
        references.method = method;
        references.lexical_scope = scope;
        references.block = block;
        StackEnv { kind: ENV_CELL_KIND, stack_marked: false, references, file, line, code_location_transparent: false }
    }

    /// The frame a block body runs in: a child of the block's captured
    /// environment, called from `caller`.
    pub(crate) fn block_frame(outer: *mut c_void, caller: *mut c_void, block: *mut c_void, scope: *mut c_void) -> Self {
        let mut references = EnvReferences::new(outer);
        references.caller = caller;
        references.this_block = block;
        references.lexical_scope = scope;
        StackEnv {
            kind: ENV_CELL_KIND,
            stack_marked: false,
            references,
            file: core::ptr::null(),
            line: 0,
            code_location_transparent: false,
        }
    }

    pub(crate) fn as_env(&mut self) -> *mut c_void {
        (self as *mut Self).cast()
    }
}

// A Binding is an object header followed by a copy of the Env it captured.
// Rust lays the object out itself; there's no C++ class.
const BINDING_ENV_OFFSET: usize = 48;
const BINDING_SIZE: usize = BINDING_ENV_OFFSET + core::mem::size_of::<StackEnv>();
const BINDING: core::ffi::c_int = 3;

fn binding_env(binding: *const c_void) -> *mut StackEnv {
    binding.cast::<u8>().wrapping_add(BINDING_ENV_OFFSET).cast_mut().cast()
}

/// A new Binding holding a copy of `env`, made like the C++ Env copy
/// constructor: shared locals and lexical context, the same location.
pub(crate) fn new_binding(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Binding) };
    let cell = crate::object::allocate_object(klass, BINDING, BINDING_SIZE, native_exception)?;
    let source = env.cast::<StackEnv>();
    let destination = binding_env(cell.cast());
    unsafe {
        (*destination).kind = ENV_CELL_KIND;
        nat_rust_capture_env_references(&mut (*destination).references, &(*source).references);
        (*destination).file = (*source).file;
        (*destination).line = (*source).line;
        (*destination).code_location_transparent = (*source).code_location_transparent;
    }
    Ok(Value::from_bits(cell as u64))
}

pub(crate) unsafe fn trace_binding_payload(
    object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> crate::Status {
    unsafe { nat_rust_trace_env_references(&(*binding_env(object)).references, visitor, native_exception, payload) }
}

// The frame's label after any "block in " prefixes: the method name,
// "<class:Name>"/"<module:Name>" for a class body, or "<main>".
unsafe fn backtrace_frame_label(
    method: *const c_void, module: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<crate::byte_buffer::Bytes> {
    let mut label = crate::byte_buffer::Bytes::new();
    let push_bytes = |label: &mut crate::byte_buffer::Bytes, bytes: *const u8, length: usize| {
        let mut index = 0;
        while index < length {
            label.push(unsafe { bytes.wrapping_add(index).read() });
            index = index.wrapping_add(1);
        }
    };
    if !method.is_null() {
        let (bytes, length) = unsafe { crate::method::method_name_bytes(method) };
        push_bytes(&mut label, bytes, length);
    } else if !module.is_null() {
        let identity = crate::module_object::identity_of(module);
        let mut length = 0;
        let name = unsafe { crate::module_object::nat_rust_local_module_name(identity, &mut length) };
        if name.is_null() {
            let inspected = crate::module_object::module_name(module, true, native_exception)?.unwrap_or(Value::NIL);
            let string = inspected.to_bits() as *mut c_void;
            push_bytes(&mut label, unsafe { crate::string_object::string_bytes_address(string) }, unsafe { crate::string_object::string_length_at(string) });
        } else {
            let class = unsafe { crate::object::nat_rust_value_type(Value::from_bits(module as u64)) } == crate::object::CLASS;
            label.extend(if class { b"<class:" } else { b"<module:" });
            push_bytes(&mut label, name, length);
            label.push(b'>');
        }
    } else {
        label.extend(b"<main>");
    }
    Ok(label)
}

const LOCAL_VARIABLES_KIND: u8 = 9;
const LOCAL_VARIABLES_STORAGE_OFFSET: usize = 8;
const LOCAL_VARIABLES_SIZE: usize = LOCAL_VARIABLES_STORAGE_OFFSET + core::mem::size_of::<ArrayStorage>();

/// A LocalVariables cell holding `size` nils.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_allocate_local_variables(size: usize) -> *mut c_void {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    let cell = unsafe { nat_rust_heap_allocate(LOCAL_VARIABLES_SIZE) };
    if cell.is_null() {
        unsafe { abort() };
    }
    unsafe { cell.write(LOCAL_VARIABLES_KIND) };
    let storage = nat_rust_local_variables_storage(cell.cast());
    unsafe { storage.write(ArrayStorage::empty()) };
    let mut index = 0;
    while index < size {
        unsafe { (*storage).push(Value::NIL) };
        index = index.wrapping_add(1);
    }
    cell.cast()
}

fn nat_rust_local_variables_storage(variables: *mut c_void) -> *mut ArrayStorage {
    variables.cast::<u8>().wrapping_add(LOCAL_VARIABLES_STORAGE_OFFSET).cast()
}

fn allocate_env_cell() -> *mut StackEnv {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    let cell = unsafe { nat_rust_heap_allocate(core::mem::size_of::<StackEnv>()) };
    if cell.is_null() {
        unsafe { abort() };
    }
    cell.cast()
}

/// A heap Env whose lexical parent is `outer` (or none).
#[no_mangle]
pub(crate) extern "C" fn nat_rust_allocate_env(outer: *mut c_void) -> *mut c_void {
    let cell = allocate_env_cell();
    unsafe {
        cell.write(StackEnv {
            kind: ENV_CELL_KIND,
            stack_marked: false,
            references: EnvReferences::new(outer),
            file: core::ptr::null(),
            line: 0,
            code_location_transparent: false,
        })
    };
    cell.cast()
}

/// A heap copy of `source` for a closure: shared locals and lexical
/// context, and the same location.
///
/// # Safety
///
/// `source` must be a live Env.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_copy_env(source: *const c_void) -> *mut c_void {
    let source = source.cast::<StackEnv>();
    let cell = allocate_env_cell();
    unsafe {
        cell.write(StackEnv {
            kind: ENV_CELL_KIND,
            stack_marked: false,
            references: EnvReferences::new(core::ptr::null_mut()),
            file: (*source).file,
            line: (*source).line,
            code_location_transparent: (*source).code_location_transparent,
        });
        nat_rust_capture_env_references(core::ptr::addr_of_mut!((*cell).references), core::ptr::addr_of!((*source).references));
    }
    cell.cast()
}

/// The environment's lexical scope.
///
/// # Safety
///
/// `env` must be a live Env.
pub(crate) unsafe fn env_lexical_scope(env: *mut c_void) -> *mut c_void {
    unsafe { (*nat_rust_env_references(env)).lexical_scope }
}

/// Local variable `index` of `env`'s shared locals (nil if unset).
///
/// # Safety
///
/// `env` must be a live Env.
pub(crate) unsafe fn env_variable(env: *mut c_void, index: usize) -> Value {
    unsafe { nat_rust_env_var_get(nat_rust_env_references(env), index) }
}

/// Sets local variable `index` of `env`, allocating its locals if needed.
///
/// # Safety
///
/// `env` must be a live Env.
pub(crate) unsafe fn set_env_variable(env: *mut c_void, index: usize, value: Value) {
    let _ = unsafe { set_variable(nat_rust_env_references(env).cast_mut(), index, true, value, null_mut()) };
}

/// The environment's lexical parent.
///
/// # Safety
///
/// `env` must be a live Env.
pub(crate) unsafe fn env_outer(env: *mut c_void) -> *mut c_void {
    unsafe { (*nat_rust_env_references(env)).outer }
}
