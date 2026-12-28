use crate::array_object::ArrayObject;
use alloc::{boxed::Box, vec::Vec};

use crate::object::Gc;
use crate::{
    backtrace::BacktraceData, block::calling_environment, nat_rust_visit_cell, nat_rust_visit_value, read_outcome,
    throw_catch_exception::catch_tags_equal, RubyExit, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

// Static LLVM metadata for a Ruby block or method. Both paths are
// NUL-terminated constants. Evaluated code has no absolute path.
#[repr(C)]
pub(crate) struct SourceRange {
    pub(crate) path: *const c_char,
    pub(crate) absolute_path: *const c_char,
    pub(crate) start_line: i32,
    pub(crate) start_column: i32,
    pub(crate) end_line: i32,
    pub(crate) end_column: i32,
}

// Stack frames and captured environments use the same reference layout.
#[repr(C)]
pub(crate) struct EnvReferences {
    vars: AtomicPtr<LocalVariablesCell>,
    outer: Option<EnvRef>,
    block: Option<crate::block::BlockRef>,
    this_block: Option<crate::block::BlockRef>,
    caller: Option<EnvRef>,
    method: Option<crate::method::MethodRef>,
    refinements: Option<Gc<ArrayObject>>,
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
    compiled: Option<(crate::method::CheckedMethodFn, Option<&'static SourceRange>)>,
    // A block may run with a different self while retaining its method's super lookup.
    method_receiver: Value,
}

const _: () = assert!(core::mem::size_of::<EnvReferences>() == 160);
const _: () = assert!(core::mem::align_of::<EnvReferences>() == 8);
const _: () = assert!(core::mem::offset_of!(EnvReferences, last_match) == 80);
const _: () = assert!(core::mem::offset_of!(EnvReferences, has_match) == 112);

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
    caller_environment(env).unwrap_or(env)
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
    crate::throw_catch_exception::consume_jump(status, payload, target.id)
}

impl EnvReferences {
    fn new(outer: Option<EnvRef>) -> Self {
        Self {
            vars: AtomicPtr::new(null_mut()),
            outer,
            block: None,
            this_block: None,
            caller: None,
            method: None,
            refinements: None,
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
            compiled: None,
            method_receiver: Value::NIL,
        }
    }
}

// The body and its local next target are native metadata. Keep them
// out of the Ruby locals table, including when define_method copies a block.
pub(crate) fn compiled_body(closure: EnvRef) -> (crate::method::CheckedMethodFn, Option<&'static SourceRange>) {
    unsafe { (*nat_rust_env_references(closure)).compiled }.unwrap_or_else(|| crate::abort())
}

// The environment owns the pointer. Captures share the same locals cell,
// and growing a binding never moves the slots already visible to closures.
fn locals(env: EnvRef) -> Option<LocalsRef> {
    let ptr = unsafe { (*nat_rust_env_references(env)).vars.load(Ordering::Acquire) };
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { LocalsRef::new_unchecked(ptr.cast()) })
}

pub(crate) fn build_locals(env: EnvRef, size: usize) {
    let variables = (size != 0).then(|| allocate_local_variables(size));
    unsafe { (*nat_rust_env_references(env)).vars.store(crate::gc::cell_ptr(variables).cast(), Ordering::Release) };
}

pub(crate) fn ensure_locals(env: EnvRef, size: usize) -> LocalsRef {
    if let Some(variables) = locals(env) {
        return variables;
    }
    let _lock = crate::gc::GcLock::new();
    locals(env).unwrap_or_else(|| {
        let variables = allocate_local_variables(size);
        unsafe { (*nat_rust_env_references(env)).vars.store(variables.as_ptr(), Ordering::Release) };
        variables
    })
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
    pub(crate) unsafe fn enter(env: crate::env::EnvRef, exception: u64) -> Self {
        let previous = current_exception(env);
        let references = nat_rust_env_references(env);
        unsafe { (*references).exception = exception as *mut c_void };
        Self { env, previous }
    }
}

