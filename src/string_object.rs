use crate::{
    instance_variables::allocate, nat_rust_visit_cell, read_outcome, read_value_outcome,
    write_outcome, write_value_outcome, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};
use core::ptr::{addr_of_mut, null_mut};

struct LiteralRoots {
    slots: *const *mut c_void,
    count: usize,
    next: *mut LiteralRoots,
}

// Compiled literal slots have process lifetime. The native GC lock
// serializes cache updates, registration, and tracing.
static mut ROOTS: *mut LiteralRoots = null_mut();

extern "C" {
    fn nat_rust_create_literal_string(
        env: *mut c_void, bytes: *const c_char, size: u64, encoding: *const c_char, status: c_int,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The caller holds the GC lock and the initialized pointer slots stay live
/// for the process. Empty slots are allowed while a native unit initializes.
#[no_mangle]
unsafe extern "C" fn nat_rust_register_literal_strings(slots: *const *mut c_void, count: usize) {
    if count == 0 {
        return;
    }
    let roots = addr_of_mut!(ROOTS);
    let entry = allocate(LiteralRoots { slots, count, next: unsafe { *roots } });
    unsafe { *roots = entry };
}

/// # Safety
///
/// The caller holds the GC lock and supplies a live string descriptor and
/// writable outcomes. A non-null cache is a process-lifetime string slot.
#[no_mangle]
unsafe extern "C" fn nat_rust_load_string_literal(
    env: *mut c_void, bytes: *const c_char, size: u64, encoding: *const c_char, status: c_int,
    cache: *mut *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if !cache.is_null() {
            let current = unsafe { *cache };
            if !current.is_null() {
                return Ok(Value::from_bits(current as u64));
            }
        }
        let mut detail = 0;
        let result = unsafe {
            nat_rust_create_literal_string(env, bytes, size, encoding, status, native_exception, &mut detail)
        };
        let value = read_value_outcome(result, detail)?;
        if !cache.is_null() {
            unsafe {
                nat_rust_register_literal_strings(cache, 1);
                *cache = value.to_bits() as *mut c_void;
            }
        }
        Ok(value)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_trace_literal_strings(
    visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut current = unsafe { *addr_of_mut!(ROOTS) };
        while let Some(entry) = unsafe { current.as_ref() } {
            let mut index = 0;
            while index < entry.count {
                let string = unsafe { *entry.slots.add(index) };
                if !string.is_null() {
                    let mut detail = 0;
                    let status = unsafe { nat_rust_visit_cell(visitor, string, native_exception, &mut detail) };
                    read_outcome(status, detail)?;
                }
                index = index.wrapping_add(1);
            }
            current = entry.next;
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}
