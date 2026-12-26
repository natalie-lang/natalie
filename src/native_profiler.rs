// The `--profile-app` event recorder: sends, collections, and allocations,
// written at exit as a Chrome trace (profile-<seconds>.json in the working
// directory).

use crate::byte_buffer::{ByteResult, Bytes};
use crate::Value;
use core::ffi::{c_char, c_int, c_void};
use core::sync::atomic::{AtomicBool, Ordering};

// gc.cpp records the Gc and Allocate events.
#[allow(dead_code)]
#[repr(u8)]
#[derive(Clone, Copy)]
pub(crate) enum EventKind {
    Send,
    PublicSend,
    Gc,
    Allocate,
}

struct Event {
    kind: EventKind,
    name: Bytes,
    start: i64,
    end: i64,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static EVENTS: crate::gc::GcCell<alloc::vec::Vec<Event>> = crate::gc::GcCell::new(alloc::vec::Vec::new());

extern "C" {
    fn fopen(path: *const c_char, mode: *const c_char) -> *mut c_void;
    fn fwrite(data: *const c_void, size: usize, count: usize, file: *mut c_void) -> usize;
    fn fclose(file: *mut c_void) -> c_int;
    fn write(fd: c_int, buffer: *const c_void, count: usize) -> isize;
}

const CLOCK_REALTIME: c_int = 0;

/// Turns recording on. Executables built with `--profile-app` call this
/// first.
pub(crate) fn nat_rust_profiler_enable() {
    ENABLED.store(true, Ordering::SeqCst);
}

pub(crate) fn nat_rust_profiler_enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

/// The current wall-clock time in microseconds.
pub(crate) fn nat_rust_profiler_now() -> i64 {
    let time = crate::sys::clock_gettime(CLOCK_REALTIME).unwrap_or_default();
    time.seconds.wrapping_mul(1_000_000).wrapping_add(((time.nanoseconds as u64) / 1000) as i64)
}

fn record(kind: EventKind, name: Bytes, start: i64, end: i64) {
    EVENTS.with(|events| {
        if events.try_reserve(1).is_ok() {
            events.push(Event { kind, name, start, end });
        }
    });
}

pub(crate) fn record_event(kind: EventKind, name: &[u8], start: i64, end: i64) {
    if !nat_rust_profiler_enabled() {
        return;
    }
    let mut bytes = Bytes::new();
    if bytes.extend(name).is_ok() {
        record(kind, bytes, start, end);
    }
}

fn append_class_name(bytes: &mut Bytes, value: Value) -> ByteResult<()> {
    let class = crate::object::value_class(value);
    let name = crate::module_object::module_name(class, false).ok().flatten();
    let Some(name) = name else {
        bytes.extend(b"Anonymous")?;
        return Ok(());
    };
    let string = name.to_bits() as *mut c_void;
    crate::string_object::with_string_bytes(string, |name| bytes.extend(name))?;
    Ok(())
}

/// Records a send as `Receiver.method(ArgumentClass,...)`.
pub(crate) fn record_send(kind: EventKind, receiver: Value, name: Value, args: &crate::args::NativeArgs, start: i64) {
    // Profiling is best effort; discard the whole record on allocation failure.
    let _ = (|| -> ByteResult<()> {
        let mut bytes = Bytes::new();
        append_class_name(&mut bytes, receiver)?;
        bytes.push(b'.')?;
        if let Ok(string) = crate::symbol_object::symbol_name(name.to_bits() as *const c_void) {
            let string = string.to_bits() as *mut c_void;
            crate::string_object::with_string_bytes(string, |name| bytes.extend(name))?;
        }
        bytes.push(b'(')?;
        for index in 0..args.count() {
            if index > 0 {
                bytes.push(b',')?;
            }
            append_class_name(&mut bytes, args.value(index))?;
        }
        bytes.push(b')')?;
        record(kind, bytes, start, nat_rust_profiler_now());
        Ok(())
    })();
}

fn append_number(bytes: &mut Bytes, number: i64) -> ByteResult<()> {
    if number < 0 {
        bytes.push(b'-')?;
    }
    let mut magnitude = number.unsigned_abs();
    let start = bytes.len();
    loop {
        bytes.push(b'0'.wrapping_add((magnitude % 10) as u8))?;
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    bytes.reverse_from(start);
    Ok(())
}

fn category(kind: EventKind) -> &'static [u8] {
    match kind {
        EventKind::Send => b"send",
        EventKind::PublicSend => b"public_send",
        EventKind::Gc | EventKind::Allocate => b"system",
    }
}

/// Writes the recorded events and prints the file's path.
pub(crate) fn nat_rust_profiler_dump() {
    // Profiling is best effort; discard the whole record on allocation failure.
    let _ = (|| -> ByteResult<()> {
        if !nat_rust_profiler_enabled() {
            return Ok(());
        }
        let mut path = Bytes::new();
        let mut directory = [0u8; 4096];
        let Some(cwd) = crate::sys::getcwd(&mut directory) else { return Ok(()) };
        path.extend(cwd)?;
        path.extend(b"/profile-")?;
        append_number(&mut path, ((nat_rust_profiler_now() as u64) / 1_000_000) as i64)?;
        path.extend(b".json")?;
        let display_length = path.len();
        path.push(0)?;

        let pid = i64::from(crate::sys::getpid());
        let mut json = Bytes::new();
        json.push(b'[')?;
        EVENTS.with_ref(|events| -> ByteResult<()> {
            for (index, event) in events.iter().enumerate() {
                if index > 0 {
                    json.push(b',')?;
                }
                json.extend(b"{\"name\":\"")?;
                json.extend(&event.name)?;
                json.extend(b"\",\"cat\": \"")?;
                json.extend(category(event.kind))?;
                json.extend(b"\",\"ph\": \"X\",\"ts\": \"")?;
                append_number(&mut json, event.start)?;
                json.extend(b"\",\"dur\": \"")?;
                append_number(&mut json, event.end.wrapping_sub(event.start))?;
                json.extend(b"\",\"pid\": \"")?;
                append_number(&mut json, pid)?;
                json.extend(b"\",\"tid\": \"0\"}")?;
            }
            Ok(())
        })?;
        json.push(b']')?;

        let file = unsafe { fopen(path.as_ptr().cast(), c"w+".as_ptr()) };
        if file.is_null() {
            return Ok(());
        }
        unsafe {
            fwrite(json.as_ptr().cast(), 1, json.len(), file);
            fclose(file);
        }
        let mut message = Bytes::new();
        message.extend(b"Profile path: ")?;
        message.extend(&path[..display_length])?;
        message.push(b'\n')?;
        unsafe { write(1, message.as_ptr().cast(), message.len()) };
        Ok(())
    })();
}

/// Frees the recorded events at exit.
pub(crate) fn nat_rust_profiler_free() {
    EVENTS.with(|events| *events = alloc::vec::Vec::new());
}
