#![no_std]

// Each Zlib::ZStream instance is a native data object holding a `Stream`,
// allocated with calloc so it never moves: zlib keeps a pointer back to its
// z_stream. Output accumulates in the stream's own buffer and is copied into
// a new String when Ruby asks for it, so the stream holds no Ruby values.

use core::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use core::sync::atomic::{AtomicBool, Ordering};
use natalie_runtime::ext::{
    binary_string, box_integer_magnitude, integer_argument, native_data, native_data_class, new_array, raise_errno, send_with_arguments,
    set_native_data, string_argument, string_from_c_str, top_level_constant, with_string_bytes, with_string_copy, CallArgs, Env, RubyExit,
    RubyResult, Value,
};

#[repr(C)]
struct ZStreamC {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *mut c_void,
    zfree: *mut c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

// What one deflate or inflate call did.
struct Step {
    status: c_int,
    consumed: usize,
    produced: usize,
}

// The zlib and libc calls, each wrapped so its arguments come from Rust
// references and slices. zlib checks that a z_stream was initialized (and
// hasn't moved) on every call, returning Z_STREAM_ERROR otherwise, so the
// stream methods are safe on any ZStreamC.
mod sys {
    use super::{Step, ZStreamC};
    use core::ffi::{c_char, c_int, c_uint, c_ulong, c_void, CStr};

    extern "C" {
        fn zlibVersion() -> *const c_char;
        fn deflateInit2_(
            stream: *mut ZStreamC,
            level: c_int,
            method: c_int,
            window_bits: c_int,
            mem_level: c_int,
            strategy: c_int,
            version: *const c_char,
            stream_size: c_int,
        ) -> c_int;
        fn deflate(stream: *mut ZStreamC, flush: c_int) -> c_int;
        fn deflateEnd(stream: *mut ZStreamC) -> c_int;
        fn deflateReset(stream: *mut ZStreamC) -> c_int;
        fn deflateParams(stream: *mut ZStreamC, level: c_int, strategy: c_int) -> c_int;
        fn deflateSetDictionary(stream: *mut ZStreamC, dictionary: *const u8, length: c_uint) -> c_int;
        fn inflateInit2_(stream: *mut ZStreamC, window_bits: c_int, version: *const c_char, stream_size: c_int) -> c_int;
        fn inflate(stream: *mut ZStreamC, flush: c_int) -> c_int;
        fn inflateEnd(stream: *mut ZStreamC) -> c_int;
        fn adler32_z(adler: c_ulong, buffer: *const u8, length: usize) -> c_ulong;
        fn crc32_z(crc: c_ulong, buffer: *const u8, length: usize) -> c_ulong;
        fn get_crc_table() -> *const u32;
        fn calloc(count: usize, size: usize) -> *mut c_void;
        pub(super) fn realloc(pointer: *mut c_void, size: usize) -> *mut c_void;
        pub(super) fn free(pointer: *mut c_void);
    }

    const Z_DEFLATED: c_int = 8;
    const STREAM_SIZE: c_int = core::mem::size_of::<ZStreamC>() as c_int;

    pub(super) fn version() -> &'static CStr {
        // SAFETY: zlib returns a static NUL-terminated string.
        unsafe { CStr::from_ptr(zlibVersion()) }
    }

    pub(super) fn adler32(adler: c_ulong, bytes: &[u8]) -> c_ulong {
        // SAFETY: zlib reads exactly `bytes.len()` bytes.
        unsafe { adler32_z(adler, bytes.as_ptr(), bytes.len()) }
    }

    pub(super) fn crc32(crc: c_ulong, bytes: &[u8]) -> c_ulong {
        // SAFETY: zlib reads exactly `bytes.len()` bytes.
        unsafe { crc32_z(crc, bytes.as_ptr(), bytes.len()) }
    }

