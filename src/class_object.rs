use crate::{module_object::nat_rust_read_ancestor_links, write_value_outcome, Status, Value};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_uninitialized_class(
        env: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies a live ancestor chain,
/// environment, and writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_class_superclass(
    env: *mut c_void,
    mut parent: *mut c_void,
    initialized: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if !initialized {
        return unsafe { nat_rust_uninitialized_class(env, native_exception, payload) };
    }

    let mut is_iclass = false;
    let mut is_hollow = false;
    while !parent.is_null() {
        let next = unsafe { nat_rust_read_ancestor_links(parent, &mut is_iclass, &mut is_hollow) };
        if !is_iclass {
            return unsafe { write_value_outcome(Ok(Value::from_bits(parent as u64)), payload) };
        }
        parent = next;
    }
    unsafe { write_value_outcome(Ok(Value::NIL), payload) }
}
