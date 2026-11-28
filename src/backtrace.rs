use crate::{
    array_storage::{range_width, resolve_index},
    Status, Value,
};
use core::ffi::{c_char, c_void};
use core::mem::{size_of, MaybeUninit};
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

#[repr(C)]
struct CallerArguments {
    start: i64,
    end: i64,
    range: bool,
    inclusive: bool,
}

#[repr(C)]
pub(crate) struct CallerWindow {
    start: usize,
    count: usize,
}

extern "C" {
    fn malloc(bytes: usize) -> *mut c_void;
    fn realloc(address: *mut c_void, bytes: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, bytes: usize) -> *mut c_void;
    fn abort() -> !;
}

fn caller_window(frame_count: usize, arguments: CallerArguments) -> Option<CallerWindow> {
    let first = frame_count.min(1);
    let size = frame_count.saturating_sub(first);
    if !arguments.range && arguments.end == 0 {
        return Some(CallerWindow { start: first, count: 0 });
    }
    let start = if arguments.start == size as i64 {
        size
    } else {
        resolve_index(size, arguments.start)?
    };
    let length = if arguments.range {
        range_width(size, start as i64, arguments.end, arguments.inclusive)
    } else {
        arguments.end
    };
    Some(CallerWindow {
        start: first.wrapping_add(start),
        count: (length as usize).min(size.wrapping_sub(start)),
    })
}

