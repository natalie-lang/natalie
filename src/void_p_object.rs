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
}

#[repr(C)]
struct VoidPObject {
    base: crate::object::RObject,
    data: VoidPData,
}

unsafe impl crate::object::ObjectType for VoidPObject {
    const TYPE: core::ffi::c_int = VOID_P;
}

const _: () = assert!(core::mem::offset_of!(VoidPObject, data) == 48);
const VOID_P_SIZE: usize = core::mem::size_of::<VoidPObject>();
pub(crate) const VOID_P: core::ffi::c_int = 41;

fn void_p_data(object: Value) -> *mut VoidPData {
    let Some(object) = crate::object::Gc::<VoidPObject>::from_value_of_types(object, &[VOID_P]) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).data) as *mut VoidPData }
}

pub(crate) fn allocate_void_p(klass: *mut c_void, pointer: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, VOID_P, VOID_P_SIZE)?;
    let object = Value::from_bits(cell as u64);
    unsafe { void_p_data(object).write(VoidPData { pointer, cleanup: None }) };
    Ok(object)
}

fn is_void_p(object: Value) -> bool {
    (crate::object::type_of(object)) == VOID_P
}

/// Allocates instances of a native data class.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_construct_void_p(klass: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(allocate_void_p(klass.to_bits() as *mut c_void, core::ptr::null_mut()), payload)
}

/// The pointer held by a native data object, or null for any other value.
pub(crate) fn nat_rust_native_data(object: Value) -> *mut c_void {
    if !is_void_p(object) {
        return core::ptr::null_mut();
    }
    unsafe { (*void_p_data(object)).pointer }
}

/// Stores a pointer and its cleanup in a native data object. Returns false
/// when `object` isn't native data.
pub(crate) fn nat_rust_set_native_data(object: Value, pointer: *mut c_void, cleanup: Option<unsafe extern "C" fn(*mut c_void)>) -> bool {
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
/// `object` is a VoidP cell being freed; nothing uses it afterward.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    let data = unsafe { &mut *void_p_data(Value::from_bits(object as u64)) };
    if let Some(cleanup) = data.cleanup {
        if !data.pointer.is_null() {
            unsafe { cleanup(data.pointer) };
        }
    }
}

pub(crate) fn traced_native_data(object: Value) -> *mut c_void {
    if !is_void_p(object) {
        return core::ptr::null_mut();
    }
    let data = unsafe { &*void_p_data(object) };
    // C extension objects own a wrapped payload, distinguished from FFI pointers by its cleanup.
    if data.cleanup.is_some_and(|cleanup| {
        core::ptr::fn_addr_eq(cleanup, crate::c_extension::nat_c_extension_drop_data as unsafe extern "C" fn(*mut c_void))
    }) {
        data.pointer
    } else {
        core::ptr::null_mut()
    }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let data = traced_native_data(Value::from_bits(object as u64));
    if !data.is_null() {
        unsafe { crate::c_extension::nat_c_extension_trace_data(data, visitor) };
    }
}
