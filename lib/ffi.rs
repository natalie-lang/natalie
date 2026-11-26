#![no_std]

// libffi and dlopen bindings for lib/ffi.rb. FFI::DynamicLibrary,
// FFI::Function, and FFI::Pointer are native data objects holding a dlopen
// handle, a prepared call, and an address. lib/ffi.rb resolves FFI types to
// the codes below and converts arguments and results to plain values.

use core::ffi::{c_char, c_int, c_void};
use natalie_runtime::ext::{
    array_get, array_length, binary_string, float_value, integer_argument, integer_magnitude, native_data, native_data_class, new_float, set_native_data,
    string_argument, string_bytes, string_from_c_str, CallArgs, RubyResult, Value,
};

extern "C" {
    fn nat_ffi_prepare(count: usize, codes: *const c_int, return_code: c_int, status: *mut c_int) -> *mut c_void;
    fn nat_ffi_call(prepared: *mut c_void, function: *mut c_void, result: *mut c_void, values: *mut *mut c_void);
    fn nat_ffi_release(prepared: *mut c_void);
    fn nat_ffi_libc_name() -> *const c_char;
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
    fn strlen(text: *const c_char) -> usize;
}

const RTLD_LAZY: c_int = 1;
const TYPE_VOID: i64 = 0;
const TYPE_BOOL: i64 = 1;
const TYPE_CHAR: i64 = 2;
const TYPE_DOUBLE: i64 = 3;
const TYPE_POINTER: i64 = 8;
const TYPE_SIZE_T: i64 = 9;
const TYPE_INT64: i64 = 10;
const TYPE_STRING: i64 = 11;

struct Function {
    prepared: *mut c_void,
    address: *mut c_void,
    codes: *mut c_int,
    count: usize,
    return_code: i64,
}

struct Pointer {
    address: usize,
    autorelease: bool,
}

unsafe extern "C" fn close_library(handle: *mut c_void) {
    unsafe { dlclose(handle) };
}

unsafe extern "C" fn release_function(pointer: *mut c_void) {
    let function = pointer.cast::<Function>();
    unsafe {
        nat_ffi_release((*function).prepared);
        free((*function).codes.cast());
        free(pointer);
    }
}

unsafe extern "C" fn release_pointer(pointer: *mut c_void) {
    let data = pointer.cast::<Pointer>();
    unsafe {
        if (*data).autorelease && (*data).address != 0 {
            free((*data).address as *mut c_void);
        }
        free(pointer);
    }
}

fn no_memory<T>(env: *mut c_void, ne: *mut c_void) -> RubyResult<T> {
    natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory", ne)
}

// A NUL-terminated malloc'd copy of a String.
struct CText(*mut c_char);

impl CText {
    fn new(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Self> {
        let (bytes, length) = string_bytes(string_argument(env, value, ne)?);
        let copy = unsafe { malloc(length.wrapping_add(1)) }.cast::<u8>();
        if copy.is_null() {
            return no_memory(env, ne);
        }
        unsafe {
            memcpy(copy.cast(), bytes.cast(), length);
            *copy.add(length) = 0;
        }
        Ok(CText(copy.cast()))
    }
}

impl Drop for CText {
    fn drop(&mut self) {
        unsafe { free(self.0.cast()) };
    }
}

fn native_class(env: *mut c_void, klass: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    native_data_class(env, klass, ne)
}

fn libc_name(_: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    string_from_c_str(unsafe { nat_ffi_libc_name() }, ne)
}

// [library, name] opens the library into a DynamicLibrary => true, or
// dlerror's message when it can't be opened.
fn library_open(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let library = args.get(0);
    let name = CText::new(env, args.get(1), ne)?;
    let handle = unsafe { dlopen(name.0, RTLD_LAZY) };
    if handle.is_null() {
        let error = unsafe { dlerror() };
        return if error.is_null() { string_from_c_str(c"unknown error".as_ptr(), ne) } else { string_from_c_str(error, ne) };
    }
    if !set_native_data(library, handle, Some(close_library)) {
        unsafe { dlclose(handle) };
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"not an FFI::DynamicLibrary", ne);
    }
    Ok(Value::from_bool(true))
}