/// # Safety
///
/// The Backtrace cell and tagged arguments must stay live across coercion.
/// The exception and result slots must be valid. The window slot must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_select_caller(
    data: *const BacktraceData,
    env: *mut c_void,
    start: Value,
    length: Value,
    window: *mut CallerWindow,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let frame_count = unsafe { (*data).len };
    let mut arguments = MaybeUninit::uninit();
    let status = unsafe {
        nat_rust_read_caller_arguments(
            env, start, length, frame_count.saturating_sub(1), arguments.as_mut_ptr(),
            native_exception, payload,
        )
    };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let arguments = unsafe { arguments.assume_init() };
    if !arguments.range {
        if arguments.start < 0 {
            return unsafe {
                negative_caller_argument(env, arguments.start, false, native_exception, payload)
            };
        }
        if arguments.end < 0 {
            return unsafe {
                negative_caller_argument(env, arguments.end, true, native_exception, payload)
            };
        }
    }
    let selection = caller_window(frame_count, arguments);
    unsafe { payload.write(u64::from(selection.is_some())) };
    if let Some(selection) = selection {
        unsafe { window.write(selection) };
    }
    Status::Ok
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
/// The window must be within the frame buffer. The output Array and both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_render_backtrace(
    data: *const BacktraceData,
    output: *mut c_void,
    locations: bool,
    start: usize,
    count: usize,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let end = start.wrapping_add(count);
    let mut index = start;
    while index < end {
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


fn caller_frames(env: *mut c_void, args: &crate::rust_method::MethodArgs, locations: bool, ne: *mut c_void) -> crate::RubyResult<Value> {
    let start = if args.len() > 0 { args.get(0) } else { Value::from_fixnum(1) };
    let length = if args.len() > 1 { args.get(1) } else { Value::NIL };
    let mut detail = 0;
    let status = unsafe { nat_rust_env_capture_backtrace(env, ne, &mut detail) };
    let backtrace = crate::read_outcome(status, detail)? as *mut c_void;
    let data = unsafe { backtrace_data(backtrace) }.cast::<BacktraceData>();
    let mut window = CallerWindow { start: 0, count: 0 };
    let status = unsafe { nat_rust_select_caller(data, env, start, length, &mut window, ne, &mut detail) };
    if crate::read_outcome(status, detail)? == 0 {
        return Ok(Value::NIL);
    }
    let (_, result) = crate::array_object::ArrayHandle::create(window.count, ne)?;
    let status = unsafe { nat_rust_render_backtrace(data, result.to_bits() as *mut c_void, locations, window.start, window.count, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    core::hint::black_box(backtrace);
    Ok(result)
}

crate::rust_method::rust_method!(nat_rust_kernel_caller, |env, _, args, _, _, ne| caller_frames(env, &args, false, ne));
crate::rust_method::rust_method!(nat_rust_kernel_caller_locations, |env, _, args, _, _, ne| caller_frames(env, &args, true, ne));

unsafe fn negative_caller_argument(env: *mut c_void, value: i64, length: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = {
        let label: &[u8] = if length { b"negative size (" } else { b"negative level (" };
        raise(env, c"ArgumentError", &[Part::Text(label), Part::Integer(value), Part::Text(b")")], native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// object_layout.cpp checks this offset.
unsafe fn backtrace_data(backtrace: *mut c_void) -> *const c_void {
    (backtrace as *const u8).wrapping_add(8) as *const c_void
}

// caller's (start, length) or (range) arguments as bounds.
unsafe fn nat_rust_read_caller_arguments(
    env: *mut c_void, start: Value, length: Value, size: usize, arguments: *mut CallerArguments, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let integer = |value: Value| crate::integer_methods::integer_to_i64(env, value, native_exception);
        let result = match crate::range_object::range_endpoints(start) {
            Some((begin, end, exclusive)) if length.is_nil() => CallerArguments {
                start: if begin.is_nil() { 0 } else { integer(begin)? },
                end: if end.is_nil() { size as i64 } else { integer(end)? },
                range: true,
                inclusive: !exclusive,
            },
            _ => CallerArguments { start: integer(start)?, end: if length.is_nil() { i64::MAX } else { integer(length)? }, range: false, inclusive: false },
        };
        unsafe { arguments.write(result) };
        Ok(0)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

// Appends one frame to a backtrace Array: a Thread::Backtrace::Location, or
// the "file:line:in 'label'" String.
unsafe fn nat_rust_append_backtrace_item(
    output: *mut c_void, file: *const c_char, file_len: usize, label: *const c_char, label_len: usize, line: usize, locations: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let item = if locations {
            let mut detail = 0;
            let status = unsafe {
                crate::backtrace_location::nat_rust_new_backtrace_location(file.cast(), file_len, label.cast(), label_len, line, native_exception, &mut detail)
            };
            crate::read_value_outcome(status, detail)?
        } else {
            let mut digits = [0u8; 20];
            let mut start = digits.len();
            let mut rest = line;
            loop {
                start = start.wrapping_sub(1);
                if let Some(slot) = digits.get_mut(start) {
                    *slot = b'0'.wrapping_add((rest % 10) as u8);
                }
                rest /= 10;
                if rest == 0 || start == 0 {
                    break;
                }
            }
            let string = crate::string_object::string_from_bytes(file.cast(), file_len, crate::string_object::utf8_encoding(), native_exception)?;
            let pointer = string.to_bits() as *mut c_void;
            let pieces: [(*const u8, usize); 4] = [
                (b":".as_ptr(), 1),
                (digits.as_ptr().wrapping_add(start), digits.len().wrapping_sub(start)),
                (b":in '".as_ptr(), 5),
                (label.cast(), label_len),
            ];
            let mut index = 0;
            while let Some(&(bytes, length)) = pieces.get(index) {
                crate::string_object::append_bytes(pointer, bytes, length, native_exception)?;
                index = index.wrapping_add(1);
            }
            crate::string_object::append_bytes(pointer, b"'".as_ptr(), 1, native_exception)?;
            string
        };
        let mut detail = 0;
        let status = unsafe { crate::array_object::nat_rust_collect_array_element(Value::from_bits(output as u64), item, native_exception, &mut detail) };
        crate::read_outcome(status, detail)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

const BACKTRACE_KIND: u8 = 1;
const BACKTRACE_DATA_OFFSET: usize = 8;

/// The frames of a Backtrace cell as an Array of Strings, or of
/// Thread::Backtrace::Location objects with `locations`.
pub(crate) fn render(backtrace: *mut c_void, locations: bool, ne: *mut c_void) -> crate::RubyResult<Value> {
    let data = backtrace.cast::<u8>().wrapping_add(BACKTRACE_DATA_OFFSET).cast::<BacktraceData>();
    let count = unsafe { nat_rust_backtrace_len(data) };
    let (_, array) = crate::array_object::ArrayHandle::create(count, ne)?;
    let mut payload = 0;
    let status = unsafe { nat_rust_render_backtrace(data, array.to_bits() as *mut c_void, locations, 0, count, ne, &mut payload) };
    crate::read_outcome(status, payload)?;
    // The cell must stay reachable while rendering allocates.
    core::hint::black_box(backtrace);
    Ok(array)
}
// The C++ handle reserves 24 bytes for BacktraceData.
const BACKTRACE_SIZE: usize = BACKTRACE_DATA_OFFSET + 24;

/// A Backtrace cell holding the frames from `env` up through its callers.
///
/// # Safety
///
/// `env` must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_env_capture_backtrace(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    let cell = unsafe { nat_rust_heap_allocate(BACKTRACE_SIZE) };
    if cell.is_null() {
        unsafe { abort() };
    }
    let data = cell.wrapping_add(BACKTRACE_DATA_OFFSET).cast::<BacktraceData>();
    unsafe {
        cell.write(BACKTRACE_KIND);
        nat_rust_init_backtrace(data);
    }
    let mut detail = 0;
    let status = unsafe { crate::env::nat_rust_capture_backtrace(env, data, native_exception, &mut detail) };
    if !matches!(status, Status::Ok) {
        unsafe { payload.write(detail) };
        return status;
    }
    unsafe { payload.write(cell as u64) };
    Status::Ok
}
