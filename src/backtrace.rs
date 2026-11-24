use crate::Status;
use core::ffi::{c_char, c_void};
use core::mem::size_of;
use core::ptr;

struct Frame {
    bytes: *mut u8,
    file_len: usize,
    label_len: usize,
    line: usize,
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { free(self.bytes.cast()) };
    }
}

pub(crate) struct BacktraceData {
    frames: *mut Frame,
    len: usize,
    capacity: usize,
}

const _: () = assert!(size_of::<BacktraceData>() <= 24);
const _: () = assert!(core::mem::align_of::<BacktraceData>() <= 8);
const MAX_FRAMES: usize = (isize::MAX as usize) / size_of::<Frame>();

extern "C" {
    fn malloc(bytes: usize) -> *mut c_void;
    fn realloc(address: *mut c_void, bytes: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, bytes: usize) -> *mut c_void;
    fn abort() -> !;
    fn nat_rust_append_backtrace_item(
        output: *mut c_void,
        file: *const c_char,
        file_len: usize,
        label: *const c_char,
        label_len: usize,
        line: usize,
        locations: bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

impl BacktraceData {
    fn push(&mut self, frame: Frame) {
        if self.len == self.capacity {
            let capacity = self.capacity.wrapping_mul(2).max(4).min(MAX_FRAMES);
            if capacity == self.capacity {
                unsafe { abort() };
            }
            let frames = unsafe {
                realloc(self.frames.cast(), capacity.wrapping_mul(size_of::<Frame>()))
            };
            if frames.is_null() {
                unsafe { abort() };
            }
            self.frames = frames.cast();
            self.capacity = capacity;
        }
        unsafe { self.frames.add(self.len).write(frame) };
        self.len = self.len.wrapping_add(1);
    }
}

impl Drop for BacktraceData {
    fn drop(&mut self) {
        let mut index = 0;
        while index < self.len {
            unsafe { self.frames.add(index).drop_in_place() };
            index = index.wrapping_add(1);
        }
        unsafe { free(self.frames.cast()) };
    }
}

// Initialization receives uninitialized native storage. Subsequent entry
// points use its live payload, and the native destructor drops it once.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_backtrace(data: *mut BacktraceData) {
    unsafe { data.write(BacktraceData { frames: ptr::null_mut(), len: 0, capacity: 0 }) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_backtrace(data: *mut BacktraceData) {
    unsafe { data.drop_in_place() };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_backtrace_len(data: *const BacktraceData) -> usize {
    unsafe { (*data).len }
}

/// # Safety
///
/// The payload must be writable, and the two source ranges must be readable
/// for their given lengths until the function returns. The label range
/// contains the suffix to follow the blocks' prefixes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_push_backtrace_frame(
    data: *mut BacktraceData,
    file: *const c_char,
    file_len: usize,
    label: *const c_char,
    label_len: usize,
    blocks: usize,
    line: usize,
) {
    const BLOCK_PREFIX: &[u8] = b"block in ";
    let Some(prefix_len) = blocks.checked_mul(BLOCK_PREFIX.len()) else {
        unsafe { abort() };
    };
    let Some(full_label_len) = prefix_len.checked_add(label_len) else {
        unsafe { abort() };
    };
    let Some(len) = file_len.checked_add(full_label_len) else {
        unsafe { abort() };
    };
    if len > isize::MAX as usize {
        unsafe { abort() };
    }
    let bytes = unsafe { malloc(len.max(1)) }.cast::<u8>();
    if bytes.is_null() {
        unsafe { abort() };
    }
    if file_len != 0 {
        unsafe { memcpy(bytes.cast(), file.cast(), file_len) };
    }
    let label_start = unsafe { bytes.add(file_len) };
    let mut offset = 0;
    while offset < prefix_len {
        unsafe {
            memcpy(label_start.add(offset).cast(), BLOCK_PREFIX.as_ptr().cast(), BLOCK_PREFIX.len())
        };
        offset = offset.wrapping_add(BLOCK_PREFIX.len());
    }
    if label_len != 0 {
        unsafe { memcpy(label_start.add(prefix_len).cast(), label.cast(), label_len) };
    }
    unsafe { (*data).push(Frame { bytes, file_len, label_len: full_label_len, line }) };
}

/// # Safety
///
/// The owning cell and its immutable frames must stay live through rendering.
/// The output Array and both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_render_backtrace(
    data: *const BacktraceData,
    output: *mut c_void,
    locations: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let mut index = 0;
    while index < data.len {
        let frame = unsafe { &*data.frames.add(index) };
        let status = unsafe {
            nat_rust_append_backtrace_item(
                output,
                frame.bytes.cast(),
                frame.file_len,
                frame.bytes.add(frame.file_len).cast(),
                frame.label_len,
                frame.line,
                locations,
                native_exception,
                payload,
            )
        };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}
