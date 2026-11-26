use crate::{nat_rust_visit_cell, Status};
use core::ffi::c_void;

pub(crate) struct IClassData {
    wrapped: *mut c_void,
    includer: *mut c_void,
}

const _: () = assert!(core::mem::size_of::<IClassData>() <= 2 * core::mem::size_of::<*mut c_void>());
const _: () = assert!(core::mem::align_of::<IClassData>() <= core::mem::align_of::<*mut c_void>());

extern "C" {
}

// The factory initializes the references before linking the new proxy.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_iclass(
    data: *mut IClassData,
    wrapped: *mut c_void,
    includer: *mut c_void,
) {
    unsafe { data.write(IClassData { wrapped, includer }) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_iclass_wrapped(data: *const IClassData) -> *mut c_void {
    unsafe { (*data).wrapped }
}

// The caller holds the GC lock and supplies a live proxy cell.
pub(crate) unsafe fn includer(proxy: *const c_void) -> *mut c_void {
    unsafe { (*iclass_data(proxy).cast::<IClassData>()).includer }
}

/// # Safety
///
/// The proxy payload and visitor must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_iclass(
    data: *const IClassData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status = unsafe { nat_rust_visit_cell(visitor, data.wrapped, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_cell(visitor, data.includer, native_exception, payload) }
}

// object_layout.cpp checks this offset.
unsafe fn iclass_data(proxy: *const c_void) -> *const c_void {
    (proxy as *const u8).wrapping_add(184) as *const c_void
}
