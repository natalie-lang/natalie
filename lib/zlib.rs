#![no_std]

// Each Zlib::ZStream instance is a native data object holding a `Stream`.
// Output accumulates in the stream's own buffer and is copied into a new
// String when Ruby asks for it, so the stream holds no Ruby values.

use core::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use natalie_runtime::ext::{
    binary_string, box_integer_magnitude, integer_argument, native_data, native_data_class, new_array, raise_errno,
    send_with_arguments, set_native_data, string_argument, string_bytes, string_from_c_str, top_level_constant, CallArgs,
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

extern "C" {
    fn zlibVersion() -> *const c_char;
    fn strlen(text: *const c_char) -> usize;
    fn deflateInit2_(
        stream: *mut ZStreamC, level: c_int, method: c_int, window_bits: c_int, mem_level: c_int, strategy: c_int,
        version: *const c_char, stream_size: c_int,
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
    fn realloc(pointer: *mut c_void, size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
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
const Z_DEFLATED: c_int = 8;
const BUFFER_SIZE: usize = 16384;
const MAX_CHUNK: usize = 1 << 30;

struct Stream {
    z: ZStreamC,
    inflater: bool,
    closed: bool,
    input_ended: bool,
    output: *mut u8,
    length: usize,
    capacity: usize,
}

unsafe extern "C" fn release_stream(pointer: *mut c_void) {
    let stream = pointer.cast::<Stream>();
    unsafe {
        if (*stream).inflater {
            inflateEnd(&mut (*stream).z);
        } else {
            deflateEnd(&mut (*stream).z);
        }
        free((*stream).output.cast());
        free(pointer);
    }
}

fn zlib_error<T>(env: *mut c_void, reason: Value, ne: *mut c_void) -> RubyResult<T> {
    let zlib = top_level_constant(env, c"Zlib", ne)?;
    send_with_arguments(env, zlib, c"_error", &[reason], ne)?;
    natalie_runtime::ext::integer_error(env, c"RuntimeError", c"Zlib._error returned", ne)
}

fn status_error<T>(env: *mut c_void, status: c_int, ne: *mut c_void) -> RubyResult<T> {
    if status == Z_ERRNO {
        return raise_errno(env, ne);
    }
    zlib_error(env, Value::from_fixnum(status as i64), ne)
}

fn not_ready<T>(env: *mut c_void, ne: *mut c_void) -> RubyResult<T> {
    let message = string_from_c_str(c"stream is not ready".as_ptr(), ne)?;
    zlib_error(env, message, ne)
}

fn stream<'a>(env: *mut c_void, object: Value, ne: *mut c_void) -> RubyResult<&'a mut Stream> {
    let pointer = native_data(object).cast::<Stream>();
    if pointer.is_null() {
        return not_ready(env, ne);
    }
    Ok(unsafe { &mut *pointer })
}

fn int_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<c_int> {
    Ok(integer_argument(env, value, ne)? as c_int)
}

fn append(stream: &mut Stream, bytes: *const u8, count: usize) -> bool {
    if count == 0 {
        return true;
    }
    let needed = stream.length.wrapping_add(count);
    if needed > stream.capacity {
        let mut capacity = if stream.capacity == 0 { BUFFER_SIZE } else { stream.capacity };
        while capacity < needed {
            capacity = capacity.wrapping_mul(2);
        }
        let grown = unsafe { realloc(stream.output.cast(), capacity) }.cast::<u8>();
        if grown.is_null() {
            return false;
        }
        stream.output = grown;
        stream.capacity = capacity;
    }
    unsafe { memcpy(stream.output.add(stream.length).cast(), bytes.cast(), count) };
    stream.length = needed;
    true
}

fn output(stream: &Stream, ne: *mut c_void) -> RubyResult<Value> {
    binary_string(stream.output, stream.length, ne)
}

fn begin(env: *mut c_void, object: Value, inflater: bool, ne: *mut c_void) -> RubyResult<*mut Stream> {
    let pointer = unsafe { calloc(1, core::mem::size_of::<Stream>()) }.cast::<Stream>();
    if pointer.is_null() {
        return status_error(env, Z_MEM_ERROR, ne);
    }
    unsafe { (*pointer).inflater = inflater };
    let previous = native_data(object);
    if !set_native_data(object, pointer.cast(), Some(release_stream)) {
        unsafe { free(pointer.cast()) };
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"not a Zlib::ZStream", ne);
    }
    if !previous.is_null() {
        unsafe { release_stream(previous) };
    }
    Ok(pointer)
}

fn deflate_initialize(env: *mut c_void, object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let level = int_argument(env, args.get(0), ne)?;
    let window_bits = int_argument(env, args.get(1), ne)?;
    let mem_level = int_argument(env, args.get(2), ne)?;
    let strategy = int_argument(env, args.get(3), ne)?;
    let stream = begin(env, object, false, ne)?;
    let size = core::mem::size_of::<ZStreamC>() as c_int;
    let status = unsafe {
        deflateInit2_(&mut (*stream).z, level, Z_DEFLATED, window_bits, mem_level, strategy, zlibVersion(), size)
    };
    if status != Z_OK {
        return status_error(env, status, ne);
    }
    Ok(object)
}

fn run_deflate(env: *mut c_void, stream: &mut Stream, bytes: *const u8, length: usize, flush: c_int, ne: *mut c_void) -> RubyResult<()> {
    let mut buffer = [0u8; BUFFER_SIZE];
    let mut offset = 0;
    loop {
        let chunk = core::cmp::min(length.wrapping_sub(offset), MAX_CHUNK);
        stream.z.next_in = unsafe { bytes.add(offset) };
        stream.z.avail_in = chunk as c_uint;
        offset = offset.wrapping_add(chunk);
        loop {
            stream.z.next_out = buffer.as_mut_ptr();
            stream.z.avail_out = BUFFER_SIZE as c_uint;
            if unsafe { deflate(&mut stream.z, flush) } == Z_STREAM_ERROR {
                return not_ready(env, ne);
            }
            let produced = BUFFER_SIZE.wrapping_sub(stream.z.avail_out as usize);
            if !append(stream, buffer.as_ptr(), produced) {
                return status_error(env, Z_MEM_ERROR, ne);
            }
            if stream.z.avail_out != 0 {
                break;
            }
        }
        if offset >= length {
            return Ok(());
        }
    }
}

fn deflate_append(env: *mut c_void, object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let input = string_argument(env, args.get(0), ne)?;
    let flush = if args.get(1).is_nil() { Z_NO_FLUSH } else { int_argument(env, args.get(1), ne)? };
    let stream = stream(env, object, ne)?;
    let (bytes, length) = string_bytes(input);
    run_deflate(env, stream, bytes, length, flush, ne)?;
    output(stream, ne)
}

fn deflate_finish(env: *mut c_void, object: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let stream = stream(env, object, ne)?;
    run_deflate(env, stream, b"".as_ptr(), 0, Z_FINISH, ne)?;
    output(stream, ne)
}

fn deflate_set_dictionary(env: *mut c_void, object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let dictionary = string_argument(env, args.get(0), ne)?;
    let stream = stream(env, object, ne)?;
    let (bytes, length) = string_bytes(dictionary);
    let status = unsafe { deflateSetDictionary(&mut stream.z, bytes, length as c_uint) };
    if status != Z_OK {
        return status_error(env, status, ne);
    }
    Ok(object)
}

// Resets the stream with new parameters and drops its output, for
// Deflate#params to replay what it had compressed so far.
fn deflate_reset_params(env: *mut c_void, object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let level = int_argument(env, args.get(0), ne)?;
    let strategy = int_argument(env, args.get(1), ne)?;
    let stream = stream(env, object, ne)?;
    let status = unsafe { deflateReset(&mut stream.z) };
    if status != Z_OK {
        return status_error(env, status, ne);
    }
    let status = unsafe { deflateParams(&mut stream.z, level, strategy) };
    if status != Z_OK {
        return status_error(env, status, ne);
    }
    stream.length = 0;
    Ok(object)
}

fn inflate_initialize(env: *mut c_void, object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let window_bits = int_argument(env, args.get(0), ne)?;
    let stream = begin(env, object, true, ne)?;
    let size = core::mem::size_of::<ZStreamC>() as c_int;
    let status = unsafe { inflateInit2_(&mut (*stream).z, window_bits, zlibVersion(), size) };
    if status != Z_OK {
        return status_error(env, status, ne);
    }
    Ok(object)
}

fn run_inflate(env: *mut c_void, stream: &mut Stream, bytes: *const u8, length: usize, ne: *mut c_void) -> RubyResult<()> {
    let mut buffer = [0u8; BUFFER_SIZE];
    let mut offset = 0;
    while offset < length {
        let chunk = core::cmp::min(length.wrapping_sub(offset), MAX_CHUNK);
        stream.z.next_in = unsafe { bytes.add(offset) };
        stream.z.avail_in = chunk as c_uint;
        offset = offset.wrapping_add(chunk);
        let mut status;
        loop {
            stream.z.next_out = buffer.as_mut_ptr();
            stream.z.avail_out = BUFFER_SIZE as c_uint;
            status = unsafe { inflate(&mut stream.z, Z_NO_FLUSH) };
            match status {
                Z_DATA_ERROR | Z_MEM_ERROR | Z_NEED_DICT => {
                    unsafe { inflateEnd(&mut stream.z) };
                    return status_error(env, status, ne);
                }
                Z_STREAM_ERROR => return not_ready(env, ne),
                _ => {}
            }
            let produced = BUFFER_SIZE.wrapping_sub(stream.z.avail_out as usize);
            if !append(stream, buffer.as_ptr(), produced) {
                return status_error(env, Z_MEM_ERROR, ne);
            }
            if stream.z.avail_out != 0 {
                break;
            }
        }
        if status == Z_STREAM_END {
            break;
        }
    }
    Ok(())
}

fn inflate_append(env: *mut c_void, object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let stream = stream(env, object, ne)?;
    if args.get(0).is_nil() && args.get(1).is_truthy() {
        unsafe { inflateEnd(&mut stream.z) };
        stream.input_ended = true;
        return output(stream, ne);
    }
    let input = string_argument(env, args.get(0), ne)?;
    let (bytes, length) = string_bytes(input);
    if stream.input_ended {
        if !append(stream, bytes, length) {
            return status_error(env, Z_MEM_ERROR, ne);
        }
    } else {
        run_inflate(env, stream, bytes, length, ne)?;
    }
    output(stream, ne)
}

fn stream_output(env: *mut c_void, object: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    output(stream(env, object, ne)?, ne)
}

fn stream_close(env: *mut c_void, object: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let stream = stream(env, object, ne)?;
    unsafe {
        if stream.inflater {
            inflateEnd(&mut stream.z);
        } else {
            deflateEnd(&mut stream.z);
        }
    }
    stream.closed = true;
    Ok(object)
}

fn stream_closed(_: *mut c_void, object: Value, _: CallArgs, _: *mut c_void) -> RubyResult<Value> {
    let pointer = native_data(object).cast::<Stream>();
    Ok(Value::from_bool(!pointer.is_null() && unsafe { (*pointer).closed }))
}

// [adler, avail_in, avail_out, data_type] selected by the first argument.
fn stream_field(env: *mut c_void, object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let stream = stream(env, object, ne)?;
    let value = match args.get(0).as_fixnum() {
        Some(0) => stream.z.adler as i64,
        Some(1) => stream.z.avail_in as i64,
        Some(2) => stream.z.avail_out as i64,
        _ => stream.z.data_type as i64,
    };
    Ok(Value::from_fixnum(value))
}

fn adler32(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (bytes, length) = if args.get(0).is_nil() { (b"".as_ptr(), 0) } else { string_bytes(string_argument(env, args.get(0), ne)?) };
    let checksum = if args.get(1).is_nil() { 1 } else { integer_argument(env, args.get(1), ne)? };
    let result = unsafe { adler32_z(checksum as c_ulong, bytes, length) };
    Ok(Value::from_fixnum(result as i64))
}

fn crc32(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let mut crc = if args.get(1).is_nil() { 0 } else { integer_argument(env, args.get(1), ne)? as c_ulong };
    if !args.get(0).is_nil() {
        let (bytes, length) = string_bytes(string_argument(env, args.get(0), ne)?);
        crc = unsafe { crc32_z(crc, bytes, length) };
    }
    Ok(Value::from_fixnum(crc as i64))
}

fn crc_table(_: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let table = unsafe { get_crc_table() };
    let mut values = [Value::NIL; 256];
    let mut entry = table;
    for slot in values.iter_mut() {
        *slot = box_integer_magnitude(unsafe { *entry } as u64, false, ne)?;
        entry = entry.wrapping_add(1);
    }
    new_array(&values, ne)
}

fn version(_: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let text = unsafe { zlibVersion() };
    binary_string(text.cast(), unsafe { strlen(text) }, ne)
}

fn make_native(env: *mut c_void, klass: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    native_data_class(env, klass, ne)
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