    pub(super) fn crc_table() -> &'static [u32; 256] {
        // SAFETY: zlib returns its static table of 256 entries.
        unsafe { &*get_crc_table().cast() }
    }

    /// Zeroed memory for `size` bytes, or null.
    pub(super) fn alloc_zeroed(size: usize) -> *mut c_void {
        // SAFETY: calloc has no preconditions.
        unsafe { calloc(1, size) }
    }

    impl ZStreamC {
        pub(super) const EMPTY: Self = Self {
            next_in: core::ptr::null(),
            avail_in: 0,
            total_in: 0,
            next_out: core::ptr::null_mut(),
            avail_out: 0,
            total_out: 0,
            msg: core::ptr::null(),
            state: core::ptr::null_mut(),
            zalloc: core::ptr::null_mut(),
            zfree: core::ptr::null_mut(),
            opaque: core::ptr::null_mut(),
            data_type: 0,
            adler: 0,
            reserved: 0,
        };

        pub(super) fn deflate_init(&mut self, level: c_int, window_bits: c_int, mem_level: c_int, strategy: c_int) -> c_int {
            // SAFETY: `self` is a z_stream with null allocator fields.
            unsafe { deflateInit2_(self, level, Z_DEFLATED, window_bits, mem_level, strategy, zlibVersion(), STREAM_SIZE) }
        }

        pub(super) fn inflate_init(&mut self, window_bits: c_int) -> c_int {
            // SAFETY: as in `deflate_init`.
            unsafe { inflateInit2_(self, window_bits, zlibVersion(), STREAM_SIZE) }
        }

        // Points the stream at `input` and `output` for one call. zlib only
        // reads these pointers during calls, and every call sets them first.
        fn prepare(&mut self, input: &[u8], output: &mut [u8]) {
            self.next_in = input.as_ptr();
            self.avail_in = input.len() as c_uint;
            self.next_out = output.as_mut_ptr();
            self.avail_out = output.len() as c_uint;
        }

        fn step(&self, input: &[u8], output: &[u8], status: c_int) -> Step {
            Step {
                status,
                consumed: input.len().wrapping_sub(self.avail_in as usize),
                produced: output.len().wrapping_sub(self.avail_out as usize),
            }
        }

        /// Compresses from `input` (at most `c_uint::MAX` bytes) into `output`.
        pub(super) fn deflate(&mut self, input: &[u8], output: &mut [u8], flush: c_int) -> Step {
            self.prepare(input, output);
            // SAFETY: `prepare` pointed the stream at live slices of the given lengths.
            let status = unsafe { deflate(self, flush) };
            self.step(input, output, status)
        }

        /// Decompresses from `input` (at most `c_uint::MAX` bytes) into `output`.
        pub(super) fn inflate(&mut self, input: &[u8], output: &mut [u8], flush: c_int) -> Step {
            self.prepare(input, output);
            // SAFETY: as in `deflate`.
            let status = unsafe { inflate(self, flush) };
            self.step(input, output, status)
        }

        pub(super) fn deflate_set_dictionary(&mut self, dictionary: &[u8]) -> c_int {
            // SAFETY: zlib copies `dictionary.len()` bytes.
            unsafe { deflateSetDictionary(self, dictionary.as_ptr(), dictionary.len() as c_uint) }
        }

        pub(super) fn deflate_reset(&mut self) -> c_int {
            // SAFETY: zlib checks the stream.
            unsafe { deflateReset(self) }
        }

        pub(super) fn deflate_params(&mut self, level: c_int, strategy: c_int) -> c_int {
            self.prepare(&[], &mut []);
            // SAFETY: deflateParams may compress pending input; the stream points at empty slices.
            unsafe { deflateParams(self, level, strategy) }
        }

        /// Frees zlib's state; later calls report Z_STREAM_ERROR.
        pub(super) fn end(&mut self, inflater: bool) {
            // SAFETY: zlib checks the stream and nulls its state.
            unsafe {
                if inflater {
                    inflateEnd(self);
                } else {
                    deflateEnd(self);
                }
            }
        }
    }
}

