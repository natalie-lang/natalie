use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    array_storage::ArrayStorage, backtrace::BacktraceData, block::calling_environment, exception_object::is_local_jump,
    instance_variables::allocate, nat_rust_visit_cell, nat_rust_visit_value, read_outcome, throw_catch_exception::catch_tags_equal,
    RubyExit, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicU64, Ordering};

// Native accessors use this layout directly during the transition.
#[repr(C)]
pub(crate) struct EnvReferences {
    pub(crate) vars: Option<LocalsRef>,
    outer: Option<EnvRef>,
    block: Option<crate::block::BlockRef>,
    this_block: Option<crate::block::BlockRef>,
    caller: Option<EnvRef>,
    method: Option<crate::method::MethodRef>,
    lexical_scope: Option<crate::lexical_scope::ScopeRef>,
    module: *mut c_void,
    exception: *mut c_void,
    last_match: Value,
    catch_tag: Value,
    match_scope: Option<EnvRef>,
    match_fiber: u64,
    has_match: bool,
    has_catch: bool,
    return_target: ReturnTarget,
}

const _: () = assert!(core::mem::size_of::<EnvReferences>() == 128);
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

#[derive(Clone, Copy)]
struct EnvLocation {
    file: *const c_char,
    line: usize,
    transparent: bool,
    main: bool,
}

