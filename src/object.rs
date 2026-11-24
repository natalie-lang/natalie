use crate::{lexical_scope, read_outcome, read_value_outcome, write_value_outcome, Status, Value};
use core::ffi::{c_int, c_void};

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
    fn nat_rust_allocate_object_for_new(
        env: *mut c_void,
        klass: Value,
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
        let mut result = 0;
        let status =
            unsafe { nat_rust_allocate_object_for_new(env, klass, native_exception, &mut result) };
        let object = read_value_outcome(status, result)?;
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
