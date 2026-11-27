//! Heap Integers too large for a fixnum. A bignum is an object header
//! followed by the vendored library's `bigint` (include/natalie/bigint.h).

use core::ffi::{c_int, c_void};

#[repr(C)]
pub(crate) struct Bigint {
    pub(crate) words: *mut u32,
    pub(crate) neg: c_int,
    pub(crate) size: c_int,
    pub(crate) capacity: c_int,
}

const BIGNUM_OFFSET: usize = 48;
const BIGNUM_SIZE: usize = BIGNUM_OFFSET + core::mem::size_of::<Bigint>();
const BIGINT: c_int = 2;

extern "C" {
    fn abort() -> !;
    fn bigint_free(value: *mut Bigint);
}

pub(crate) fn bignum_data(bignum: *const c_void) -> *mut Bigint {
    bignum.cast::<u8>().wrapping_add(BIGNUM_OFFSET).cast_mut().cast()
}

/// A bignum that takes over `source`'s words, leaving `source` empty.
///
/// # Safety
///
/// `source` must be an initialized bigint.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_box_bigint(source: *mut Bigint) -> *mut c_void {
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Integer) };
    let Ok(cell) = crate::object::allocate_object(klass, BIGINT, BIGNUM_SIZE, core::ptr::null_mut()) else { unsafe { abort() } };
    let cell = cell.cast::<c_void>();
    unsafe {
        bignum_data(cell).write(source.read());
        source.write(Bigint { words: core::ptr::null_mut(), neg: 0, size: 0, capacity: 0 });
    }
    cell
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { bigint_free(bignum_data(object)) };
}