extern "C" {
    fn nat_rust_set_thread_current_exception(exception: *mut c_void);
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

#[repr(C)]
pub struct EnvCell {
    header: crate::gc::CellHeader,
    data: EnvData,
}

unsafe impl crate::gc::CellType for EnvCell {
    const KIND: u8 = ENV_CELL_KIND;
}

/// A live environment: a heap Env cell or a `StackEnv` frame.
pub type EnvRef = crate::gc::CellRef<EnvCell>;

const _: () = assert!(core::mem::offset_of!(EnvCell, data) == 8);

fn env_data(env: crate::env::EnvRef) -> *mut EnvData {
    unsafe { core::ptr::addr_of_mut!((*env.as_ptr()).data) }
}

/// Sets the frame the environment was called from.
pub(crate) fn set_env_caller(env: crate::env::EnvRef, caller: Option<EnvRef>) {
    unsafe { (*nat_rust_env_references(env)).caller = caller };
}

/// Sets the lexical scope constants and `def` resolve in.
pub(crate) fn set_env_lexical_scope(env: crate::env::EnvRef, scope: Option<crate::lexical_scope::ScopeRef>) {
    unsafe { (*nat_rust_env_references(env)).lexical_scope = scope };
}

/// Hides the environment from backtraces and `__method__`: it holds adapter
/// state rather than a Ruby frame.
pub(crate) fn set_env_transparent(env: crate::env::EnvRef) {
    unsafe { (*env_data(env)).transparent = true };
}

/// The method the environment's frame runs, or None outside a method.
pub(crate) fn env_method(env: crate::env::EnvRef) -> Option<crate::method::MethodRef> {
    unsafe { (*nat_rust_env_references(env)).method }
}

/// The file and line the environment is at.
pub(crate) fn env_location(env: crate::env::EnvRef) -> (*const c_char, usize) {
    let data = unsafe { &*env_data(env) };
    (data.file, data.line)
}

/// # Safety
///
/// `env` is live, and `file` is null or a NUL-terminated string that outlives
/// `env` and every Env or Binding copied from it.
pub(crate) unsafe fn set_location(env: crate::env::EnvRef, file: *const c_char, line: usize) {
    let data = unsafe { &mut *env_data(env) };
    data.file = file;
    data.line = line;
}

pub(crate) fn nat_rust_env_references(env: crate::env::EnvRef) -> *mut EnvReferences {
    env_data(env).cast()
}

// The environment pointer must refer to a live invocation frame.
pub(crate) fn caller_environment(env: crate::env::EnvRef) -> Option<EnvRef> {
    unsafe { (*nat_rust_env_references(env)).caller }
}

pub(crate) fn current_block(env: EnvRef) -> Option<crate::block::BlockRef> {
    unsafe { (*nat_rust_env_references(env)).this_block }
}

pub(crate) fn method_block(env: EnvRef) -> Option<crate::block::BlockRef> {
    unsafe { (*nat_rust_env_references(env)).block }
}

/// The frame `env` was called from, or `env` itself at the top level.
pub(crate) fn caller_or_self(env: EnvRef) -> EnvRef {
    unsafe { (*nat_rust_env_references(env)).caller }.unwrap_or(env)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ReturnTarget {
    id: i64,
    fiber: u64,
}

impl ReturnTarget {
    const NONE: Self = Self { id: 0, fiber: 0 };

    fn new() -> Self {
        // Compiler tokens and block addresses occupy the positive range.
        static NEXT_RETURN_ID: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_RETURN_ID.fetch_add(1, Ordering::Relaxed) as i64;
        if id <= 0 {
            crate::abort();
        }
        Self { id: -id, fiber: current_fiber_id() }
    }

    fn of(env: EnvRef) -> Self {
        unsafe { (*nat_rust_env_references(env)).return_target }
    }
}

/// Find the lexical return destination, then check that it is still on
/// this fiber's call stack. A closure retains the ID after its parent exits.
pub(crate) fn active_return_target(env: EnvRef) -> i64 {
    let mut enclosing = Some(env);
    while let Some(scope) = enclosing {
        let target = ReturnTarget::of(scope);
        if target != ReturnTarget::NONE {
            if target.fiber == current_fiber_id() {
                let mut caller = Some(env);
                while let Some(frame) = caller {
                    if ReturnTarget::of(frame) == target {
                        return target.id;
                    }
                    caller = caller_environment(frame);
                }
            }
            return 0;
        }
        enclosing = env_outer(scope);
    }
    0
}

/// Install an invocation-specific return destination for a method, lambda,
/// or file body, preserving any prior destination on a reused environment.
pub(crate) fn with_return_target(env: EnvRef, payload: &mut u64, body: impl FnOnce(&mut u64) -> Status) -> Status {
    let references = nat_rust_env_references(env);
    let previous = ReturnTarget::of(env);
    let target = ReturnTarget::new();
    unsafe { (*references).return_target = target };
    let status = body(payload);
    unsafe { (*references).return_target = previous };
    if matches!(status, Status::RubyException) && crate::exception_object::matches_jump(*payload, target.id) {
        return crate::method::nat_rust_method_exit_value(env, *payload, payload);
    }
    status
}

impl EnvReferences {
    fn new(outer: Option<EnvRef>) -> Self {
        Self {
            vars: None,
            outer,
            block: None,
            this_block: None,
            caller: None,
            method: None,
            lexical_scope: None,
            module: null_mut(),
            exception: null_mut(),
            last_match: Value::NIL,
            catch_tag: Value::NIL,
            match_scope: None,
            match_fiber: 0,
            has_match: false,
            has_catch: false,
            return_target: ReturnTarget::NONE,
        }
    }
}

/// # Safety
///
/// The source must be a live Env payload and the destination writable storage
/// for the new Env.
pub(crate) unsafe fn nat_rust_capture_env_references(destination: *mut EnvReferences, source: *const EnvReferences) {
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
            return_target: source.return_target,
            ..EnvReferences::new(source.outer)
        })
    };
}

/// # Safety
///
/// The environment and its shared locals must be live. The caller holds the
/// native GC lock.
pub(crate) unsafe fn nat_rust_env_var_get(references: *const EnvReferences, index: usize) -> Value {
    let Some(variables) = (unsafe { (*references).vars }) else { return Value::NIL };
    let storage = unsafe { &*nat_rust_local_variables_storage(variables) };
    storage.get(index).unwrap_or(Value::NIL)
}