const Z_OK: c_int = 0;
const Z_STREAM_END: c_int = 1;
const Z_NEED_DICT: c_int = 2;
const Z_ERRNO: c_int = -1;
const Z_STREAM_ERROR: c_int = -2;
const Z_DATA_ERROR: c_int = -3;
const Z_MEM_ERROR: c_int = -4;
const Z_NO_FLUSH: c_int = 0;
const Z_FINISH: c_int = 4;
const BUFFER_SIZE: usize = 16384;
const MAX_CHUNK: usize = 1 << 30;

// A growable byte buffer on the C heap.
struct Output {
    bytes: *mut u8,
    length: usize,
    capacity: usize,
}

impl Output {
    const EMPTY: Self = Self { bytes: core::ptr::null_mut(), length: 0, capacity: 0 };

    fn as_slice(&self) -> &[u8] {
        if self.bytes.is_null() {
            return &[];
        }
        // SAFETY: `bytes` holds `length` initialized bytes.
        unsafe { core::slice::from_raw_parts(self.bytes, self.length) }
    }

    fn clear(&mut self) {
        self.length = 0;
    }

    // False when out of memory.
    fn push(&mut self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return true;
        }
        let needed = self.length.wrapping_add(bytes.len());
        if needed > self.capacity {
            let mut capacity = if self.capacity == 0 { BUFFER_SIZE } else { self.capacity };
            while capacity < needed {
                capacity = capacity.wrapping_mul(2);
            }
            // SAFETY: `bytes` is null or this buffer's own allocation.
            let grown = unsafe { sys::realloc(self.bytes.cast(), capacity) }.cast::<u8>();
            if grown.is_null() {
                return false;
            }
            self.bytes = grown;
            self.capacity = capacity;
        }
        // SAFETY: the allocation has room for `needed` bytes.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), self.bytes.add(self.length), bytes.len()) };
        self.length = needed;
        true
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: `bytes` is null or this buffer's own allocation.
        unsafe { sys::free(self.bytes.cast()) };
    }
}

struct Stream {
    z: ZStreamC,
    // Set while a method uses the stream, so two threads can't share it.
    busy: AtomicBool,
    inflater: bool,
    closed: bool,
    input_ended: bool,
    output: Output,
    // How much of `output` has been returned to Ruby.
    taken: usize,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.z.end(self.inflater);
    }
}

// Why a stream method failed. The error is raised once the stream is no
// longer borrowed, since raising runs Ruby code.
enum Fail {
    Status(c_int),
    NotReady,
    Exit(RubyExit),
}

impl From<RubyExit> for Fail {
    fn from(exit: RubyExit) -> Self {
        Fail::Exit(exit)
    }
}

unsafe extern "C" fn release_stream(pointer: *mut c_void) {
    // SAFETY: `pointer` is a Stream that `begin` allocated for this object,
    // and the object is gone, so nothing borrows it.
    unsafe {
        core::ptr::drop_in_place(pointer.cast::<Stream>());
        sys::free(pointer);
    }
}

fn zlib_error<T>(env: Env, reason: Value) -> RubyResult<T> {
    let zlib = top_level_constant(env, c"Zlib")?;
    send_with_arguments(env, zlib, c"_error", &[reason])?;
    natalie_runtime::ext::integer_error(env, c"RuntimeError", c"Zlib._error returned")
}

fn status_error<T>(env: Env, status: c_int) -> RubyResult<T> {
    if status == Z_ERRNO {
        return raise_errno(env);
    }
    zlib_error(env, Value::from_fixnum(status as i64))
}

fn not_ready<T>(env: Env) -> RubyResult<T> {
    let message = string_from_c_str(c"stream is not ready")?;
    zlib_error(env, message)
}

