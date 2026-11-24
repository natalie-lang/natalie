use crate::{
    nat_rust_visit_cell, nat_rust_visit_value, read_outcome, write_outcome, RubyResult, Status, Value,
};
use core::ffi::c_void;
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

extern "C" {
    fn nat_rust_env_references(env: *const c_void) -> *const EnvReferences;
    fn nat_rust_catch_tags_equal(
        tag: Value,
        candidate: Value,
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

// Search the caller before a distinct outer environment. A chain with just
// one next link can continue without growing the native stack.
unsafe fn has_catch(
    mut references: *const EnvReferences,
    tag: Value,
    native_exception: *mut c_void,
) -> RubyResult<bool> {
    loop {
        let env = unsafe { &*references };
        if env.has_catch {
            let mut payload = 0;
            let status =
                unsafe { nat_rust_catch_tags_equal(tag, env.catch_tag, native_exception, &mut payload) };
            if read_outcome(status, payload)? != 0 {
                return Ok(true);
            }
        }
        let next = if env.caller.is_null() {
            env.outer
        } else if env.outer.is_null() || env.caller == env.outer {
            env.caller
        } else {
            let caller = unsafe { nat_rust_env_references(env.caller) };
            if unsafe { has_catch(caller, tag, native_exception) }? {
                return Ok(true);
            }
            env.outer
        };
        if next.is_null() {
            return Ok(false);
        }
        references = unsafe { nat_rust_env_references(next) };
    }
}

/// # Safety
///
/// The Env payload, its caller and outer chains, the tag, and the outcome
/// slots must be live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_has_catch(
    references: *const EnvReferences,
    tag: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = unsafe { has_catch(references, tag, native_exception) };
    unsafe { write_outcome(result.map(u64::from), payload) }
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
