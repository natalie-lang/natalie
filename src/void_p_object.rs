use crate::{RubyResult, Status, Value};
use core::ffi::c_void;

// A native data object (Object type VoidP) is an object header followed by
// this data. Rust lays the object out itself; there's no C++ class.
#[repr(C)]
struct VoidPData {
    pointer: *mut c_void,
    // Runs with the pointer when the object is collected, unless the pointer
    // is null by then.
    cleanup: Option<unsafe extern "C" fn(*mut c_void)>,
    // Traces Ruby values the pointer refers to. cell_dispatch.cpp calls it
    // so a C++ visitor can throw.
    visit: *mut c_void,
}

const VOID_P_DATA_OFFSET: usize = 48;
const VOID_P_SIZE: usize = VOID_P_DATA_OFFSET + core::mem::size_of::<VoidPData>();
pub(crate) const VOID_P: core::ffi::c_int = 41;

fn void_p_data(object: Value) -> *mut VoidPData {
    (object.to_bits() as *mut u8).wrapping_add(VOID_P_DATA_OFFSET).cast()
}

fn allocate_void_p(klass: *mut c_void, pointer: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, VOID_P, VOID_P_SIZE, ne)?;
    let object = Value::from_bits(cell as u64);
    unsafe { void_p_data(object).write(VoidPData { pointer, cleanup: None, visit: core::ptr::null_mut() }) };
    Ok(object)
}

fn is_void_p(object: Value) -> bool {
    (unsafe { crate::object::nat_rust_value_type(object) }) == VOID_P
}

/// Allocates instances of a native data class.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_void_p(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate_void_p(klass.to_bits() as *mut c_void, core::ptr::null_mut(), native_exception), payload) }
}

/// A new native data object of class Object holding `pointer`.
///
/// # Safety
///
/// The outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_new_void_p(pointer: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object) };
    unsafe { crate::write_value_outcome(allocate_void_p(klass, pointer, native_exception), payload) }
}

/// The pointer held by a native data object, or null for any other value.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_native_data(object: Value) -> *mut c_void {
    if !is_void_p(object) {
        return core::ptr::null_mut();
    }
    unsafe { (*void_p_data(object)).pointer }
}

/// Stores a pointer and its cleanup in a native data object. Returns false
/// when `object` isn't native data.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_set_native_data(object: Value, pointer: *mut c_void, cleanup: Option<unsafe extern "C" fn(*mut c_void)>) -> bool {
    if !is_void_p(object) {
        return false;
    }
    let data = void_p_data(object);
    unsafe {
        (*data).pointer = pointer;
        if cleanup.is_some() {
            (*data).cleanup = cleanup;
        }
    }
    true
}

/// # Safety
///
/// `object` must be a live native data object.
#[no_mangle]
unsafe extern "C" fn nat_rust_void_p_set_visit(object: Value, visit: *mut c_void) {
    unsafe { (*void_p_data(object)).visit = visit };
}

/// # Safety
///
/// `object` must be a live native data object.
#[no_mangle]
unsafe extern "C" fn nat_rust_void_p_visit(object: *const c_void) -> *mut c_void {
    unsafe { (*void_p_data(Value::from_bits(object as u64))).visit }
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    let data = unsafe { &mut *void_p_data(Value::from_bits(object as u64)) };
    if let Some(cleanup) = data.cleanup {
        if !data.pointer.is_null() {
            unsafe { cleanup(data.pointer) };
        }
    }
}