/// # Safety
///
/// `references` points to the live EnvReferences of an environment.
unsafe fn set_variable(references: *mut EnvReferences, index: usize, allocate: bool, value: Value) -> RubyResult<bool> {
    let Some(size) = index.checked_add(1) else {
        return Ok(false);
    };
    let variables = match unsafe { (*references).vars } {
        Some(variables) => variables,
        None if !allocate => return Ok(false),
        None => {
            let variables = nat_rust_allocate_local_variables(size);
            unsafe { (*references).vars = Some(variables) };
            variables
        }
    };

    let storage = nat_rust_local_variables_storage(variables);
    if unsafe { (*storage).len() } < size {
        if !allocate {
            return Ok(false);
        }
        unsafe { (*storage).resize(size, Value::NIL) };
    }
    unsafe { (*storage).replace(index, value) };
    Ok(true)
}

pub(crate) fn nat_rust_find_env_exception(mut env: EnvRef) -> *mut c_void {
    loop {
        let references = unsafe { &*nat_rust_env_references(env) };
        match references.caller {
            Some(caller) if references.exception.is_null() => env = caller,
            _ => return references.exception,
        }
    }
}

pub(crate) fn current_exception(env: crate::env::EnvRef) -> *mut c_void {
    nat_rust_find_env_exception(env)
}

/// Raises `exception`, which must be an Exception (anything else aborts).
pub(crate) fn raise_exception<T>(env: crate::env::EnvRef, exception: Value) -> RubyResult<T> {
    raise_exception_with_cause(env, exception, None)
}

pub(crate) fn raise_exception_with_cause<T>(env: crate::env::EnvRef, exception: Value, cause: Option<Value>) -> RubyResult<T> {
    if !crate::object::has_object_type(exception, &[crate::object::EXCEPTION]) {
        crate::abort();
    }
    let pointer = exception.to_bits() as *mut c_void;
    let mut result = 0;
    let status = unsafe {
        nat_rust_set_thread_current_exception(pointer);
        crate::exception_object::nat_rust_prepare_exception(env, pointer, cause, &mut result)
    };
    read_outcome(status, result)?;
    Err(RubyExit::Exception(exception.to_bits()))
}

pub(crate) fn raise_prepared(env: crate::env::EnvRef, exception: u64) -> RubyResult<Value> {
    raise_exception(env, Value::from_bits(exception))
}

pub(crate) struct ExceptionScope {
    env: crate::env::EnvRef,
    previous: *mut c_void,
}

impl ExceptionScope {
    /// # Safety
    ///
    /// The environment must be live and writable and the exception payload
    /// valid. The environment and saved exception must outlive the scope.
    pub(crate) unsafe fn enter(env: crate::env::EnvRef, exception: u64, in_ensure: bool) -> Self {
        let previous = current_exception(env);
        if !in_ensure || !is_local_jump(exception) {
            let references = nat_rust_env_references(env);
            unsafe { (*references).exception = exception as *mut c_void };
        }
        Self { env, previous }
    }
}

impl Drop for ExceptionScope {
    fn drop(&mut self) {
        let references = nat_rust_env_references(self.env);
        unsafe { (*references).exception = self.previous };
    }
}

pub(crate) fn nat_rust_env_current_method(mut current: Option<EnvRef>) -> Option<crate::method::MethodRef> {
    while let Some(env) = current {
        let env = unsafe { &*nat_rust_env_references(env) };
        if env.method.is_some() {
            return env.method;
        }
        current = env.outer;
    }
    None
}

pub(crate) fn nat_rust_env_nearest_block(mut current: Option<EnvRef>) -> Option<crate::block::BlockRef> {
    while let Some(env) = current {
        let env = unsafe { &*nat_rust_env_references(env) };
        if env.block.is_some() {
            return env.block;
        }
        current = env.outer;
    }
    None
}