// [function, library, name, argument codes, return code] prepares a
// Function => 0, 1 when the symbol isn't found (2 with no dlerror message),
// or libffi's negated status when the call can't be prepared.
fn function_attach(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let function = args.get(0);
    let handle = native_data(args.get(1));
    let name = CText::new(env, args.get(2), ne)?;
    let types = args.get(3);
    let count = array_length(types).unwrap_or(0);
    let return_code = integer_argument(env, args.get(4), ne)?;
    unsafe { dlerror() };
    let address = unsafe { dlsym(handle, name.0) };
    let error = unsafe { dlerror() };
    if !error.is_null() || address.is_null() {
        return Ok(Value::from_fixnum(if error.is_null() { 2 } else { 1 }));
    }
    let codes = unsafe { calloc(core::cmp::max(count, 1), core::mem::size_of::<c_int>()) }.cast::<c_int>();
    if codes.is_null() {
        return no_memory(env, ne);
    }
    let mut index: usize = 0;
    while index < count {
        let code = match integer_argument(env, array_get(types, index).unwrap_or(Value::NIL), ne) {
            Ok(code) => code,
            Err(error) => {
                unsafe { free(codes.cast()) };
                return Err(error);
            }
        };
        unsafe { *codes.add(index) = code as c_int };
        index = index.wrapping_add(1);
    }
    let mut status = 0;
    let prepared = unsafe { nat_ffi_prepare(count, codes, return_code as c_int, &mut status) };
    if prepared.is_null() {
        unsafe { free(codes.cast()) };
        return Ok(Value::from_fixnum((status as i64).wrapping_neg()));
    }
    let data = unsafe { malloc(core::mem::size_of::<Function>()) }.cast::<Function>();
    if data.is_null() {
        unsafe {
            nat_ffi_release(prepared);
            free(codes.cast());
        }
        return no_memory(env, ne);
    }
    unsafe { data.write(Function { prepared, address, codes, count, return_code }) };
    if !set_native_data(function, data.cast(), Some(release_function)) {
        unsafe { release_function(data.cast()) };
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"not an FFI::Function", ne);
    }
    Ok(Value::from_fixnum(0))
}

// Fills one argument slot. Integers and addresses are stored in the low
// bytes of a u64, which is where libffi reads narrower types on
// little-endian machines.
fn argument_slot(env: *mut c_void, code: i64, value: Value, strings: &mut Strings, ne: *mut c_void) -> RubyResult<u64> {
    Ok(match code {
        TYPE_BOOL => value.is_truthy() as u64,
        TYPE_CHAR => {
            let number = integer_argument(env, value, ne)?;
            if (0..=255).contains(&number) { number as u64 } else { 0 }
        }
        TYPE_SIZE_T | TYPE_INT64 => {
            let (magnitude, negative) = integer_magnitude(env, value, ne)?;
            if negative { 0 } else { magnitude }
        }
        TYPE_DOUBLE => match float_value(value) {
            Some(number) => number.to_bits(),
            None => return natalie_runtime::ext::implicit_conversion_error(env, value, c"Float", ne).map(|_| 0),
        },
        TYPE_STRING => {
            let string = string_argument(env, value, ne)?;
            let (bytes, length) = string_bytes(string);
            let mut index: usize = 0;
            while index < length {
                if unsafe { *bytes.add(index) } == 0 {
                    return natalie_runtime::ext::integer_error(env, c"ArgumentError", c"string contains null byte", ne);
                }
                index = index.wrapping_add(1);
            }
            strings.push(CText::new(env, string, ne)?) as u64
        }
        TYPE_POINTER => {
            if value.is_nil() {
                0
            } else if let Some(address) = value.as_fixnum() {
                address as u64
            } else {
                string_bytes(string_argument(env, value, ne)?).0 as u64
            }
        }
        _ => {
            let (magnitude, negative) = integer_magnitude(env, value, ne)?;
            if negative { magnitude.wrapping_neg() } else { magnitude }
        }
    })
}

// The NUL-terminated copies of string arguments, kept until the call
// returns.
struct Strings {
    texts: *mut *mut c_char,
    count: usize,
}

impl Strings {
    fn push(&mut self, text: CText) -> *mut c_char {
        let pointer = text.0;
        core::mem::forget(text);
        unsafe { *self.texts.add(self.count) = pointer };
        self.count = self.count.wrapping_add(1);
        pointer
    }
}