/// Runs `use_stream` with the object's stream, then raises any failure.
fn with_stream<R>(env: Env, object: Value, use_stream: impl FnOnce(&mut Stream) -> Result<R, Fail>) -> RubyResult<R> {
    let pointer = native_data(object).cast::<Stream>();
    if pointer.is_null() {
        return not_ready(env);
    }
    // SAFETY: the object's native data is the Stream `begin` gave it. Only
    // the shared `busy` flag is touched until this call owns the stream.
    let busy = unsafe { &*core::ptr::addr_of!((*pointer).busy) };
    if busy.swap(true, Ordering::Acquire) {
        let message = string_from_c_str(c"stream is in use by another thread")?;
        return zlib_error(env, message);
    }
    // SAFETY: this call set `busy`, so it is the stream's only user.
    let result = use_stream(unsafe { &mut *pointer });
    busy.store(false, Ordering::Release);
    match result {
        Ok(value) => Ok(value),
        Err(Fail::Status(status)) => status_error(env, status),
        Err(Fail::NotReady) => not_ready(env),
        Err(Fail::Exit(exit)) => Err(exit),
    }
}

fn int_argument(env: Env, value: Value) -> RubyResult<c_int> {
    Ok(integer_argument(env, value)? as c_int)
}

// The output not yet returned to Ruby, or all of it.
fn output(stream: &mut Stream, all: bool) -> Result<Value, Fail> {
    let start = if all { 0 } else { stream.taken };
    let value = binary_string(stream.output.as_slice().get(start..).unwrap_or(&[]))?;
    if !all {
        stream.taken = stream.output.length;
    }
    Ok(value)
}

fn push_output(stream: &mut Stream, bytes: &[u8]) -> Result<(), Fail> {
    if stream.output.push(bytes) {
        Ok(())
    } else {
        Err(Fail::Status(Z_MEM_ERROR))
    }
}

// Gives the object a fresh stream, releasing any previous one.
fn begin(env: Env, object: Value, inflater: bool) -> RubyResult<()> {
    let pointer = sys::alloc_zeroed(core::mem::size_of::<Stream>()).cast::<Stream>();
    if pointer.is_null() {
        return status_error(env, Z_MEM_ERROR);
    }
    let stream = Stream {
        z: ZStreamC::EMPTY,
        busy: AtomicBool::new(false),
        inflater,
        closed: false,
        input_ended: false,
        output: Output::EMPTY,
        taken: 0,
    };
    // SAFETY: `pointer` is a fresh allocation sized and aligned for a Stream.
    unsafe { pointer.write(stream) };
    let previous = native_data(object);
    if !set_native_data(object, pointer.cast(), Some(release_stream)) {
        // SAFETY: `pointer` was never handed out.
        unsafe { release_stream(pointer.cast()) };
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"not a Zlib::ZStream");
    }
    if !previous.is_null() {
        // SAFETY: `previous` was this object's Stream and nothing refers to it now.
        unsafe { release_stream(previous) };
    }
    Ok(())
}

fn check(status: c_int) -> Result<(), Fail> {
    if status == Z_OK {
        Ok(())
    } else {
        Err(Fail::Status(status))
    }
}

fn deflate_initialize(env: Env, object: Value, args: CallArgs) -> RubyResult<Value> {
    let level = int_argument(env, args.get(0))?;
    let window_bits = int_argument(env, args.get(1))?;
    let mem_level = int_argument(env, args.get(2))?;
    let strategy = int_argument(env, args.get(3))?;
    begin(env, object, false)?;
    with_stream(env, object, |stream| check(stream.z.deflate_init(level, window_bits, mem_level, strategy)))?;
    Ok(object)
}

fn run_deflate(stream: &mut Stream, input: &[u8], flush: c_int) -> Result<(), Fail> {
    let mut buffer = [0u8; BUFFER_SIZE];
    let mut rest = input;
    loop {
        let (chunk, after) = rest.split_at(rest.len().min(MAX_CHUNK));
        let mut pending = chunk;
        loop {
            let step = stream.z.deflate(pending, &mut buffer, flush);
            if step.status == Z_STREAM_ERROR {
                return Err(Fail::NotReady);
            }
            push_output(stream, buffer.get(..step.produced).unwrap_or(&[]))?;
            pending = pending.get(step.consumed..).unwrap_or(&[]);
            if step.produced < BUFFER_SIZE {
                break;
            }
        }
        rest = after;
        if rest.is_empty() {
            return Ok(());
        }
    }
}

