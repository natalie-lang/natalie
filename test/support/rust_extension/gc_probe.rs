#![no_std]

// Native data objects that record when the collector frees them.

use core::sync::atomic::{AtomicBool, Ordering};
use natalie_runtime::ext::{native_data_class, send_with_arguments, set_native_data, Value};

static COLLECTED: AtomicBool = AtomicBool::new(false);
static mut PROBE_DATA: u8 = 0;

unsafe extern "C" fn mark_collected(_: *mut core::ffi::c_void) {
    COLLECTED.swap(true, Ordering::SeqCst);
}

// [class] => a new instance of the class whose collection sets the flag.
natalie_runtime::rust_call!(nat_test_gc_probe, |env, _, args, ne| {
    let class = native_data_class(env, args.get(0), ne)?;
    let probe = send_with_arguments(env, class, c"new", &[], ne)?;
    set_native_data(probe, core::ptr::addr_of_mut!(PROBE_DATA).cast(), Some(mark_collected));
    Ok(probe)
});

// Whether a probe was collected since the last call, clearing the flag.
natalie_runtime::rust_call!(nat_test_gc_probe_collected, |_, _, _, _| {
    Ok(Value::from_bool(COLLECTED.swap(false, Ordering::SeqCst)))
});
