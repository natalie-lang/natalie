use crate::{nat_rust_visit_value, write_value_outcome, Status, Value};
use core::ffi::c_void;

// ComplexObject reserves aligned inline storage for these two tagged values.
#[repr(C)]
#[derive(Clone, Copy)]
struct ComplexData {
    real: Value,
    imaginary: Value,
}

const _: () = assert!(core::mem::size_of::<ComplexData>() <= 2 * core::mem::size_of::<u64>());
const _: () = assert!(core::mem::align_of::<ComplexData>() <= core::mem::align_of::<u64>());

extern "C" {
    fn abort() -> !;
    fn nat_rust_complex_data(value: Value) -> *const ComplexData;
}

pub(crate) fn complex_parts(value: Value) -> Option<(Value, Value)> {
    let data = unsafe { nat_rust_complex_data(value).as_ref() }?;
    Some((data.real, data.imaginary))
}

/// # Safety
/// The destination must be writable inline storage. Both components must be live Ruby values.
#[no_mangle]
unsafe extern "C" fn nat_rust_init_complex(data: *mut ComplexData, real: Value, imaginary: Value) {
    unsafe { data.write(ComplexData { real, imaginary }) };
}

/// # Safety
/// The source must be initialized and the destination must be writable inline storage.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_complex(destination: *mut ComplexData, source: *const ComplexData) {
    let components = unsafe { *source };
    unsafe { destination.write(components) };
}

/// # Safety
/// The payload and visitor must be live, and the outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_trace_complex(
    data: *const ComplexData, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status = unsafe { nat_rust_visit_value(visitor, data.real, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_value(visitor, data.imaginary, native_exception, payload) }
}

/// # Safety
/// The receiver must be a live Complex, and the outcome slot must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_complex_component(receiver: Value, imaginary: bool, payload: *mut u64) -> Status {
    let Some((real, imag)) = complex_parts(receiver) else { unsafe { abort() } };
    unsafe { write_value_outcome(Ok(if imaginary { imag } else { real }), payload) }
}
