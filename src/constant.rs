use crate::{read_outcome, write_outcome, RubyResult, Status};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_remove_autoload(
        load: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_run_autoload(
        load: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_restore_autoload(
        load: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The caller supplies a live autoload context, its initialized native exception
/// slot, and writable outcome storage. The bridge captures exceptions.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_autoload(
    load: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = || -> RubyResult<u64> {
        let mut detail = 0;
        // Recursive lookup must no longer see this registration.
        let status = unsafe { nat_rust_remove_autoload(load, native_exception, &mut detail) };
        read_outcome(status, detail)?;

        let status = unsafe { nat_rust_run_autoload(load, native_exception, &mut detail) };
        let result = read_outcome(status, detail);
        if result.is_err() {
            let status = unsafe { nat_rust_restore_autoload(load, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
        result
    }();
    unsafe { write_outcome(result, payload) }
}
