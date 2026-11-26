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

extern "C" {
    fn nat_rust_backtrace_location_data(location: Value) -> *const c_void;
}

fn location(value: Value) -> LocationData {
    unsafe { *nat_rust_backtrace_location_data(value).cast::<LocationData>() }
}

fn location_text(env: *mut c_void, value: Value, ne: *mut c_void) -> crate::RubyResult<Value> {
    let data = location(value);
    let text = crate::format_start(c"", ne)?;
    let parts = [data.path, crate::format_start(c":", ne)?, data.line, crate::format_start(c":in `", ne)?, data.label, crate::format_start(c"'", ne)?];
    let mut index = 0;
    while let Some(&part) = parts.get(index) {
        let piece = crate::send_with_arguments(env, part, c"to_s", &[], ne)?;
        crate::send_with_arguments(env, text, c"<<", &[piece], ne)?;
        index = index.wrapping_add(1);
    }
    Ok(text)
}

crate::rust_method::rust_method!(nat_rust_backtrace_location_path, |_, l, _, _, _, _| Ok(location(l).path));
crate::rust_method::rust_method!(nat_rust_backtrace_location_label, |_, l, _, _, _, _| Ok(location(l).label));
crate::rust_method::rust_method!(nat_rust_backtrace_location_lineno, |_, l, _, _, _, _| Ok(location(l).line));
crate::rust_method::rust_method!(nat_rust_backtrace_location_to_s, |env, l, _, _, _, ne| location_text(env, l, ne));
crate::rust_method::rust_method!(nat_rust_backtrace_location_inspect, |env, l, _, _, _, ne| {
    let text = location_text(env, l, ne)?;
    crate::send_with_arguments(env, text, c"inspect", &[], ne)
});
crate::rust_method::rust_method!(nat_rust_backtrace_location_absolute_path, |env, l, _, _, _, ne| {
    crate::file_object::expand_path_checked(env, location(l).path, Value::NIL, ne)
});