pub(crate) fn nat_rust_env_non_block_frame(mut current: EnvRef) -> EnvRef {
    loop {
        let env = unsafe { &*nat_rust_env_references(current) };
        let Some(this_block) = env.this_block else { return current };
        match calling_environment(this_block) {
            Some(calling) => current = calling,
            None => return current,
        }
    }
}

fn lexical_match_scope(mut current: EnvRef) -> EnvRef {
    loop {
        let env = nat_rust_env_references(current);
        // A captured scope may be read from another thread while its owner
        // updates the inline match value.
        if let Some(scope) = unsafe { (*env).match_scope } {
            return scope;
        }
        let outer = unsafe { (*env).outer };
        match outer {
            Some(outer) if unsafe { (*env).this_block.is_some() } => current = outer,
            _ => return current,
        }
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

pub(crate) fn current_fiber_id() -> u64 {
    current_match_fiber().1
}

pub(crate) fn nat_rust_share_match_scope(captured: EnvRef, current: EnvRef) {
    let scope = lexical_match_scope(current);
    let source = nat_rust_env_references(scope);
    let destination = nat_rust_env_references(captured);
    if unsafe { (*source).match_fiber } != 0 {
        unsafe { (*destination).match_scope = Some(scope) };
        return;
    }
    let (_, id) = current_match_fiber();
    // Reuse the first heap environment that captures the scope. A closure
    // can then outlive the stack frame where its match state began.
    unsafe {
        (*destination).match_fiber = id;
        (*destination).last_match = (*source).last_match;
        (*destination).has_match = (*source).has_match;
        (*source).match_scope = Some(captured);
        (*source).last_match = Value::NIL;
        (*source).has_match = false;
    }
}

fn read_match(current: EnvRef) -> (Value, bool) {
    let scope = lexical_match_scope(current);
    let data = nat_rust_env_references(scope);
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
            if record.scope == scope.as_void() {
                return (record.value, true);
            }
            entry = record.next;
        }
    }
    (Value::NIL, false)
}

