use crate::{nat_rust_visit_cell, Status};
use core::ffi::c_void;

#[repr(C)]
pub(crate) struct IClassData {
    wrapped: *mut c_void,
    includer: *mut c_void,
}

const _: () = assert!(core::mem::size_of::<IClassData>() <= 2 * core::mem::size_of::<*mut c_void>());
const _: () = assert!(core::mem::align_of::<IClassData>() <= core::mem::align_of::<*mut c_void>());

#[repr(C)]
pub(crate) struct IClassObject {
    class: crate::class_object::ClassObject,
    pub(crate) data: IClassData,
}

unsafe impl crate::object::ObjectType for IClassObject {
    const TYPE: core::ffi::c_int = crate::object::CLASS;
}

const _: () = assert!(core::mem::offset_of!(IClassObject, data) == 184);
const _: () = assert!(core::mem::size_of::<IClassObject>() == 200);


// The factory initializes the references before linking the new proxy.
pub(crate) unsafe fn nat_rust_init_iclass(
    data: *mut IClassData,
    wrapped: *mut c_void,
    includer: *mut c_void,
) {
    unsafe { data.write(IClassData { wrapped, includer }) };
}

pub(crate) unsafe fn nat_rust_iclass_wrapped(data: *const IClassData) -> *mut c_void {
    unsafe { (*data).wrapped }
}

// The caller holds the GC lock and supplies a live proxy cell.
pub(crate) unsafe fn includer(proxy: *const c_void) -> *mut c_void {
    unsafe { (*iclass_data(proxy).cast::<IClassData>()).includer }
}

/// # Safety
///
/// The proxy payload and visitor must be live and the outcome slots writable.
pub(crate) unsafe fn nat_rust_trace_iclass(
    data: *const IClassData,
    visitor: *mut c_void,
    payload: &mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status = unsafe { nat_rust_visit_cell(visitor, data.wrapped, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_cell(visitor, data.includer, payload) }
}

fn iclass_data(proxy: *const c_void) -> *const c_void {
    let Some(object) = crate::object::Gc::<IClassObject>::from_value_of_types(crate::Value::from_bits(proxy as u64), &[crate::object::CLASS]) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).data) as *const c_void }
}