fn deflate_append(env: Env, object: Value, args: CallArgs) -> RubyResult<Value> {
    let input = string_argument(env, args.get(0))?;
    let flush = if args.get(1).is_nil() { Z_NO_FLUSH } else { int_argument(env, args.get(1))? };
    let take = args.get(2).is_truthy();
    with_string_copy(input, |bytes| {
        with_stream(env, object, |stream| {
            run_deflate(stream, bytes, flush)?;
            if take {
                output(stream, false)
            } else {
                Ok(Value::NIL)
            }
        })
    })
}

fn deflate_finish(env: Env, object: Value, _: CallArgs) -> RubyResult<Value> {
    with_stream(env, object, |stream| {
        run_deflate(stream, &[], Z_FINISH)?;
        output(stream, false)
    })
}

fn deflate_set_dictionary(env: Env, object: Value, args: CallArgs) -> RubyResult<Value> {
    let dictionary = string_argument(env, args.get(0))?;
    with_string_copy(dictionary, |bytes| with_stream(env, object, |stream| check(stream.z.deflate_set_dictionary(bytes))))?;
    Ok(object)
}

// Resets the stream with new parameters and drops its output, for
// Deflate#params to replay what it had compressed so far.
fn deflate_reset_params(env: Env, object: Value, args: CallArgs) -> RubyResult<Value> {
    let level = int_argument(env, args.get(0))?;
    let strategy = int_argument(env, args.get(1))?;
    with_stream(env, object, |stream| {
        check(stream.z.deflate_reset())?;
        check(stream.z.deflate_params(level, strategy))?;
        stream.output.clear();
        stream.taken = 0;
        Ok(())
    })?;
    Ok(object)
}

fn inflate_initialize(env: Env, object: Value, args: CallArgs) -> RubyResult<Value> {
    let window_bits = int_argument(env, args.get(0))?;
    begin(env, object, true)?;
    with_stream(env, object, |stream| check(stream.z.inflate_init(window_bits)))?;
    Ok(object)
}

fn run_inflate(stream: &mut Stream, input: &[u8]) -> Result<(), Fail> {
    let mut buffer = [0u8; BUFFER_SIZE];
    let mut rest = input;
    while !rest.is_empty() {
        let (chunk, after) = rest.split_at(rest.len().min(MAX_CHUNK));
        rest = after;
        let mut pending = chunk;
        let mut status;
        loop {
            let step = stream.z.inflate(pending, &mut buffer, Z_NO_FLUSH);
            status = step.status;
            match status {
                Z_DATA_ERROR | Z_MEM_ERROR | Z_NEED_DICT => {
                    stream.z.end(true);
                    return Err(Fail::Status(status));
                }
                Z_STREAM_ERROR => return Err(Fail::NotReady),
                _ => {}
            }
            push_output(stream, buffer.get(..step.produced).unwrap_or(&[]))?;
            pending = pending.get(step.consumed..).unwrap_or(&[]);
            if step.produced < BUFFER_SIZE {
                break;
            }
        }
        if status == Z_STREAM_END {
            break;
        }
    }
    Ok(())
}

fn inflate_append(env: Env, object: Value, args: CallArgs) -> RubyResult<Value> {
    if args.get(0).is_nil() && args.get(1).is_truthy() {
        return with_stream(env, object, |stream| {
            stream.z.end(true);
            stream.input_ended = true;
            Ok(Value::NIL)
        });
    }
    let input = string_argument(env, args.get(0))?;
    let take = !args.get(1).is_truthy();
    with_string_copy(input, |bytes| {
        with_stream(env, object, |stream| {
            if stream.input_ended {
                push_output(stream, bytes)?;
            } else {
                run_inflate(stream, bytes)?;
            }
            if take {
                output(stream, false)
            } else {
                Ok(Value::NIL)
            }
        })
    })
}

