use crate::{read_outcome, RubyResult, Status, Value};
use core::{ffi::c_void, marker::PhantomData};

extern "C" {
    fn nat_rust_push_args(
        count: usize,
        arguments: *const Value,
        start: *mut usize,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_pop_args(start: usize);
}

// The C++ fiber traces the values. Rust owns the lifetime of this frame.
pub(crate) struct Args {
    start: usize,
    len: usize,
    _local: PhantomData<*mut ()>,
}

impl Args {
    // The caller supplies a live fiber and initialized native exception
    // storage. The frame must be dropped on the same fiber, in stack order.
    pub(crate) unsafe fn push(values: &[Value], native_exception: *mut c_void) -> RubyResult<Self> {
        let mut frame = Self {
            start: 0,
            len: values.len(),
            _local: PhantomData,
        };
        let mut payload = 0;
        let status = unsafe {
            nat_rust_push_args(
                values.len(),
                values.as_ptr(),
                &mut frame.start,
                native_exception,
                &mut payload,
            )
        };
        // The bridge records the previous length even if appending fails.
        read_outcome(status, payload)?;
        Ok(frame)
    }

    pub(crate) fn start(&self) -> usize {
        self.start
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }
}

impl Drop for Args {
    fn drop(&mut self) {
        unsafe { nat_rust_pop_args(self.start) };
    }
}
