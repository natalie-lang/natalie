// The `--profile-app` event recorder: sends, collections, and allocations,
// written at exit as a Chrome trace (profile-<seconds>.json in the working
// directory).

use crate::byte_buffer::Bytes;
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
static mut EVENTS: *mut Event = core::ptr::null_mut();
static mut EVENT_COUNT: usize = 0;
static mut EVENT_CAPACITY: usize = 0;

#[repr(C)]
struct Timespec {
    seconds: i64,
    nanoseconds: core::ffi::c_long,
}

extern "C" {
    fn clock_gettime(clock: c_int, time: *mut Timespec) -> c_int;
    fn realloc(address: *mut c_void, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn getpid() -> c_int;
    fn getcwd(buffer: *mut c_char, size: usize) -> *mut c_char;
    fn fopen(path: *const c_char, mode: *const c_char) -> *mut c_void;
    fn fwrite(data: *const c_void, size: usize, count: usize, file: *mut c_void) -> usize;
    fn fclose(file: *mut c_void) -> c_int;
    fn write(fd: c_int, buffer: *const c_void, count: usize) -> isize;
    fn strlen(text: *const c_char) -> usize;
}

const CLOCK_REALTIME: c_int = 0;

/// Turns recording on. Executables built with `--profile-app` call this
/// first.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_profiler_enable() {
    ENABLED.swap(true, Ordering::SeqCst);
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_profiler_enabled() -> bool {
    // Atomic loads can panic on bad orderings; fetch_or(false) can't.
    ENABLED.fetch_or(false, Ordering::SeqCst)
}

/// The current wall-clock time in microseconds.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_profiler_now() -> i64 {
    let mut time = Timespec { seconds: 0, nanoseconds: 0 };
    unsafe { clock_gettime(CLOCK_REALTIME, &mut time) };
    time.seconds.wrapping_mul(1_000_000).wrapping_add(((time.nanoseconds as u64) / 1000) as i64)
}

fn record(kind: EventKind, name: Bytes, start: i64, end: i64) {
    let _lock = crate::gc::GcLock::new();
    unsafe {
        if EVENT_COUNT == EVENT_CAPACITY {
            let capacity = if EVENT_CAPACITY == 0 { 1024 } else { EVENT_CAPACITY.wrapping_mul(2) };
            let events = realloc(EVENTS.cast(), capacity.wrapping_mul(core::mem::size_of::<Event>())).cast::<Event>();
            if events.is_null() {
                return;
            }
            EVENTS = events;
            EVENT_CAPACITY = capacity;
        }
        EVENTS.add(EVENT_COUNT).write(Event { kind, name, start, end });
        EVENT_COUNT = EVENT_COUNT.wrapping_add(1);
    }
}

/// Records a native event named by a NUL-terminated string.
///
/// # Safety
///
/// `name` is NUL-terminated.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_profiler_push(kind: EventKind, name: *const c_char, start: i64, end: i64) {
    if !nat_rust_profiler_enabled() {
        return;
    }
    let mut bytes = Bytes::new();
    let length = unsafe { strlen(name) };
    let mut index = 0;
    while index < length {
        bytes.push(unsafe { name.cast::<u8>().add(index).read() });
        index = index.wrapping_add(1);
    }
    record(kind, bytes, start, end);
}

fn append_class_name(bytes: &mut Bytes, value: Value) {
    let class = unsafe { crate::object::nat_rust_value_class(value) };
    let name = crate::module_object::module_name(class, false, core::ptr::null_mut()).ok().flatten();
    let Some(name) = name else {
        bytes.extend(b"Anonymous");
        return;
    };
    let string = name.to_bits() as *mut c_void;
    let address = unsafe { crate::string_object::string_bytes_address(string) };
    let length = unsafe { crate::string_object::string_length_at(string) };
    let mut index = 0;
    while index < length {
        bytes.push(unsafe { address.add(index).read() });
        index = index.wrapping_add(1);
    }
}

