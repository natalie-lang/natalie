use crate::{nat_rust_visit_value, Status, Value};
use core::ffi::c_void;

// A location owns these tagged references. The native bridge can read a copy
// as three words and the collector visits the values in their original order.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct LocationData {
    path: Value,
    label: Value,
    line: Value,
}

const _: () = assert!(core::mem::size_of::<LocationData>() == 24);
const _: () = assert!(core::mem::align_of::<LocationData>() == 8);

/// # Safety
///
/// The destination must provide writable storage for the location payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_write_backtrace_location(
    destination: *mut LocationData,
    path: Value,
    label: Value,
    line: Value,
) {
    unsafe { destination.write(LocationData { path, label, line }) };
}

/// # Safety
///
/// The location payload must be live and the result slot writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_read_backtrace_location(
    data: *const LocationData,
    result: *mut LocationData,
) {
    unsafe { result.write(*data) };
}

/// # Safety
///
/// The location, visitor, and both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_backtrace_location(
    data: *const LocationData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let mut values: &[Value] = &[data.label, data.path, data.line];
    while let Some((&value, rest)) = values.split_first() {
        let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        values = rest;
    }
    Status::Ok
}