impl Drop for ExceptionScope {
    fn drop(&mut self) {
        let references = nat_rust_env_references(self.env);
        unsafe { (*references).exception = self.previous };
    }
}

pub(crate) fn current_method_environment(mut current: Option<EnvRef>) -> Option<EnvRef> {
    while let Some(frame) = current {
        let references = unsafe { &*nat_rust_env_references(frame) };
        if references.method.is_some() {
            return Some(frame);
        }
        current = references.outer;
    }
    None
}

pub(crate) fn current_method_and_receiver(env: EnvRef) -> Option<(crate::method::MethodRef, Value)> {
    let frame = current_method_environment(Some(env))?;
    let references = unsafe { &*nat_rust_env_references(frame) };
    Some((references.method?, references.method_receiver))
}

pub(crate) fn nat_rust_env_current_method(current: Option<EnvRef>) -> Option<crate::method::MethodRef> {
    current_method_environment(current).and_then(|frame| unsafe { (*nat_rust_env_references(frame)).method })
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

fn share_match_scope(captured: EnvRef, current: EnvRef) {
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
                    drop(Box::from_raw(previous));
                }
            }
            return;
        }
        link = &raw mut entry.next;
    }
    if present {
        unsafe { link.write(Box::into_raw(Box::new(ForeignMatch { scope: scope.as_void(), value, next: null_mut() }))) };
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
    if let Some(caller) = caller_environment(source) {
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
        unsafe { drop(Box::from_raw(entry)) };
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

fn backtrace_label(
    mut current: EnvRef,
    mut info: EnvLocation,
) -> (usize, Option<crate::method::MethodRef>, Option<crate::module_object::ModuleRef>) {
    let mut blocks = 0usize;
    loop {
        let env = unsafe { &*nat_rust_env_references(current) };
        if !info.transparent || env.outer.is_none() {
            if info.main {
                break;
            }
            if env.method.is_some() || !env.module.is_null() {
                let module = (!env.module.is_null()).then(|| crate::module_object::ModuleRef::expect(Value::from_bits(env.module as u64)));
                return (blocks, env.method, module);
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
    (blocks, None, None)
}

pub(crate) fn capture_frames(env: EnvRef) -> RubyResult<BacktraceData> {
    let mut data = BacktraceData::default();
    let mut current = Some(env);
    while let Some(env) = current {
        let info = location(env);
        if !info.file.is_null() {
            let (blocks, method, module) = backtrace_label(env, info);
            let label = backtrace_frame_label(method, module)?;
            let file = unsafe { core::ffi::CStr::from_ptr(info.file) }.to_bytes();
            data.push(file, &label, blocks, info.line);
        }
        current = caller_environment(env);
    }
    Ok(data)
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
        references.vars.load(Ordering::Acquire).cast(),
        crate::gc::cell_ptr(references.outer),
        crate::gc::cell_ptr(references.block),
        crate::gc::cell_ptr(references.this_block),
        crate::gc::cell_ptr(references.caller),
        crate::gc::cell_ptr(references.method),
        crate::gc::cell_ptr(references.lexical_scope),
        references.refinements.map_or(null_mut(), |array| array.as_ptr().cast()),
        references.module,
        crate::gc::cell_ptr(references.match_scope),
    ];
    while let Some((&child, rest)) = children.split_first() {
        unsafe { nat_rust_visit_cell(visitor, child) };
        children = rest;
    }
    unsafe { nat_rust_visit_value(visitor, references.method_receiver) };
    if references.has_match {
        unsafe { nat_rust_visit_value(visitor, references.last_match) };
    }
    unsafe { nat_rust_visit_cell(visitor, references.exception) };
    if references.has_catch {
        return unsafe { nat_rust_visit_value(visitor, references.catch_tag) };
    }
}

// The environment pointer must refer to a live invocation frame.
pub(crate) fn caller_lexical_scope(env: crate::env::EnvRef) -> Option<crate::lexical_scope::ScopeRef> {
    let Some(caller) = caller_environment(env) else { return None };
    env_lexical_scope(caller)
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

const _: () = assert!(core::mem::size_of::<StackEnv>() == 192);

// SendInstruction loads this nullable pointer directly in the integer fast path.
const _: () = assert!(core::mem::offset_of!(StackEnv, references.refinements) == 56);
const _: () = assert!(core::mem::offset_of!(EnvCell, data.references.refinements) == 56);
const _: () = assert!(core::mem::offset_of!(StackEnv, references) == 8);
const _: () = assert!(core::mem::offset_of!(StackEnv, file) == 168);
const _: () = assert!(core::mem::offset_of!(StackEnv, line) == 176);
const _: () = assert!(core::mem::offset_of!(StackEnv, code_location_transparent) == 184);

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
        if !module.is_null() {
            references.refinements = caller.and_then(refinements);
        }
        references.module = module;
        StackEnv { kind: ENV_CELL_KIND, stack_marked: false, references, file, line: 0, code_location_transparent: false }
    }

    /// The frame a method body runs in: a child of the method's closure
    /// (if any), called from `caller`, at the caller's location.
    pub(crate) fn method_frame(
        outer: Option<EnvRef>,
        caller: Option<EnvRef>,
        method: crate::method::MethodRef,
        receiver: Value,
        scope: Option<crate::lexical_scope::ScopeRef>,
        block: Option<crate::block::BlockRef>,
        file: *const core::ffi::c_char,
        line: usize,
    ) -> Self {
        let mut references = EnvReferences::new(outer);
        references.caller = caller;
        references.method = Some(method);
        references.method_receiver = receiver;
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
        references.refinements = outer.and_then(block_refinements);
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

mod binding;
pub(crate) use binding::*;

/// The frame's label after any "block in " prefixes: the method name,
/// "<class:Name>"/"<module:Name>" for a class body, or "<main>".
fn backtrace_frame_label(
    method: Option<crate::method::MethodRef>,
    module: Option<crate::module_object::ModuleRef>,
) -> RubyResult<crate::byte_buffer::Bytes> {
    let mut label = crate::byte_buffer::Bytes::new();
    if let Some(method) = method {
        label.extend(crate::method::method_name(method))?;
    } else if let Some(module) = module {
        if let Some(name) = crate::module_object::local_module_name(module.as_void()) {
            let class = crate::object::type_of(module.value()) == crate::object::CLASS;
            label.extend(if class { b"<class:" } else { b"<module:" })?;
            label.extend(&name)?;
            label.push(b'>')?;
        } else {
            let inspected = crate::module_object::module_name(module.as_void(), true)?.unwrap_or(Value::NIL);
            let string = inspected.to_bits() as *mut c_void;
            let span_copy = crate::string_object::string_to_vec(string);
            label.extend(&span_copy)?;
        }
    } else {
        label.extend(b"<main>")?;
    }
    Ok(label)
}

const LOCAL_VARIABLES_KIND: u8 = 9;
const INLINE_LOCALS: usize = 8;

// Like MRI's getlocal/setlocal, use stable offsets for the common case.
// Captured frames can run concurrently in Natalie, so publish the values
// atomically. Only the growable tail needs the heap lock.
pub(crate) struct LocalSlots {
    // Blocks created before a later using in this body observe the activation.
    // Methods keep the snapshot taken when their definition executed.
    activated: AtomicU64,
    slots: [AtomicU64; INLINE_LOCALS],
    // The compiler knows the frame size. Keep these slots at stable
    // addresses even if a binding adds more names later.
    overflow: Box<[AtomicU64]>,
    dynamic: crate::gc::GcCell<Vec<Value>>,
}

impl LocalSlots {
    fn slot(&self, index: usize) -> Option<&AtomicU64> {
        if index < INLINE_LOCALS {
            self.slots.get(index)
        } else {
            self.overflow.get(index - INLINE_LOCALS)
        }
    }

    pub(crate) unsafe fn trace(&self, visitor: *mut c_void) {
        unsafe { nat_rust_visit_value(visitor, Value::from_bits(self.activated.load(Ordering::Relaxed))) };
        for slot in self.slots.iter().chain(self.overflow.iter()) {
            unsafe { nat_rust_visit_value(visitor, Value::from_bits(slot.load(Ordering::Relaxed))) };
        }
        self.dynamic.with_ref(|values| {
            for &value in values {
                unsafe { nat_rust_visit_value(visitor, value) };
            }
        });
    }
}

#[repr(C)]
pub(crate) struct LocalVariablesCell {
    header: crate::gc::CellHeader,
    data: LocalSlots,
    names: &'static [u8],
}

unsafe impl crate::gc::CellType for LocalVariablesCell {
    const KIND: u8 = LOCAL_VARIABLES_KIND;
}

pub(crate) type LocalsRef = crate::gc::CellRef<LocalVariablesCell>;

const _: () = assert!(core::mem::offset_of!(LocalVariablesCell, data) == 8);

fn allocate_local_variables(size: usize) -> LocalsRef {
    let data = LocalSlots {
        activated: AtomicU64::new(Value::NIL.to_bits()),
        slots: core::array::from_fn(|_| AtomicU64::new(Value::NIL.to_bits())),
        overflow: (INLINE_LOCALS..size).map(|_| AtomicU64::new(Value::NIL.to_bits())).collect(),
        dynamic: crate::gc::GcCell::new(Vec::new()),
    };
    crate::gc::allocate_cell::<LocalVariablesCell>(|cell| unsafe {
        core::ptr::addr_of_mut!((*cell).data).write(data);
        (*cell).names = &[];
    })
}

fn allocate_env(data: EnvData) -> EnvRef {
    crate::gc::allocate_cell::<EnvCell>(|cell| unsafe {
        core::ptr::addr_of_mut!((*cell).data).write(data);
    })
}

/// A heap Env whose lexical parent is `outer` (or none).
pub(crate) fn nat_rust_allocate_env(outer: Option<EnvRef>) -> EnvRef {
    allocate_env(EnvData { references: EnvReferences::new(outer), file: core::ptr::null(), line: 0, transparent: false })
}

/// A capture shares locals and lexical context. Dynamic links and
/// handlers are established by the next invocation.
pub(crate) fn nat_rust_copy_env(source: EnvRef) -> EnvRef {
    let data = unsafe { &*env_data(source) };
    let source = &data.references;
    let references = EnvReferences {
        vars: AtomicPtr::new(source.vars.load(Ordering::Acquire)),
        block: source.block,
        method: source.method,
        method_receiver: source.method_receiver,
        refinements: source.refinements,
        lexical_scope: source.lexical_scope,
        module: source.module,
        return_target: source.return_target,
        compiled: source.compiled,
        ..EnvReferences::new(source.outer)
    };
    allocate_env(EnvData { references, file: data.file, line: data.line, transparent: data.transparent })
}

pub(crate) fn compiled_closure(
    env: EnvRef,
    capture: bool,
    function: crate::method::CheckedMethodFn,
    range: Option<&'static SourceRange>,
) -> EnvRef {
    let outer = capture.then(|| {
        if env_method(env).is_none() {
            ensure_locals(env, 0);
        }
        nat_rust_copy_env(env)
    });
    let mut references = EnvReferences::new(outer);
    references.refinements = refinements(env);
    references.compiled = Some((function, range));
    references.lexical_scope = env_lexical_scope(env);
    let (file, line) = env_location(env);
    let closure = allocate_env(EnvData { references, file, line, transparent: true });
    if capture {
        share_match_scope(closure, env);
    }
    closure
}

pub(crate) fn activate_refinements(env: EnvRef, active: Gc<ArrayObject>) {
    set_refinements(env, Some(active));
    if let Some(vars) = locals(env) {
        unsafe { (*vars.as_ptr()).data.activated.store(active.value().to_bits(), Ordering::Release) };
    }
}

// Proc#refined freezes its private activation list. Nested scopes already
// inherit that list, so carrying a separate flag in every frame is unnecessary.
pub(crate) fn in_refined_scope(env: EnvRef) -> bool {
    refinements(env).is_some_and(|active| crate::object::value_is_frozen(active.value()))
}

pub(crate) fn source_range(closure: EnvRef) -> Option<&'static SourceRange> {
    unsafe { (*nat_rust_env_references(closure)).compiled }?.1
}

pub(crate) fn is_compiled_closure(closure: EnvRef) -> bool {
    unsafe { (*nat_rust_env_references(closure)).compiled.is_some() }
}

pub(crate) fn refined_closure(source: EnvRef, active: Gc<ArrayObject>) -> EnvRef {
    let closure = nat_rust_copy_env(source);
    share_match_scope(closure, source);
    let references = unsafe { &mut *nat_rust_env_references(closure) };
    crate::object::freeze_object(active.value());
    references.refinements = Some(active);
    closure
}

pub(crate) fn block_refinements(closure: EnvRef) -> Option<Gc<ArrayObject>> {
    if let Some(vars) = env_outer(closure).and_then(locals) {
        let value = unsafe { (*vars.as_ptr()).data.activated.load(Ordering::Acquire) };
        if value != Value::NIL.to_bits() && !in_refined_scope(closure) {
            return Gc::<ArrayObject>::from_value(Value::from_bits(value));
        }
    }
    refinements(closure)
}

pub(crate) fn refinements(env: EnvRef) -> Option<Gc<ArrayObject>> {
    unsafe { (*nat_rust_env_references(env)).refinements }
}

pub(crate) fn set_refinements(env: EnvRef, active: Option<Gc<ArrayObject>>) {
    unsafe { (*nat_rust_env_references(env)).refinements = active };
}

/// The environment's lexical scope.
pub(crate) fn env_lexical_scope(env: crate::env::EnvRef) -> Option<crate::lexical_scope::ScopeRef> {
    unsafe { (*nat_rust_env_references(env)).lexical_scope }
}

/// Local variable `index` of `env`'s shared locals (nil if unset).
pub(crate) fn env_variable(env: EnvRef, index: usize) -> Value {
    let Some(variables) = locals(env) else { return Value::NIL };
    let data = unsafe { &(*variables.as_ptr()).data };
    if let Some(slot) = data.slot(index) {
        return Value::from_bits(slot.load(Ordering::Acquire));
    }
    let offset = index - INLINE_LOCALS - data.overflow.len();
    data.dynamic.with_ref(|values| values.get(offset).copied().unwrap_or(Value::NIL))
}

pub(crate) fn set_env_variable(env: EnvRef, index: usize, value: Value) {
    let Some(size) = index.checked_add(1) else { return };
    let variables = ensure_locals(env, size);
    let data = unsafe { &(*variables.as_ptr()).data };
    if let Some(slot) = data.slot(index) {
        slot.store(value.to_bits(), Ordering::Release);
        return;
    }
    let offset = index - INLINE_LOCALS - data.overflow.len();
    data.dynamic.with(|values| {
        if values.len() <= offset {
            values.resize(offset + 1, Value::NIL);
        }
        values[offset] = value;
    });
}

/// Sets the exception `$!` reads in this frame and the frames it calls.
pub(crate) fn set_env_exception(env: crate::env::EnvRef, exception: Value) {
    unsafe { (*nat_rust_env_references(env)).exception = exception.to_bits() as *mut c_void };
}

/// The environment's lexical parent.
pub(crate) fn env_outer(env: crate::env::EnvRef) -> Option<EnvRef> {
    unsafe { (*nat_rust_env_references(env)).outer }
}