/// # Safety
///
/// `scopes` points to the current fiber's live FiberMatchScopes.
unsafe fn write_foreign_match(scopes: *mut FiberMatchScopes, scope: EnvRef, value: Value, present: bool) {
    let _lock = crate::gc::GcLock::new();
    let mut link = unsafe { &raw mut (*scopes).foreign };
    while let Some(entry) = unsafe { (*link).as_mut() } {
        if entry.scope == scope.as_void() {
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
        unsafe { link.write(allocate(ForeignMatch { scope: scope.as_void(), value, next: null_mut() })) };
    }
}

// The caller must be able to update the live environment's match fields.
fn write_match(current: EnvRef, value: Value, present: bool) {
    let scope = lexical_match_scope(current);
    let data = nat_rust_env_references(scope);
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

/// `$~` in the frame `current` resolves to: the last match, or nil.
pub(crate) fn last_match(current: EnvRef) -> Value {
    let (value, has_match) = read_match(current);
    if has_match {
        value
    } else {
        Value::NIL
    }
}

/// Sets `$~` for the frame `current`.
pub(crate) fn set_last_match(current: EnvRef, value: Value) {
    write_match(current, value, !value.is_nil());
}

pub(crate) fn nat_rust_env_propagate_last_match(current: EnvRef) {
    let source = nat_rust_env_non_block_frame(current);
    if let Some(caller) = unsafe { (*nat_rust_env_references(source)).caller } {
        let (value, present) = read_match(current);
        write_match(caller, value, present);
    }
}

/// # Safety
///
/// The fiber is being destroyed and no code is using its match scopes.
pub(crate) unsafe fn nat_rust_drop_fiber_match_scopes(scopes: *mut FiberMatchScopes) {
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
pub(crate) unsafe fn nat_rust_trace_fiber_match_scopes(scopes: *const FiberMatchScopes, visitor: *mut c_void) {
    let mut entry = unsafe { (*scopes).foreign };
    while let Some(record) = unsafe { entry.as_ref() } {
        unsafe { nat_rust_visit_cell(visitor, record.scope) };
        unsafe { nat_rust_visit_value(visitor, record.value) };
        entry = record.next;
    }
}

pub(crate) fn env_file_line(env: crate::env::EnvRef) -> (*const c_char, usize) {
    let location = location(env);
    (location.file, location.line)
}

fn location(env: crate::env::EnvRef) -> EnvLocation {
    let data = unsafe { &*env_data(env) };
    let main = Some(env) == crate::global_env::global_env().main_env();
    EnvLocation { file: data.file, line: data.line, transparent: data.transparent, main }
}

fn backtrace_label(mut current: EnvRef, mut info: EnvLocation) -> (usize, Option<crate::method::MethodRef>, *mut c_void) {
    let mut blocks = 0usize;
    loop {
        let env = unsafe { &*nat_rust_env_references(current) };
        if !info.transparent || env.outer.is_none() {
            if info.main {
                break;
            }
            if env.method.is_some() || !env.module.is_null() {
                return (blocks, env.method, env.module);
            }
            if env.outer.is_none() {
                break;
            }
            blocks = blocks.wrapping_add(1);
        }
        let Some(outer) = env.outer else { break };
        current = outer;
        info = location(current);
    }
    (blocks, None, null_mut())
}

/// # Safety
///
/// The caller and outer chains, the output Backtrace cell, and the outcome
/// slots must remain live for the capture.
pub(crate) unsafe fn nat_rust_capture_backtrace(mut current: Option<EnvRef>, data: *mut BacktraceData, payload: &mut u64) -> Status {
    while let Some(env) = current {
        let info = location(env);
        if !info.file.is_null() {
            let (blocks, method, module) = backtrace_label(env, info);
            let label = match unsafe { backtrace_frame_label(method, module) } {
                Ok(label) => label,
                Err(exit) => return crate::write_outcome(Err(exit), payload),
            };
            extern "C" {
                fn strlen(text: *const core::ffi::c_char) -> usize;
            }
            unsafe {
                crate::backtrace::nat_rust_push_backtrace_frame(
                    data,
                    info.file,
                    strlen(info.file),
                    label.as_ptr().cast(),
                    label.len(),
                    blocks,
                    info.line,
                )
            };
        }
        current = unsafe { (*nat_rust_env_references(env)).caller };
    }
    Status::Ok
}

pub(crate) fn has_catch(mut current: EnvRef, tag: Value) -> RubyResult<bool> {
    loop {
        let env = unsafe { &*nat_rust_env_references(current) };
        if env.has_catch && catch_tags_equal(tag, env.catch_tag)? {
            return Ok(true);
        }
        // Search the caller before a distinct outer environment.
        let next = match (env.caller, env.outer) {
            (None, outer) => outer,
            (Some(caller), None) => Some(caller),
            (Some(caller), Some(outer)) if caller == outer => Some(caller),
            (Some(caller), outer) => {
                if has_catch(caller, tag)? {
                    return Ok(true);
                }
                outer
            }
        };
        let Some(next) = next else { return Ok(false) };
        current = next;
    }
}

/// # Safety
///
/// The Env references and visitor must be live and the outcome slots valid.
pub(crate) unsafe fn nat_rust_trace_env_references(references: *const EnvReferences, visitor: *mut c_void) {
    let references = unsafe { &*references };
    let mut children: &[*mut c_void] = &[
        crate::gc::cell_ptr(references.vars),
        crate::gc::cell_ptr(references.outer),
        crate::gc::cell_ptr(references.block),
        crate::gc::cell_ptr(references.this_block),
        crate::gc::cell_ptr(references.caller),
        crate::gc::cell_ptr(references.method),
        crate::gc::cell_ptr(references.lexical_scope),
        references.module,
        crate::gc::cell_ptr(references.match_scope),
    ];
    while let Some((&child, rest)) = children.split_first() {
        unsafe { nat_rust_visit_cell(visitor, child) };
        children = rest;
    }
    if references.has_match {
        unsafe { nat_rust_visit_value(visitor, references.last_match) };
    }
    unsafe { nat_rust_visit_cell(visitor, references.exception) };
    if references.has_catch {
        return unsafe { nat_rust_visit_value(visitor, references.catch_tag) };
    }
}

crate::rust_method::rust_method!(nat_rust_binding_source_location, |_, binding, _, _, _| {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    let env = binding_env(binding.to_bits() as *const c_void);
    let (file, line) = unsafe { ((*env).file, (*env).line) };
    let length = if file.is_null() { 0 } else { unsafe { strlen(file) } };
    let bytes = if file.is_null() { b"".as_ptr() } else { file.cast::<u8>() };
    let path = unsafe { crate::string_object::string_from_bytes(bytes, length, crate::encoding::nat_rust_undump_utf8_encoding()) }?;
    let (handle, result) = Gc::<ArrayObject>::create(2)?;
    let _lock = crate::gc::GcLock::new();
    handle.push(path);
    handle.push(Value::from_fixnum(line as i64));
    Ok(result)
});

// The environment pointer must refer to a live invocation frame.
pub(crate) fn caller_lexical_scope(env: crate::env::EnvRef) -> Option<crate::lexical_scope::ScopeRef> {
    let Some(caller) = caller_environment(env) else { return None };
    unsafe { (*nat_rust_env_references(caller)).lexical_scope }
}

crate::rust_call::rust_call!(nat_rust_propagate_last_match, |env, _, _| {
    nat_rust_env_propagate_last_match(env);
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

const _: () = assert!(core::mem::size_of::<StackEnv>() == 160);
const _: () = assert!(core::mem::offset_of!(StackEnv, references) == 8);
const _: () = assert!(core::mem::offset_of!(StackEnv, file) == 136);
const _: () = assert!(core::mem::offset_of!(StackEnv, line) == 144);
const _: () = assert!(core::mem::offset_of!(StackEnv, code_location_transparent) == 152);

// CellKind::Env in gc/cell.hpp.
const ENV_CELL_KIND: u8 = 4;

impl StackEnv {
    /// A frame with no outer environment or caller, like the root of a
    /// fiber's stack.
    pub(crate) fn detached() -> Self {
        StackEnv {
            kind: ENV_CELL_KIND,
            stack_marked: false,
            references: EnvReferences::new(None),
            file: core::ptr::null(),
            line: 0,
            code_location_transparent: false,
        }
    }

    /// The frame `Kernel#catch` runs its block in: a child of `outer`,
    /// called from it, that catches `tag`.
    pub(crate) fn catch_frame(outer: Option<EnvRef>, tag: Value) -> Self {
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
    pub(crate) fn body_frame(
        caller: Option<EnvRef>,
        scope: Option<crate::lexical_scope::ScopeRef>,
        module: *mut c_void,
        file: *const core::ffi::c_char,
    ) -> Self {
        let mut references = EnvReferences::new(None);
        references.caller = caller;
        references.lexical_scope = scope;
        references.module = module;
        StackEnv { kind: ENV_CELL_KIND, stack_marked: false, references, file, line: 0, code_location_transparent: false }
    }

    /// The frame a method body runs in: a child of the method's closure
    /// (if any), called from `caller`, at the caller's location.
    pub(crate) fn method_frame(
        outer: Option<EnvRef>,
        caller: Option<EnvRef>,
        method: crate::method::MethodRef,
        scope: Option<crate::lexical_scope::ScopeRef>,
        block: Option<crate::block::BlockRef>,
        file: *const core::ffi::c_char,
        line: usize,
    ) -> Self {
        let mut references = EnvReferences::new(outer);
        references.caller = caller;
        references.method = Some(method);
        references.lexical_scope = scope;
        references.block = block;
        StackEnv { kind: ENV_CELL_KIND, stack_marked: false, references, file, line, code_location_transparent: false }
    }

    /// The frame a block body runs in: a child of the block's captured
    /// environment, called from `caller`.
    pub(crate) fn block_frame(
        outer: Option<EnvRef>,
        caller: Option<EnvRef>,
        block: Option<crate::block::BlockRef>,
        scope: Option<crate::lexical_scope::ScopeRef>,
    ) -> Self {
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

    pub(crate) fn as_env(&mut self) -> EnvRef {
        unsafe { EnvRef::new_unchecked((self as *mut Self).cast()) }
    }
}

// A Binding is an object header followed by a copy of the Env it captured.
// Rust lays the object out itself; there's no C++ class.
#[repr(C)]
struct BindingObject {
    base: crate::object::RObject,
    env: StackEnv,
}

unsafe impl crate::object::ObjectType for BindingObject {
    const TYPE: core::ffi::c_int = BINDING;
}

const _: () = assert!(core::mem::offset_of!(BindingObject, env) == 48);
const BINDING_SIZE: usize = core::mem::size_of::<BindingObject>();
const BINDING: core::ffi::c_int = 3;

fn binding_env(binding: *const c_void) -> *mut StackEnv {
    let Some(object) = crate::object::Gc::<BindingObject>::from_value_of_types(Value::from_bits(binding as u64), &[BINDING]) else {
        crate::abort()
    };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).env) as *mut StackEnv }
}

/// A new Binding holding a copy of `env`, made like the C++ Env copy
/// constructor: shared locals and lexical context, the same location.
pub(crate) fn new_binding(env: crate::env::EnvRef) -> RubyResult<Value> {
    let klass = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Binding);
    let cell = crate::object::allocate_object(klass, BINDING, BINDING_SIZE)?;
    let source = env.as_ptr().cast::<StackEnv>();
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

/// # Safety
///
/// `object` is a live Binding cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_binding_payload(object: *const c_void, visitor: *mut c_void) {
    unsafe { nat_rust_trace_env_references(&(*binding_env(object)).references, visitor) }
}

/// The frame's label after any "block in " prefixes: the method name,
/// "<class:Name>"/"<module:Name>" for a class body, or "<main>".
///
/// # Safety
///
/// `module` is null or a live module or class.
unsafe fn backtrace_frame_label(method: Option<crate::method::MethodRef>, module: *mut c_void) -> RubyResult<crate::byte_buffer::Bytes> {
    let mut label = crate::byte_buffer::Bytes::new();
    let push_bytes = |label: &mut crate::byte_buffer::Bytes, bytes: *const u8, length: usize| {
        let mut index = 0;
        while index < length {
            label.push(unsafe { bytes.wrapping_add(index).read() });
            index = index.wrapping_add(1);
        }
    };
    if let Some(method) = method {
        let name = crate::method::method_name(method);
        push_bytes(&mut label, name.as_ptr(), name.len());
    } else if !module.is_null() {
        if let Some(name) = crate::module_object::local_module_name(module) {
            let class = crate::object::type_of(Value::from_bits(module as u64)) == crate::object::CLASS;
            label.extend(if class { b"<class:" } else { b"<module:" });
            push_bytes(&mut label, name.as_ptr(), name.len());
            label.push(b'>');
        } else {
            let inspected = crate::module_object::module_name(module, true)?.unwrap_or(Value::NIL);
            let string = inspected.to_bits() as *mut c_void;
            let span_copy = crate::string_object::string_to_vec(string);
            push_bytes(&mut label, span_copy.as_ptr(), span_copy.len());
        }
    } else {
        label.extend(b"<main>");
    }
    Ok(label)
}

const LOCAL_VARIABLES_KIND: u8 = 9;
#[repr(C)]
pub(crate) struct LocalVariablesCell {
    header: crate::gc::CellHeader,
    data: ArrayStorage,
}

unsafe impl crate::gc::CellType for LocalVariablesCell {
    const KIND: u8 = LOCAL_VARIABLES_KIND;
}

/// A live LocalVariables cell.
pub(crate) type LocalsRef = crate::gc::CellRef<LocalVariablesCell>;

const _: () = assert!(core::mem::offset_of!(LocalVariablesCell, data) == 8);
const LOCAL_VARIABLES_SIZE: usize = core::mem::size_of::<LocalVariablesCell>();

/// A LocalVariables cell holding `size` nils.
pub(crate) fn nat_rust_allocate_local_variables(size: usize) -> LocalsRef {
    let cell = crate::gc::nat_rust_heap_allocate(LOCAL_VARIABLES_SIZE);
    if cell.is_null() {
        crate::abort();
    }
    unsafe { cell.write(LOCAL_VARIABLES_KIND) };
    let variables = unsafe { LocalsRef::new_unchecked(cell.cast()) };
    let storage = nat_rust_local_variables_storage(variables);
    unsafe { storage.write(ArrayStorage::empty()) };
    let mut index = 0;
    while index < size {
        unsafe { (*storage).push(Value::NIL) };
        index = index.wrapping_add(1);
    }
    variables
}

fn nat_rust_local_variables_storage(variables: LocalsRef) -> *mut ArrayStorage {
    unsafe { core::ptr::addr_of_mut!((*variables.as_ptr()).data) }
}

fn allocate_env_cell() -> *mut StackEnv {
    let cell = crate::gc::nat_rust_heap_allocate(core::mem::size_of::<StackEnv>());
    if cell.is_null() {
        crate::abort();
    }
    cell.cast()
}

/// A heap Env whose lexical parent is `outer` (or none).
pub(crate) fn nat_rust_allocate_env(outer: Option<EnvRef>) -> EnvRef {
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
    unsafe { EnvRef::new_unchecked(cell.cast()) }
}

/// A heap copy of `source` for a closure: shared locals and lexical
/// context, and the same location.
pub(crate) fn nat_rust_copy_env(source: EnvRef) -> EnvRef {
    let source = source.as_ptr().cast::<StackEnv>();
    let cell = allocate_env_cell();
    unsafe {
        cell.write(StackEnv {
            kind: ENV_CELL_KIND,
            stack_marked: false,
            references: EnvReferences::new(None),
            file: (*source).file,
            line: (*source).line,
            code_location_transparent: (*source).code_location_transparent,
        });
        nat_rust_capture_env_references(core::ptr::addr_of_mut!((*cell).references), core::ptr::addr_of!((*source).references));
    }
    unsafe { EnvRef::new_unchecked(cell.cast()) }
}

/// The environment's lexical scope.
pub(crate) fn env_lexical_scope(env: crate::env::EnvRef) -> Option<crate::lexical_scope::ScopeRef> {
    unsafe { (*nat_rust_env_references(env)).lexical_scope }
}

/// Local variable `index` of `env`'s shared locals (nil if unset).
pub(crate) fn env_variable(env: crate::env::EnvRef, index: usize) -> Value {
    unsafe { nat_rust_env_var_get(nat_rust_env_references(env), index) }
}

/// Sets local variable `index` of `env`, allocating its locals if needed.
pub(crate) fn set_env_variable(env: crate::env::EnvRef, index: usize, value: Value) {
    let _ = unsafe { set_variable(nat_rust_env_references(env), index, true, value) };
}

/// Sets the exception `$!` reads in this frame and the frames it calls.
pub(crate) fn set_env_exception(env: crate::env::EnvRef, exception: Value) {
    unsafe { (*nat_rust_env_references(env)).exception = exception.to_bits() as *mut c_void };
}

/// The environment's lexical parent.
pub(crate) fn env_outer(env: crate::env::EnvRef) -> Option<EnvRef> {
    unsafe { (*nat_rust_env_references(env)).outer }
}