impl Drop for Strings {
    fn drop(&mut self) {
        let mut index: usize = 0;
        while index < self.count {
            unsafe { free((*self.texts.add(index)).cast()) };
            index = index.wrapping_add(1);
        }
        unsafe { free(self.texts.cast()) };
    }
}

// [function, arguments] calls a Function. A pointer result is its
// address; a string result is
// a new String, or nil for a null pointer.
fn function_call(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let data = native_data(args.get(0)).cast::<Function>();
    if data.is_null() {
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"uninitialized FFI::Function", ne);
    }
    let function = unsafe { &*data };
    let values = args.get(1);
    let count = function.count;
    let slots = unsafe { calloc(core::cmp::max(count, 1), 8) }.cast::<u64>();
    let pointers = unsafe { calloc(core::cmp::max(count, 1), core::mem::size_of::<*mut c_void>()) }.cast::<*mut c_void>();
    let texts = unsafe { calloc(core::cmp::max(count, 1), core::mem::size_of::<*mut c_char>()) }.cast::<*mut c_char>();
    if slots.is_null() || pointers.is_null() || texts.is_null() {
        unsafe {
            free(slots.cast());
            free(pointers.cast());
            free(texts.cast());
        }
        return no_memory(env, ne);
    }
    let mut strings = Strings { texts, count: 0 };
    let mut index: usize = 0;
    let mut failure = None;
    while index < count {
        let code = unsafe { *function.codes.add(index) } as i64;
        let value = array_get(values, index).unwrap_or(Value::NIL);
        match argument_slot(env, code, value, &mut strings, ne) {
            Ok(slot) => unsafe {
                *slots.add(index) = slot;
                *pointers.add(index) = slots.add(index).cast();
            },
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
        index = index.wrapping_add(1);
    }
    let mut result: u64 = 0;
    if failure.is_none() {
        unsafe { nat_ffi_call(function.prepared, function.address, (&mut result as *mut u64).cast(), pointers) };
    }
    drop(strings);
    unsafe {
        free(slots.cast());
        free(pointers.cast());
    }
    if let Some(error) = failure {
        return Err(error);
    }
    match function.return_code {
        TYPE_VOID => Ok(Value::NIL),
        TYPE_BOOL => Ok(Value::from_bool(result != 0)),
        TYPE_STRING => {
            let text = result as usize as *const c_char;
            if text.is_null() { Ok(Value::NIL) } else { string_from_c_str(text, ne) }
        }
        TYPE_DOUBLE => new_float(f64::from_bits(result), ne),
        TYPE_POINTER | TYPE_SIZE_T | 7 | 6 => natalie_runtime::ext::box_integer_magnitude(result, false, ne),
        TYPE_INT64 => {
            let signed = result as i64;
            natalie_runtime::ext::box_integer_magnitude(signed.unsigned_abs(), signed < 0, ne)
        }
        4 | 12 => Ok(Value::from_fixnum(result as u32 as i32 as i64)),
        _ => Ok(Value::from_fixnum(result as u32 as i64)),
    }
}

fn pointer_data<'a>(env: *mut c_void, pointer: Value, ne: *mut c_void) -> RubyResult<&'a mut Pointer> {
    let data = native_data(pointer).cast::<Pointer>();
    if data.is_null() {
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"uninitialized FFI::Pointer", ne);
    }
    Ok(unsafe { &mut *data })
}

fn pointer_initialize(env: *mut c_void, pointer: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let address = integer_argument(env, args.get(0), ne)? as usize;
    let data = unsafe { malloc(core::mem::size_of::<Pointer>()) }.cast::<Pointer>();
    if data.is_null() {
        return no_memory(env, ne);
    }
    unsafe { data.write(Pointer { address, autorelease: false }) };
    let previous = native_data(pointer);
    if !set_native_data(pointer, data.cast(), Some(release_pointer)) {
        unsafe { free(data.cast()) };
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"not an FFI::Pointer", ne);
    }
    if !previous.is_null() {
        unsafe { release_pointer(previous) };
    }
    Ok(Value::NIL)
}

fn pointer_address(env: *mut c_void, pointer: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_fixnum(pointer_data(env, pointer, ne)?.address as i64))
}

fn pointer_autorelease(env: *mut c_void, pointer: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_bool(pointer_data(env, pointer, ne)?.autorelease))
}

