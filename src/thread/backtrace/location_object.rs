use crate::{nat_rust_visit_value, RubyResult, Status, Value};
use core::ffi::c_void;

// A Thread::Backtrace::Location is an object header followed by these
// references. Rust lays the object out itself; there's no C++ class.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct LocationData {
    path: Value,
    label: Value,
    line: Value,
}

const LOCATION_DATA_OFFSET: usize = 48;
const LOCATION_SIZE: usize = LOCATION_DATA_OFFSET + core::mem::size_of::<LocationData>();
const THREAD_BACKTRACE_LOCATION: core::ffi::c_int = 35;

fn location_data(location: Value) -> *mut LocationData {
    (location.to_bits() as *mut u8).wrapping_add(LOCATION_DATA_OFFSET).cast()
}

fn location(value: Value) -> LocationData {
    unsafe { *location_data(value) }
}

fn allocate_location(klass: *mut c_void, data: LocationData, ne: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, THREAD_BACKTRACE_LOCATION, LOCATION_SIZE, ne)?;
    let location = Value::from_bits(cell as u64);
    unsafe { location_data(location).write(data) };
    Ok(location)
}

/// Thread::Backtrace::Location.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_backtrace_location(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let empty = LocationData { path: Value::NIL, label: Value::NIL, line: Value::NIL };
    unsafe { crate::write_value_outcome(allocate_location(klass.to_bits() as *mut c_void, empty, native_exception), payload) }
}

/// A location for one backtrace frame, with UTF-8 path and label strings.
///
/// # Safety
///
/// `file` and `label` hold their lengths in bytes, and the outcome slots are
/// writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_new_backtrace_location(
    file: *const u8, file_len: usize, label: *const u8, label_len: usize, line: usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    extern "C" {
        fn nat_rust_undump_utf8_encoding() -> *mut c_void;
    }
    let outcome = (|| {
        let encoding = unsafe { nat_rust_undump_utf8_encoding() };
        let label = crate::string_object::string_from_bytes(label, label_len, encoding, native_exception)?;
        let path = crate::string_object::string_from_bytes(file, file_len, encoding, native_exception)?;
        let line = Value::from_fixnum(line as i64);
        let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::BacktraceLocation) };
        allocate_location(klass, LocationData { path, label, line }, native_exception)
    })();
    unsafe { crate::write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = location(Value::from_bits(object as u64));
    let values = [data.label, data.path, data.line];
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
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
