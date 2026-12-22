use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    array_storage::{range_width, resolve_index},
    RubyResult, Value,
};
use alloc::vec::Vec;

struct Frame {
    bytes: Vec<u8>,
    file_len: usize,
    line: usize,
}

#[derive(Default)]
pub(crate) struct BacktraceData {
    frames: Vec<Frame>,
}

struct CallerArguments {
    start: i64,
    end: i64,
    range: bool,
    inclusive: bool,
}

struct CallerWindow {
    start: usize,
    count: usize,
}

fn caller_window(frame_count: usize, arguments: CallerArguments) -> Option<CallerWindow> {
    let first = frame_count.min(1);
    let size = frame_count.saturating_sub(first);
    if !arguments.range && arguments.end == 0 {
        return Some(CallerWindow { start: first, count: 0 });
    }
    let start = if arguments.start == size as i64 { size } else { resolve_index(size, arguments.start)? };
    let length = if arguments.range { range_width(size, start as i64, arguments.end, arguments.inclusive) } else { arguments.end };
    Some(CallerWindow { start: first.wrapping_add(start), count: (length as usize).min(size.wrapping_sub(start)) })
}

impl BacktraceData {
    pub(crate) fn push(&mut self, file: &[u8], label: &[u8], blocks: usize, line: usize) {
        const BLOCK_PREFIX: &[u8] = b"block in ";
        let capacity = blocks.saturating_mul(BLOCK_PREFIX.len()).saturating_add(file.len()).saturating_add(label.len());
        let mut bytes = Vec::with_capacity(capacity);
        bytes.extend_from_slice(file);
        for _ in 0..blocks {
            bytes.extend_from_slice(BLOCK_PREFIX);
        }
        bytes.extend_from_slice(label);
        self.frames.push(Frame { bytes, file_len: file.len(), line });
    }

    fn render(&self, window: CallerWindow, locations: bool) -> RubyResult<Value> {
        let (_, array) = Gc::<ArrayObject>::create(window.count)?;
        for frame in self.frames.iter().skip(window.start).take(window.count) {
            crate::array_object::collect_array_element(array, frame.render(locations)?);
        }
        Ok(array)
    }
}

/// # Safety
///
/// `data` holds an initialized BacktraceData that nothing uses afterward.
pub(crate) unsafe fn nat_rust_drop_backtrace(data: *mut BacktraceData) {
    unsafe { data.drop_in_place() };
}

fn caller_frames(env: crate::env::EnvRef, args: &crate::rust_method::MethodArgs, locations: bool) -> crate::RubyResult<Value> {
    let data = crate::env::capture_frames(env)?;
    let Some(window) = read_caller_window(env, args, data.frames.len())? else { return Ok(Value::NIL) };
    data.render(window, locations)
}

fn read_caller_window(
    env: crate::env::EnvRef,
    args: &crate::rust_method::MethodArgs,
    frame_count: usize,
) -> RubyResult<Option<CallerWindow>> {
    let start = if args.len() > 0 { args.get(0) } else { Value::from_fixnum(1) };
    let length = if args.len() > 1 { args.get(1) } else { Value::NIL };
    let arguments = read_caller_arguments(env, start, length, frame_count.saturating_sub(1))?;
    if !arguments.range {
        if arguments.start < 0 {
            negative_caller_argument(env, arguments.start, false)?;
        }
        if arguments.end < 0 {
            negative_caller_argument(env, arguments.end, true)?;
        }
    }
    Ok(caller_window(frame_count, arguments))
}