fn pointer_set_autorelease(env: *mut c_void, pointer: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let enabled = args.get(0).is_truthy();
    pointer_data(env, pointer, ne)?.autorelease = enabled;
    Ok(Value::from_bool(enabled))
}

fn pointer_free(env: *mut c_void, pointer: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let data = pointer_data(env, pointer, ne)?;
    let address = data.address;
    data.address = 0;
    unsafe { free(address as *mut c_void) };
    Ok(Value::NIL)
}

// [length or nil] => the bytes at the address, up to the first NUL when no
// length is given.
fn pointer_read_string(env: *mut c_void, pointer: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let address = pointer_data(env, pointer, ne)?.address as *const u8;
    let length = if args.get(0).is_nil() {
        unsafe { strlen(address.cast()) }
    } else {
        let length = integer_argument(env, args.get(0), ne)?;
        if length < 0 {
            return natalie_runtime::ext::integer_error(env, c"ArgumentError", c"length out of range", ne);
        }
        length as usize
    };
    binary_string(address, length, ne)
}

// [string, length]
fn pointer_write_string(env: *mut c_void, pointer: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let address = pointer_data(env, pointer, ne)?.address;
    let (bytes, size) = string_bytes(args.get(0));
    let length = if args.get(1).is_nil() { size } else { integer_argument(env, args.get(1), ne)?.max(0) as usize };
    if length > size {
        return natalie_runtime::ext::integer_error(env, c"RangeError", c"index+length is greater than size of string", ne);
    }
    unsafe { memcpy(address as *mut c_void, bytes.cast(), length) };
    Ok(pointer)
}

fn pointer_put_int8(env: *mut c_void, pointer: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let address = pointer_data(env, pointer, ne)?.address;
    let offset = integer_argument(env, args.get(0), ne)? as usize;
    let value = integer_argument(env, args.get(1), ne)? as i8;
    unsafe { *(address.wrapping_add(offset) as *mut i8) = value };
    Ok(pointer)
}

fn pointer_to_obj(env: *mut c_void, pointer: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let address = pointer_data(env, pointer, ne)?.address as *const u64;
    Ok(Value::from_bits(unsafe { *address }))
}

// [size, clear] => the address of newly allocated memory.
fn allocate(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let size = integer_argument(env, args.get(0), ne)?.max(0) as usize;
    let address = if args.get(1).is_truthy() { unsafe { calloc(1, core::cmp::max(size, 1)) } } else { unsafe { malloc(core::cmp::max(size, 1)) } };
    if address.is_null() {
        return no_memory(env, ne);
    }
    Ok(Value::from_fixnum(address as i64))
}

fn object_address(_: *mut c_void, object: Value, _: CallArgs, _: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_fixnum(object.to_bits() as i64))
}

natalie_runtime::rust_call!(nat_rust_ffi_native_class, native_class);
natalie_runtime::rust_call!(nat_rust_ffi_libc_name, libc_name);
natalie_runtime::rust_call!(nat_rust_ffi_library_open, library_open);
natalie_runtime::rust_call!(nat_rust_ffi_function_attach, function_attach);
natalie_runtime::rust_call!(nat_rust_ffi_function_call, function_call);
natalie_runtime::rust_call!(nat_rust_ffi_pointer_initialize, pointer_initialize);
natalie_runtime::rust_call!(nat_rust_ffi_pointer_address, pointer_address);
natalie_runtime::rust_call!(nat_rust_ffi_pointer_autorelease, pointer_autorelease);
natalie_runtime::rust_call!(nat_rust_ffi_pointer_set_autorelease, pointer_set_autorelease);
natalie_runtime::rust_call!(nat_rust_ffi_pointer_free, pointer_free);
natalie_runtime::rust_call!(nat_rust_ffi_pointer_read_string, pointer_read_string);
natalie_runtime::rust_call!(nat_rust_ffi_pointer_write_string, pointer_write_string);
natalie_runtime::rust_call!(nat_rust_ffi_pointer_put_int8, pointer_put_int8);
natalie_runtime::rust_call!(nat_rust_ffi_pointer_to_obj, pointer_to_obj);
natalie_runtime::rust_call!(nat_rust_ffi_allocate, allocate);
natalie_runtime::rust_call!(nat_rust_ffi_object_address, object_address);
