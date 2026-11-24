use crate::{read_outcome, write_outcome, RubyResult, Status, Value};
use core::{ffi::c_void, marker::PhantomData};

#[no_mangle]
pub(crate) extern "C" fn nat_rust_argc_matches(count: usize, min: usize, max: usize) -> bool {
    count >= min && count <= max
}

type FrameCallback = unsafe extern "C" fn(
    *mut c_void,
    usize,
    usize,
    bool,
    *mut c_void,
    *mut u64,
) -> Status;

// The native bridge reads these sources while appending to the fiber stack.
#[repr(C)]
pub(crate) struct ArgsSource {
    kind: u32,
    data: *const c_void,
    offset: usize,
}

impl ArgsSource {
    pub(crate) fn tagged(values: &[Value]) -> Self {
        Self {
            kind: 0,
            data: values.as_ptr().cast(),
            offset: 0,
        }
    }
}

extern "C" {
    fn nat_rust_push_args(
        count: usize,
        source: &ArgsSource,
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
    has_keywords: bool,
    _local: PhantomData<*mut ()>,
}

impl Args {
    // The caller supplies a live fiber and initialized native exception
    // storage. The source must contain at least len initialized values.
    // The frame must be dropped on the same fiber, in stack order.
    pub(crate) unsafe fn push(
        source: &ArgsSource,
        len: usize,
        has_keywords: bool,
        native_exception: *mut c_void,
    ) -> RubyResult<Self> {
        let mut frame = Self {
            start: 0,
            len,
            has_keywords,
            _local: PhantomData,
        };
        let mut payload = 0;
        let status = unsafe {
            nat_rust_push_args(
                len,
                source,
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

    pub(crate) fn has_keywords(&self) -> bool {
        self.has_keywords
    }
}

impl Drop for Args {
    fn drop(&mut self) {
        unsafe { nat_rust_pop_args(self.start) };
    }
}

/// # Safety
///
/// The caller supplies a live fiber, initialized exception and payload slots,
/// and a callback that borrows the frame only for the duration of the call.
/// The source contains count initialized values. When present, the keyword
/// hash occupies the last argument.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_with_args(
    count: usize,
    source: &ArgsSource,
    has_keywords: bool,
    context: *mut c_void,
    callback: FrameCallback,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let frame = match unsafe { Args::push(source, count, has_keywords, native_exception) } {
        Ok(frame) => frame,
        Err(exit) => return unsafe { write_outcome(Err(exit), payload) },
    };
    unsafe {
        callback(
            context,
            frame.start(),
            frame.len(),
            frame.has_keywords(),
            native_exception,
            payload,
        )
    }
}