crate::rust_method::rust_method!(nat_rust_kernel_caller, |env, _, args, _, _| caller_frames(env, &args, false));
crate::rust_method::rust_method!(nat_rust_kernel_caller_locations, |env, _, args, _, _| caller_frames(env, &args, true));
crate::rust_method::rust_method!(nat_rust_thread_each_caller_location, |env, _, args, _, block| {
    let data = crate::env::capture_frames(env)?;
    let Some(window) = read_caller_window(env, &args, data.frames.len())? else { return Ok(Value::NIL) };
    for frame in data.frames.iter().skip(window.start).take(window.count) {
        if block.is_null() {
            return crate::errors::raise(env, c"LocalJumpError", &[crate::errors::Part::Text(b"no block given")]);
        }
        block.run(&[frame.render(true)?])?;
    }
    Ok(Value::NIL)
});

fn negative_caller_argument(env: crate::env::EnvRef, value: i64, length: bool) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = {
        let label: &[u8] = if length { b"negative size (" } else { b"negative level (" };
        raise(env, c"ArgumentError", &[Part::Text(label), Part::Integer(value), Part::Text(b")")])
    };
    outcome
}

// caller's (start, length) or (range) arguments as bounds.
fn read_caller_arguments(env: crate::env::EnvRef, start: Value, length: Value, size: usize) -> crate::RubyResult<CallerArguments> {
    let integer = |value: Value| crate::integer_methods::integer_to_i64(env, value);
    Ok(match crate::range_object::range_endpoints(start) {
        Some((begin, end, exclusive)) if length.is_nil() => CallerArguments {
            start: if begin.is_nil() { 0 } else { integer(begin)? },
            end: if end.is_nil() { size as i64 } else { integer(end)? },
            range: true,
            inclusive: !exclusive,
        },
        _ => CallerArguments {
            start: integer(start)?,
            end: if length.is_nil() { i64::MAX } else { integer(length)? },
            range: false,
            inclusive: false,
        },
    })
}

impl Frame {
    fn render(&self, locations: bool) -> RubyResult<Value> {
        let (file, label) = self.bytes.split_at(self.file_len);
        if locations {
            return crate::backtrace_location::nat_rust_new_backtrace_location(file, label, self.line);
        }
        let mut digits = [0u8; 20];
        let mut start = digits.len();
        let mut rest = self.line;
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
        let string = crate::string_object::string_from_slice(file, crate::string_object::utf8_encoding())?;
        let pointer = string.to_bits() as *mut core::ffi::c_void;
        let pieces: [&[u8]; 4] = [b":", digits.get(start..).unwrap_or(&[]), b":in '", label];
        for piece in pieces {
            crate::string_object::append_slice(pointer, piece)?;
        }
        crate::string_object::append_slice(pointer, b"'")?;
        Ok(string)
    }
}

const BACKTRACE_KIND: u8 = 1;
#[repr(C)]
pub(crate) struct BacktraceCell {
    header: crate::gc::CellHeader,
    data: BacktraceData,
}

unsafe impl crate::gc::CellType for BacktraceCell {
    const KIND: u8 = BACKTRACE_KIND;
}

/// A live Backtrace cell.
pub(crate) type BacktraceRef = crate::gc::CellRef<BacktraceCell>;

const _: () = assert!(core::mem::offset_of!(BacktraceCell, data) == 8);

/// The frames of a Backtrace cell as an Array of Strings, or of
/// Thread::Backtrace::Location objects with `locations`.
pub(crate) fn render(backtrace: BacktraceRef, locations: bool) -> crate::RubyResult<Value> {
    // Published frames are immutable. Keep their owning cell live across allocations.
    let data = unsafe { &(*backtrace.as_ptr()).data };
    let result = data.render(CallerWindow { start: 0, count: data.frames.len() }, locations);
    core::hint::black_box(backtrace);
    result
}

/// A Backtrace cell holding the frames from `env` up through its callers.
pub(crate) fn capture_backtrace(env: crate::env::EnvRef) -> crate::RubyResult<BacktraceRef> {
    let data = crate::env::capture_frames(env)?;
    Ok(crate::gc::allocate_cell::<BacktraceCell>(|cell| unsafe {
        core::ptr::addr_of_mut!((*cell).data).write(data);
    }))
}
