use crate::{nat_rust_visit_value, RubyResult, Status, Value};

extern "C" {
    fn abort() -> !;
}
use core::ffi::c_void;

// A Complex is an object header followed by these two values. Rust lays the
// object out itself; there's no C++ class.
#[repr(C)]
#[derive(Clone, Copy)]
struct ComplexData {
    real: Value,
    imaginary: Value,
}

// The payload follows the object header (Cell fields and ObjectData).
const COMPLEX_DATA_OFFSET: usize = 48;
const COMPLEX_SIZE: usize = COMPLEX_DATA_OFFSET + core::mem::size_of::<ComplexData>();

fn complex_data(object: *const c_void) -> *mut ComplexData {
    object.cast::<u8>().wrapping_add(COMPLEX_DATA_OFFSET).cast_mut().cast()
}

pub(crate) fn complex_parts(value: Value) -> Option<(Value, Value)> {
    if !unsafe { crate::object::is_complex(value) } {
        return None;
    }
    let data = unsafe { &*complex_data(value.to_bits() as *const c_void) };
    Some((data.real, data.imaginary))
}

/// A new frozen Complex of the given class.
pub(crate) fn new_complex(klass: *mut c_void, real: Value, imaginary: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, crate::object::COMPLEX, COMPLEX_SIZE, native_exception)?;
    unsafe {
        complex_data(cell.cast()).write(ComplexData { real, imaginary });
        crate::object::nat_rust_freeze_object_data(crate::object::object_header(cell.cast()));
    }
    Ok(Value::from_bits(cell as u64))
}

/// A new Complex of the Complex class.
pub(crate) fn box_complex(real: Value, imaginary: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Complex) };
    new_complex(klass, real, imaginary, native_exception)
}

/// Complex.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_complex(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = new_complex(klass.to_bits() as *mut c_void, Value::NIL, Value::NIL, native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// A copy of a Complex, for dup and clone.
///
/// # Safety
///
/// `source` must be a live Complex and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_complex_object(_: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let source_cell = source.to_bits() as *const c_void;
        let cell = crate::object::allocate_object(core::ptr::null_mut(), crate::object::COMPLEX, COMPLEX_SIZE, native_exception)?;
        unsafe {
            crate::object::nat_rust_copy_object_data(crate::object::object_header(cell.cast()), crate::object::object_header(source_cell));
            complex_data(cell.cast()).write(*complex_data(source_cell));
            crate::object::nat_rust_freeze_object_data(crate::object::object_header(cell.cast()));
        }
        Ok(Value::from_bits(cell as u64))
    })();
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// The Complex for an imaginary literal such as `2i`.
#[no_mangle]
extern "C" fn nat_llvm_complex(imaginary: Value) -> Value {
    match box_complex(Value::from_fixnum(0), imaginary, core::ptr::null_mut()) {
        Ok(value) => value,
        Err(_) => unsafe { abort() },
    }
}

/// Traces a Complex's payload; cell_dispatch.cpp traces the header.
///
/// # Safety
/// The object and visitor must be live, and the outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_trace_complex_object(
    object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let data = unsafe { &*complex_data(object) };
    let status = unsafe { nat_rust_visit_value(visitor, data.real, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_value(visitor, data.imaginary, native_exception, payload) }
}

crate::rust_method::rust_method!(nat_rust_complex_real, |_, receiver, _, _, _, _| {
    Ok(complex_parts(receiver).map(|(real, _)| real).unwrap_or(Value::NIL))
});
crate::rust_method::rust_method!(nat_rust_complex_imaginary, |_, receiver, _, _, _, _| {
    Ok(complex_parts(receiver).map(|(_, imaginary)| imaginary).unwrap_or(Value::NIL))
});