fn stream_output(env: Env, object: Value, args: CallArgs) -> RubyResult<Value> {
    let all = args.get(0).is_truthy();
    with_stream(env, object, |stream| output(stream, all))
}

fn stream_close(env: Env, object: Value, _: CallArgs) -> RubyResult<Value> {
    with_stream(env, object, |stream| {
        stream.z.end(stream.inflater);
        stream.closed = true;
        Ok(())
    })?;
    Ok(object)
}

fn stream_closed(env: Env, object: Value, _: CallArgs) -> RubyResult<Value> {
    if native_data(object).is_null() {
        return Ok(Value::from_bool(false));
    }
    with_stream(env, object, |stream| Ok(Value::from_bool(stream.closed)))
}

// [adler, avail_in, avail_out, data_type] selected by the first argument.
fn stream_field(env: Env, object: Value, args: CallArgs) -> RubyResult<Value> {
    let field = args.get(0).as_fixnum();
    with_stream(env, object, |stream| {
        let value = match field {
            Some(0) => stream.z.adler as i64,
            Some(1) => stream.z.avail_in as i64,
            Some(2) => stream.z.avail_out as i64,
            _ => stream.z.data_type as i64,
        };
        Ok(Value::from_fixnum(value))
    })
}

fn adler32(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let checksum = if args.get(1).is_nil() { 1 } else { integer_argument(env, args.get(1))? } as c_ulong;
    let result = if args.get(0).is_nil() {
        sys::adler32(checksum, &[])
    } else {
        with_string_bytes(string_argument(env, args.get(0))?, |bytes| sys::adler32(checksum, bytes))
    };
    Ok(Value::from_fixnum(result as i64))
}

fn crc32(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let mut crc = if args.get(1).is_nil() { 0 } else { integer_argument(env, args.get(1))? as c_ulong };
    if !args.get(0).is_nil() {
        crc = with_string_bytes(string_argument(env, args.get(0))?, |bytes| sys::crc32(crc, bytes));
    }
    Ok(Value::from_fixnum(crc as i64))
}

fn crc_table(_: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    let mut values = [Value::NIL; 256];
    for (slot, &entry) in values.iter_mut().zip(sys::crc_table()) {
        *slot = box_integer_magnitude(entry as u64, false)?;
    }
    new_array(&values)
}

fn version(_: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    binary_string(sys::version().to_bytes())
}

fn make_native(env: Env, klass: Value, _: CallArgs) -> RubyResult<Value> {
    native_data_class(env, klass)
}

natalie_runtime::rust_call!(nat_zlib_native_class, make_native);
natalie_runtime::rust_call!(nat_zlib_deflate_initialize, deflate_initialize);
natalie_runtime::rust_call!(nat_zlib_deflate, deflate_append);
natalie_runtime::rust_call!(nat_zlib_deflate_finish, deflate_finish);
natalie_runtime::rust_call!(nat_zlib_deflate_set_dictionary, deflate_set_dictionary);
natalie_runtime::rust_call!(nat_zlib_deflate_reset_params, deflate_reset_params);
natalie_runtime::rust_call!(nat_zlib_inflate_initialize, inflate_initialize);
natalie_runtime::rust_call!(nat_zlib_inflate, inflate_append);
natalie_runtime::rust_call!(nat_zlib_output, stream_output);
natalie_runtime::rust_call!(nat_zlib_close, stream_close);
natalie_runtime::rust_call!(nat_zlib_closed, stream_closed);
natalie_runtime::rust_call!(nat_zlib_stream_field, stream_field);
natalie_runtime::rust_call!(nat_zlib_adler32, adler32);
natalie_runtime::rust_call!(nat_zlib_crc32, crc32);
natalie_runtime::rust_call!(nat_zlib_crc_table, crc_table);
natalie_runtime::rust_call!(nat_zlib_version, version);
