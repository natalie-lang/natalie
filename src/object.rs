use crate::Status;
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
    fn nat_rust_lexical_constant(
        lookup: *mut c_void,
        scope: *mut c_void,
        parent: *mut *mut c_void,
        constant: *mut *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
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
            let mut parent = core::ptr::null_mut();
            let status = unsafe {
                nat_rust_lexical_constant(lookup, scope, &mut parent, constant, native_exception, payload)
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
