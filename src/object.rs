use crate::{
    lexical_scope, read_outcome, read_value_outcome, write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::mem::MaybeUninit;

#[repr(C)]
struct AllocationTraits {
    singleton: bool,
    requires_initialize: bool,
}

enum AllocationMode {
    New,
    Allocate,
}

#[repr(u32)]
enum AllocationError {
    Undefined,
    Singleton,
}

// The native bridge performs each table search without deciding its order.
#[repr(u32)]
pub(crate) enum ConstantSearch {
    Hierarchy = 0,
    Own,
    TopLevel,
}

type ScopeSearch = unsafe extern "C" fn(
    *mut c_void,
    ConstantSearch,
    *mut *mut c_void,
    *mut c_void,
    *mut u64,
) -> Status;

extern "C" {
    fn abort() -> !;
    fn nat_rust_read_allocation_traits(klass: Value, traits: *mut AllocationTraits);
    fn nat_rust_allocate_object_cell(
        env: *mut c_void,
        klass: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_allocation_error(
        env: *mut c_void,
        klass: Value,
        error: AllocationError,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_invoke_initialize(
        env: *mut c_void,
        object: Value,
        args: *mut c_void,
        block: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_lexical_constant(
        lookup: *mut c_void,
        scope: *mut c_void,
        constant: *mut *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

unsafe fn allocate_instance(
    env: *mut c_void,
    klass: Value,
    mode: AllocationMode,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut traits = MaybeUninit::uninit();
    unsafe { nat_rust_read_allocation_traits(klass, traits.as_mut_ptr()) };
    let traits = unsafe { traits.assume_init() };

    let mut result = 0;
    let error = if matches!(mode, AllocationMode::Allocate) && traits.requires_initialize {
        AllocationError::Undefined
    } else if traits.singleton {
        AllocationError::Singleton
    } else {
        let status = unsafe { nat_rust_allocate_object_cell(env, klass, native_exception, &mut result) };
        let object = read_value_outcome(status, result)?;
        if !object.is_nil() {
            return Ok(object);
        }
        // The default `new` requires a native constructor.
        if matches!(mode, AllocationMode::New) {
            unsafe { abort() };
        }
        AllocationError::Undefined
    };
    let status = unsafe { nat_rust_allocation_error(env, klass, error, native_exception, &mut result) };
    read_value_outcome(status, result)
}

/// # Safety
///
/// The environment and class must be live across callbacks, and both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_object_allocate(
    env: *mut c_void,
    klass: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe { allocate_instance(env, klass, AllocationMode::Allocate, native_exception) };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, class, argument frame, and optional block must be
/// live across callbacks. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_object_new(
    env: *mut c_void,
    klass: Value,
    args: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let object = unsafe { allocate_instance(env, klass, AllocationMode::New, native_exception) }?;
        let mut result = 0;
        let status = unsafe {
            nat_rust_invoke_initialize(env, object, args, block, native_exception, &mut result)
        };
        read_outcome(status, result)?;
        Ok(object)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies live lexical scopes,
/// lookup state, and output slots. The callback captures native exceptions.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_constant(
    lookup: *mut c_void,
    mut scope: *mut c_void,
    mode: c_int,
    search_scope: ScopeSearch,
    constant: *mut *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    const NOT_STRICT: c_int = 0;
    const STRICT_PRIVATE: c_int = 2;

    if mode == NOT_STRICT {
        while !scope.is_null() {
            let (parent, module) = unsafe { lexical_scope::links(scope) };
            let status = unsafe {
                nat_rust_lexical_constant(lookup, module, constant, native_exception, payload)
            };
            if !matches!(status, Status::Ok) || !unsafe { constant.read() }.is_null() {
                return status;
            }
            scope = parent;
        }
    }

    let search = if mode == STRICT_PRIVATE {
        ConstantSearch::Own
    } else {
        ConstantSearch::Hierarchy
    };
    let status = unsafe { search_scope(lookup, search, constant, native_exception, payload) };
    if matches!(status, Status::Ok) && mode == NOT_STRICT && unsafe { constant.read() }.is_null() {
        return unsafe {
            search_scope(lookup, ConstantSearch::TopLevel, constant, native_exception, payload)
        };
    }
    status
}