/// Records a send as `Receiver.method(ArgumentClass,...)`.
///
/// # Safety
///
/// `name` is a Symbol and `args` holds `count` values.
pub(crate) unsafe fn record_send(kind: EventKind, receiver: Value, name: Value, args: *const Value, count: usize, start: i64) {
    let mut bytes = Bytes::new();
    append_class_name(&mut bytes, receiver);
    bytes.push(b'.');
    if let Ok(string) = crate::symbol_object::symbol_name(name.to_bits() as *const c_void, core::ptr::null_mut()) {
        let string = string.to_bits() as *mut c_void;
        let address = unsafe { crate::string_object::string_bytes_address(string) };
        let length = unsafe { crate::string_object::string_length_at(string) };
        let mut index = 0;
        while index < length {
            bytes.push(unsafe { address.add(index).read() });
            index = index.wrapping_add(1);
        }
    }
    bytes.push(b'(');
    let mut index = 0;
    while index < count {
        if index > 0 {
            bytes.push(b',');
        }
        append_class_name(&mut bytes, unsafe { args.add(index).read() });
        index = index.wrapping_add(1);
    }
    bytes.push(b')');
    record(kind, bytes, start, nat_rust_profiler_now());
}

/// [`record_send`] for C++ sends.
///
/// # Safety
///
/// `name` is a Symbol and `args` holds `count` values.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_profiler_record_send(kind: EventKind, receiver: Value, name: Value, args: *const Value, count: usize, start: i64) {
    unsafe { record_send(kind, receiver, name, args, count, start) };
}

fn append_number(bytes: &mut Bytes, number: i64) {
    if number < 0 {
        bytes.push(b'-');
    }
    let mut magnitude = number.unsigned_abs();
    let start = bytes.length;
    loop {
        bytes.push(b'0'.wrapping_add((magnitude % 10) as u8));
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    bytes.reverse_from(start);
}

fn category(kind: EventKind) -> &'static [u8] {
    match kind {
        EventKind::Send => b"send",
        EventKind::PublicSend => b"public_send",
        EventKind::Gc | EventKind::Allocate => b"system",
    }
}

/// Writes the recorded events and prints the file's path.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_profiler_dump() {
    if !nat_rust_profiler_enabled() {
        return;
    }
    let mut path = Bytes::new();
    let mut directory = [0 as c_char; 4096];
    if unsafe { getcwd(directory.as_mut_ptr(), directory.len()) }.is_null() {
        return;
    }
    let mut index = 0;
    while let Some(&byte) = directory.get(index) {
        if byte == 0 {
            break;
        }
        path.push(byte as u8);
        index = index.wrapping_add(1);
    }
    path.extend(b"/profile-");
    append_number(&mut path, ((nat_rust_profiler_now() as u64) / 1_000_000) as i64);
    path.extend(b".json");
    let display_length = path.length;
    path.push(0);

    let pid = i64::from(unsafe { getpid() });
    let mut json = Bytes::new();
    json.push(b'[');
    let mut index = 0;
    while index < unsafe { EVENT_COUNT } {
        let event = unsafe { &*EVENTS.add(index) };
        if index > 0 {
            json.push(b',');
        }
        json.extend(b"{\"name\":\"");
        let mut offset = 0;
        while offset < event.name.length {
            json.push(unsafe { event.name.data.add(offset).read() });
            offset = offset.wrapping_add(1);
        }
        json.extend(b"\",\"cat\": \"");
        json.extend(category(event.kind));
        json.extend(b"\",\"ph\": \"X\",\"ts\": \"");
        append_number(&mut json, event.start);
        json.extend(b"\",\"dur\": \"");
        append_number(&mut json, event.end.wrapping_sub(event.start));
        json.extend(b"\",\"pid\": \"");
        append_number(&mut json, pid);
        json.extend(b"\",\"tid\": \"0\"}");
        index = index.wrapping_add(1);
    }
    json.push(b']');

    let file = unsafe { fopen(path.data.cast(), c"w+".as_ptr()) };
    if file.is_null() {
        return;
    }
    unsafe {
        fwrite(json.data.cast(), 1, json.length, file);
        fclose(file);
    }
    let mut message = Bytes::new();
    message.extend(b"Profile path: ");
    let mut offset = 0;
    while offset < display_length {
        message.push(unsafe { path.data.add(offset).read() });
        offset = offset.wrapping_add(1);
    }
    message.push(b'\n');
    unsafe { write(1, message.data.cast(), message.length) };
}

/// Frees the recorded events at exit.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_profiler_free() {
    let _lock = crate::gc::GcLock::new();
    unsafe {
        let mut index = 0;
        while index < EVENT_COUNT {
            core::ptr::drop_in_place(EVENTS.add(index));
            index = index.wrapping_add(1);
        }
        free(EVENTS.cast());
        EVENTS = core::ptr::null_mut();
        EVENT_COUNT = 0;
        EVENT_CAPACITY = 0;
    }
}
