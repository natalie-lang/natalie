use crate::{nat_rust_visit_value, RubyResult, Status, Value};

extern "C" {
    fn abort() -> !;
}
use core::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct ComplexData {
    real: Value,
    imaginary: Value,
}

#[repr(C)]
struct ComplexObject {
    base: crate::object::RObject,
    data: ComplexData,
}

const _: () = assert!(core::mem::offset_of!(ComplexObject, data) == 48);
const _: () = assert!(core::mem::size_of::<ComplexObject>() == 64);

unsafe impl crate::object::ObjectType for ComplexObject {
    const TYPE: core::ffi::c_int = crate::object::COMPLEX;
}

impl crate::object::Gc<ComplexObject> {
    fn parts(&self) -> (Value, Value) {
        let data = unsafe { core::ptr::addr_of!((*self.as_ptr()).data).read() };
        (data.real, data.imaginary)
    }
}

fn complex_data(object: *const c_void) -> *mut ComplexData {
    object.cast::<u8>().wrapping_add(core::mem::offset_of!(ComplexObject, data)).cast_mut().cast()
}

pub(crate) fn complex_parts(value: Value) -> Option<(Value, Value)> {
    unsafe { crate::object::Gc::<ComplexObject>::from_value(value) }.map(|object| object.parts())
}

/// A new frozen Complex of the given class.
pub(crate) fn new_complex(klass: *mut c_void, real: Value, imaginary: Value) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, crate::object::COMPLEX, core::mem::size_of::<ComplexObject>())?;
    unsafe {
        complex_data(cell.cast()).write(ComplexData { real, imaginary });
        crate::object::nat_rust_freeze_object_data(crate::object::object_header(cell.cast()));
    }
    Ok(Value::from_bits(cell as u64))
}

/// A new Complex of the Complex class.
pub(crate) fn box_complex(real: Value, imaginary: Value) -> RubyResult<Value> {
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Complex) };
    new_complex(klass, real, imaginary)
}

/// Complex.allocate.
///
pub(crate) fn construct_complex(klass: Value) -> RubyResult<Value> {
    new_complex(klass.to_bits() as *mut c_void, Value::NIL, Value::NIL)
}

/// A copy of a Complex, for dup and clone.
///
/// # Safety
///
/// `source` must be a live Complex.
pub(crate) unsafe fn copy_complex(_: *mut c_void, source: Value) -> RubyResult<Value> {
    let outcome = (|| {
        let source_cell = source.to_bits() as *const c_void;
        let cell = crate::object::allocate_object(core::ptr::null_mut(), crate::object::COMPLEX, core::mem::size_of::<ComplexObject>())?;
        unsafe {
            crate::object::nat_rust_copy_object_data(crate::object::object_header(cell.cast()), crate::object::object_header(source_cell));
            complex_data(cell.cast()).write(*complex_data(source_cell));
            crate::object::nat_rust_freeze_object_data(crate::object::object_header(cell.cast()));
        }
        Ok(Value::from_bits(cell as u64))
    })();
    outcome
}

/// The Complex for an imaginary literal such as `2i`.
#[no_mangle]
extern "C" fn nat_llvm_complex(imaginary: Value) -> Value {
    match box_complex(Value::from_fixnum(0), imaginary) {
        Ok(value) => value,
        Err(_) => unsafe { abort() },
    }
}

/// Traces a Complex's payload.
///
/// # Safety
/// The object and visitor must be live, and the outcome slots must be writable.
pub(crate) unsafe fn trace_payload(
    object: *const c_void, visitor: *mut c_void, payload: *mut u64,
) -> Status {
    let data = unsafe { &*complex_data(object) };
    let status = unsafe { nat_rust_visit_value(visitor, data.real, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_value(visitor, data.imaginary, payload) }
}

crate::rust_method::rust_method!(nat_rust_complex_real, |_, receiver, _, _, _| {
    Ok(complex_parts(receiver).map(|(real, _)| real).unwrap_or(Value::NIL))
});
crate::rust_method::rust_method!(nat_rust_complex_imaginary, |_, receiver, _, _, _| {
    Ok(complex_parts(receiver).map(|(_, imaginary)| imaginary).unwrap_or(Value::NIL))
});
