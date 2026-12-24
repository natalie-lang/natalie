#![no_std]

// libffi and dlopen bindings for lib/ffi.rb. FFI::DynamicLibrary,
// FFI::Function, and FFI::Pointer are native data objects holding a dlopen
// handle, a prepared call, and an address. lib/ffi.rb resolves FFI types to
// the codes below and converts arguments and results to plain values.

use core::ffi::{c_int, c_void};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use natalie_runtime::ext::{
    array_get, array_length, binary_string, float_value, integer_argument, integer_magnitude, native_data, native_data_class, new_float,
    string_argument, string_from_c_str, utf8_string, with_string_bytes, CallArgs, Env, RubyResult, Value,
};

// The libffi, dl, and libc calls that don't depend on Ruby code's
// addresses, wrapped as owning types and functions over references.
mod sys {
    use core::ffi::{c_char, c_int, c_void, CStr};
    use core::ptr::NonNull;
    use natalie_runtime::ext::{native_data, set_native_data, Value};

    extern "C" {
        fn nat_ffi_prepare(count: usize, codes: *const c_int, return_code: c_int, status: *mut c_int) -> *mut c_void;
        pub(super) fn nat_ffi_call(prepared: *mut c_void, function: *mut c_void, result: *mut c_void, values: *mut *mut c_void);
        fn nat_ffi_release(prepared: *mut c_void);
        fn nat_ffi_libc_name() -> *const c_char;
        fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
        fn dlclose(handle: *mut c_void) -> c_int;
        pub(super) fn malloc(size: usize) -> *mut c_void;
        fn calloc(count: usize, size: usize) -> *mut c_void;
        pub(super) fn free(pointer: *mut c_void);
    }

    const RTLD_LAZY: c_int = 1;

    pub(super) struct NoMemory;

    // A NUL-terminated copy of some bytes on the C heap.
    #[repr(transparent)]
    pub(super) struct CText(NonNull<c_char>);

    impl CText {
        pub(super) fn new(bytes: &[u8]) -> Result<Self, NoMemory> {
            // SAFETY: malloc has no preconditions.
            let copy = unsafe { malloc(bytes.len().wrapping_add(1)) }.cast::<u8>();
            let Some(copy) = NonNull::new(copy) else {
                return Err(NoMemory);
            };
            // SAFETY: `copy` has room for the bytes and a NUL.
            unsafe {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), copy.as_ptr(), bytes.len());
                copy.as_ptr().add(bytes.len()).write(0);
            }
            Ok(CText(copy.cast()))
        }

        pub(super) fn as_c_str(&self) -> &CStr {
            // SAFETY: `new` ended the copy with a NUL.
            unsafe { CStr::from_ptr(self.0.as_ptr()) }
        }
    }

    impl Drop for CText {
        fn drop(&mut self) {
            // SAFETY: `self.0` is this copy's own allocation.
            unsafe { free(self.0.as_ptr().cast()) };
        }
    }

    /// Types whose all-zero bytes are a valid value.
    ///
    /// # Safety
    ///
    /// Zeroed memory must be a valid `Self`.
    pub(super) unsafe trait Zeroable {}

    // SAFETY: zero is a valid integer or null pointer.
    unsafe impl Zeroable for u64 {}
    // SAFETY: as above.
    unsafe impl Zeroable for c_int {}
    // SAFETY: as above.
    unsafe impl Zeroable for *mut c_void {}
    // SAFETY: CText is a transparent NonNull, so zero is None.
    unsafe impl Zeroable for Option<CText> {}

    // A fixed-length zeroed array on the C heap.
    pub(super) struct CArray<T: Zeroable> {
        items: NonNull<T>,
        length: usize,
    }

    impl<T: Zeroable> CArray<T> {
        pub(super) fn new(length: usize) -> Result<Self, NoMemory> {
            // SAFETY: calloc has no preconditions and checks for overflow.
            let items = unsafe { calloc(length.max(1), core::mem::size_of::<T>()) }.cast::<T>();
            match NonNull::new(items) {
                Some(items) => Ok(CArray { items, length }),
                None => Err(NoMemory),
            }
        }

        pub(super) fn as_slice(&self) -> &[T] {
            // SAFETY: calloc zeroed `length` items, which `T: Zeroable` makes valid.
            unsafe { core::slice::from_raw_parts(self.items.as_ptr(), self.length) }
        }

        pub(super) fn as_mut_slice(&mut self) -> &mut [T] {
            // SAFETY: as in `as_slice`.
            unsafe { core::slice::from_raw_parts_mut(self.items.as_ptr(), self.length) }
        }
    }

    impl<T: Zeroable> Drop for CArray<T> {
        fn drop(&mut self) {
            // SAFETY: the items are valid, dropped once, and then their allocation is freed.
            unsafe {
                core::ptr::drop_in_place(self.as_mut_slice());
                free(self.items.as_ptr().cast());
            }
        }
    }

    pub(super) enum AttachError {
        NoMemory,
        // The object can't hold native data.
        NotNative,
    }

    /// Moves `value` to the C heap as `object`'s native data, dropped with
    /// the object. Any native data it had before must be a T from this
    /// function; it is dropped now.
    pub(super) fn attach_native<T>(object: Value, value: T) -> Result<(), AttachError> {
        // SAFETY: calloc has no preconditions.
        let pointer = unsafe { calloc(1, core::mem::size_of::<T>()) }.cast::<T>();
        if pointer.is_null() {
            return Err(AttachError::NoMemory);
        }
        // SAFETY: `pointer` is a fresh allocation sized and aligned for a T.
        unsafe { pointer.write(value) };
        let previous = native_data(object);
        if !set_native_data(object, pointer.cast(), Some(release_native::<T>)) {
            // SAFETY: `pointer` was never handed out.
            unsafe { release_native::<T>(pointer.cast()) };
            return Err(AttachError::NotNative);
        }
        if !previous.is_null() {
            // SAFETY: per the doc comment, `previous` is a T from this
            // function, and the object no longer refers to it.
            unsafe { release_native::<T>(previous) };
        }
        Ok(())
    }

    /// # Safety
    ///
    /// `pointer` came from `attach_native::<T>` and nothing refers to it
    /// any more.
    unsafe extern "C" fn release_native<T>(pointer: *mut c_void) {
        // SAFETY: per the contract above.
        unsafe {
            core::ptr::drop_in_place(pointer.cast::<T>());
            free(pointer);
        }
    }

    pub(super) fn libc_name() -> &'static CStr {
        // SAFETY: ffi_support.c returns a string literal.
        unsafe { CStr::from_ptr(nat_ffi_libc_name()) }
    }

    /// A copy of the thread's last dl error message, if any.
    fn error() -> Option<Result<CText, NoMemory>> {
        // SAFETY: no preconditions.
        let message = unsafe { dlerror() };
        if message.is_null() {
            return None;
        }
        // SAFETY: dlerror returns a NUL-terminated string valid until the next dl call.
        Some(CText::new(unsafe { CStr::from_ptr(message) }.to_bytes()))
    }

    // An open library, closed when dropped unless handed to an object.
    pub(super) struct Library(NonNull<c_void>);

    impl Library {
        /// Open a library by name, or the current process when no name is given.
        pub(super) fn open(path: Option<&CStr>) -> Result<Self, Option<Result<CText, NoMemory>>> {
            // SAFETY: dlopen accepts a null pointer or a NUL-terminated path.
            let handle = unsafe { dlopen(path.map_or(core::ptr::null(), CStr::as_ptr), RTLD_LAZY) };
            NonNull::new(handle).map(Library).ok_or_else(error)
        }

        /// Hands the library to `object`'s native data, closed with the
        /// object. False when the object can't hold native data.
        pub(super) fn attach(self, object: Value) -> bool {
            if !set_native_data(object, self.0.as_ptr(), Some(close_library)) {
                return false;
            }
            core::mem::forget(self);
            true
        }
    }

    impl Drop for Library {
        fn drop(&mut self) {
            // SAFETY: the handle is open and this Library owns it.
            unsafe { dlclose(self.0.as_ptr()) };
        }
    }

    /// # Safety
    ///
    /// `handle` came from `Library::attach` and is closed once.
    unsafe extern "C" fn close_library(handle: *mut c_void) {
        // SAFETY: per the contract above.
        unsafe { dlclose(handle) };
    }

    pub(super) enum Missing {
        // dlsym reported an error.
        Error,
        // dlsym found a null address without an error.
        Null,
    }

    /// The address of `name` in `handle`, which is null (searching the
    /// default libraries) or the handle of a DynamicLibrary object.
    pub(super) fn symbol(handle: *mut c_void, name: &CStr) -> Result<NonNull<c_void>, Missing> {
        // SAFETY: lib/ffi.rb passes only DynamicLibrary objects, whose
        // native data is null or an open handle, and `name` is NUL-terminated.
        // dlerror is called first to clear any earlier error.
        let (address, error) = unsafe {
            dlerror();
            let address = dlsym(handle, name.as_ptr());
            (address, dlerror())
        };
        match NonNull::new(address) {
            Some(address) if error.is_null() => Ok(address),
            _ if error.is_null() => Err(Missing::Null),
            _ => Err(Missing::Error),
        }
    }

    // A libffi call interface, released when dropped.
    pub(super) struct Prepared(NonNull<c_void>);

    impl Prepared {
        /// The call interface for these argument and return type codes, or
        /// libffi's status.
        pub(super) fn new(codes: &[c_int], return_code: c_int) -> Result<Self, c_int> {
            let mut status = 0;
            // SAFETY: libffi reads `codes.len()` codes and copies what it needs.
            let prepared = unsafe { nat_ffi_prepare(codes.len(), codes.as_ptr(), return_code, &mut status) };
            NonNull::new(prepared).map(Prepared).ok_or(status)
        }

        pub(super) fn as_ptr(&self) -> *mut c_void {
            self.0.as_ptr()
        }
    }

    impl Drop for Prepared {
        fn drop(&mut self) {
            // SAFETY: this Prepared owns the call interface.
            unsafe { nat_ffi_release(self.0.as_ptr()) };
        }
    }

    /// Fresh memory for `size` bytes (at least one), zeroed when `clear`,
    /// or null.
    pub(super) fn allocate(size: usize, clear: bool) -> *mut c_void {
        // SAFETY: malloc and calloc have no preconditions.
        unsafe {
            if clear {
                calloc(1, size.max(1))
            } else {
                malloc(size.max(1))
            }
        }
    }
}

// Raw memory and function calls at addresses Ruby code supplies. FFI
// exists to do this, so these trust their callers.
mod raw {
    use super::sys;
    use core::ffi::{c_char, c_void, CStr};

    /// The bytes at `address`: `length` of them, or up to the first NUL.
    ///
    /// # Safety
    ///
    /// `address` points to that many readable bytes, which stay unchanged
    /// while the slice is used.
    pub(super) unsafe fn bytes<'a>(address: usize, length: Option<usize>) -> &'a [u8] {
        match length {
            // SAFETY: the caller vouches for the NUL-terminated string.
            None => unsafe { CStr::from_ptr(address as *const c_char) }.to_bytes(),
            // SAFETY: the caller vouches for `length` bytes.
            Some(length) => unsafe { natalie_runtime::ext::bytes_at(address as *const u8, length) },
        }
    }

    /// Copies `bytes` to `address`.
    ///
    /// # Safety
    ///
    /// `address` points to `bytes.len()` writable bytes.
    pub(super) unsafe fn write(address: usize, bytes: &[u8]) {
        // SAFETY: the caller vouches for the destination; it may overlap `bytes`.
        unsafe { core::ptr::copy(bytes.as_ptr(), address as *mut u8, bytes.len()) };
    }

    /// # Safety
    ///
    /// `address` points to a writable byte.
    pub(super) unsafe fn write_i8(address: usize, value: i8) {
        // SAFETY: the caller vouches for the byte.
        unsafe { (address as *mut i8).write(value) };
    }

    /// # Safety
    ///
    /// `address` points to 8 readable, aligned bytes.
    pub(super) unsafe fn read_u64(address: usize) -> u64 {
        // SAFETY: the caller vouches for the bytes.
        unsafe { (address as *const u64).read() }
    }

    /// # Safety
    ///
    /// `address` is 0 or memory from malloc that nothing uses afterwards.
    pub(super) unsafe fn free(address: usize) {
        // SAFETY: the caller vouches for the allocation.
        unsafe { sys::free(address as *mut c_void) };
    }

    /// Calls `function` through `prepared` with one value pointer per
    /// argument, returning the result's bits.
    ///
    /// # Safety
    ///
    /// `function` is a C function with the signature `prepared` describes,
    /// each value points to a live slot holding an argument of its type,
    /// and any addresses among the arguments are valid for the function.
    pub(super) unsafe fn call(prepared: &sys::Prepared, function: *mut c_void, values: &mut [*mut c_void]) -> u64 {
        let mut result: u64 = 0;
        // SAFETY: the caller vouches for the function and its arguments;
        // `result` has room for any return type the codes describe.
        unsafe { sys::nat_ffi_call(prepared.as_ptr(), function, (&mut result as *mut u64).cast(), values.as_mut_ptr()) };
        result
    }
}

use sys::{AttachError, CArray, CText, Library, Missing, Prepared};

const TYPE_VOID: i64 = 0;
const TYPE_BOOL: i64 = 1;
const TYPE_CHAR: i64 = 2;
const TYPE_DOUBLE: i64 = 3;
const TYPE_POINTER: i64 = 8;
const TYPE_SIZE_T: i64 = 9;
const TYPE_INT64: i64 = 10;
const TYPE_STRING: i64 = 11;
const TYPE_INT8: i64 = 14;

struct Function {
    prepared: Prepared,
    address: *mut c_void,
    codes: CArray<c_int>,
    return_code: i64,
}

// Atomic so threads sharing a Pointer object can read and change it.
struct Pointer {
    address: AtomicUsize,
    autorelease: AtomicBool,
}

impl Drop for Pointer {
    fn drop(&mut self) {
        let address = *self.address.get_mut();
        if *self.autorelease.get_mut() && address != 0 {
            // SAFETY: autorelease marks memory from `allocate` (or that Ruby
            // code vouched for) that only this Pointer frees.
            unsafe { raw::free(address) };
        }
    }
}

fn no_memory<T>(env: Env) -> RubyResult<T> {
    natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory")
}

fn c_text(env: Env, value: Value) -> RubyResult<CText> {
    let string = string_argument(env, value)?;
    match with_string_bytes(string, CText::new) {
        Ok(text) => Ok(text),
        Err(sys::NoMemory) => no_memory(env),
    }
}

fn native_class(env: Env, klass: Value, _: CallArgs) -> RubyResult<Value> {
    native_data_class(env, klass)
}

fn libc_name(_: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    string_from_c_str(sys::libc_name())
}

// [library, name] opens the library into a DynamicLibrary => true, or
// dlerror's message when it can't be opened.
fn library_open(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let library = args.get(0);
    let name = if args.get(1).is_nil() { None } else { Some(c_text(env, args.get(1))?) };
    let handle = match Library::open(name.as_ref().map(|name| name.as_c_str())) {
        Ok(handle) => handle,
        Err(Some(Ok(message))) => return string_from_c_str(message.as_c_str()),
        Err(Some(Err(sys::NoMemory))) => return no_memory(env),
        Err(None) => return string_from_c_str(c"unknown error"),
    };
    if !handle.attach(library) {
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"not an FFI::DynamicLibrary");
    }
    Ok(Value::from_bool(true))
}

// [function, library, name, argument codes, return code] prepares a
// Function => 0, 1 when the symbol isn't found (2 with no dlerror message),
// or libffi's negated status when the call can't be prepared.
fn function_attach(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let function = args.get(0);
    let handle = native_data(args.get(1));
    let name = c_text(env, args.get(2))?;
    let types = args.get(3);
    let count = array_length(types).unwrap_or(0);
    let return_code = integer_argument(env, args.get(4))?;
    let address = match sys::symbol(handle, name.as_c_str()) {
        Ok(address) => address.as_ptr(),
        Err(Missing::Error) => return Ok(Value::from_fixnum(1)),
        Err(Missing::Null) => return Ok(Value::from_fixnum(2)),
    };
    let Ok(mut codes) = CArray::<c_int>::new(count) else {
        return no_memory(env);
    };
    for (index, code) in codes.as_mut_slice().iter_mut().enumerate() {
        *code = integer_argument(env, array_get(types, index).unwrap_or(Value::NIL))? as c_int;
    }
    let prepared = match Prepared::new(codes.as_slice(), return_code as c_int) {
        Ok(prepared) => prepared,
        Err(status) => return Ok(Value::from_fixnum((status as i64).wrapping_neg())),
    };
    let data = Function { prepared, address, codes, return_code };
    match sys::attach_native(function, data) {
        Ok(()) => Ok(Value::from_fixnum(0)),
        Err(AttachError::NoMemory) => no_memory(env),
        Err(AttachError::NotNative) => natalie_runtime::ext::integer_error(env, c"TypeError", c"not an FFI::Function"),
    }
}

/// Runs `use_function` with the object's Function.
fn with_function<R>(env: Env, object: Value, use_function: impl FnOnce(&Function) -> RubyResult<R>) -> RubyResult<R> {
    let data = native_data(object).cast::<Function>();
    if data.is_null() {
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"uninitialized FFI::Function");
    }
    // SAFETY: the object's native data is the Function `function_attach`
    // gave it, which is never changed and lives while the object does.
    use_function(unsafe { &*data })
}

/// Runs `use_pointer` with the object's Pointer.
fn with_pointer<R>(env: Env, object: Value, use_pointer: impl FnOnce(&Pointer) -> R) -> RubyResult<R> {
    let data = native_data(object).cast::<Pointer>();
    if data.is_null() {
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"uninitialized FFI::Pointer");
    }
    // SAFETY: the object's native data is the Pointer `pointer_initialize`
    // gave it, which lives while the object does.
    Ok(use_pointer(unsafe { &*data }))
}

fn pointer_address_of(env: Env, object: Value) -> RubyResult<usize> {
    with_pointer(env, object, |pointer| pointer.address.load(Ordering::Acquire))
}

enum TextError {
    Nul,
    NoMemory,
}

// A NUL-terminated copy of a String with no NUL bytes of its own.
fn string_argument_text(env: Env, value: Value) -> RubyResult<CText> {
    let string = string_argument(env, value)?;
    let text = with_string_bytes(string, |bytes| {
        if bytes.contains(&0) {
            return Err(TextError::Nul);
        }
        CText::new(bytes).map_err(|_| TextError::NoMemory)
    });
    match text {
        Ok(text) => Ok(text),
        Err(TextError::Nul) => natalie_runtime::ext::integer_error(env, c"ArgumentError", c"string contains null byte"),
        Err(TextError::NoMemory) => no_memory(env),
    }
}

// Fills one argument slot. Integers and addresses are stored in the low
// bytes of a u64, which is where libffi reads narrower types on
// little-endian machines. String copies go in `text` until the call
// returns.
fn argument_slot(env: Env, code: i64, value: Value, text: &mut Option<CText>) -> RubyResult<u64> {
    Ok(match code {
        TYPE_BOOL => value.is_truthy() as u64,
        TYPE_CHAR => {
            let number = integer_argument(env, value)?;
            if (0..=255).contains(&number) {
                number as u64
            } else {
                0
            }
        }
        TYPE_SIZE_T | TYPE_INT64 => {
            let (magnitude, negative) = integer_magnitude(env, value)?;
            if negative {
                0
            } else {
                magnitude
            }
        }
        TYPE_DOUBLE => match float_value(value) {
            Some(number) => number.to_bits(),
            None => return natalie_runtime::ext::implicit_conversion_error(env, value, c"Float").map(|_| 0),
        },
        TYPE_STRING => text.insert(string_argument_text(env, value)?).as_c_str().as_ptr() as u64,
        TYPE_POINTER => {
            if value.is_nil() {
                0
            } else if let Some(address) = value.as_fixnum() {
                address as u64
            } else {
                // The String's own buffer, so the function can fill it in, as
                // with ruby-ffi. It stays valid only while the String keeps
                // its size and isn't collected; FFI trusts the caller.
                with_string_bytes(string_argument(env, value)?, |bytes| bytes.as_ptr() as u64)
            }
        }
        _ => {
            let (magnitude, negative) = integer_magnitude(env, value)?;
            if negative {
                magnitude.wrapping_neg()
            } else {
                magnitude
            }
        }
    })
}

// [function, arguments] calls a Function. A pointer result is its
// address; a string result is a new String, or nil for a null pointer.
fn function_call(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let values = args.get(1);
    let (result, return_code) = with_function(env, args.get(0), |function| {
        let codes = function.codes.as_slice();
        let (Ok(mut slots), Ok(mut pointers), Ok(mut texts)) =
            (CArray::<u64>::new(codes.len()), CArray::<*mut c_void>::new(codes.len()), CArray::<Option<CText>>::new(codes.len()))
        else {
            return no_memory(env);
        };
        for (index, ((slot, &code), text)) in slots.as_mut_slice().iter_mut().zip(codes).zip(texts.as_mut_slice()).enumerate() {
            let value = array_get(values, index).unwrap_or(Value::NIL);
            *slot = argument_slot(env, code as i64, value, text)?;
        }
        for (pointer, slot) in pointers.as_mut_slice().iter_mut().zip(slots.as_mut_slice()) {
            *pointer = (slot as *mut u64).cast();
        }
        // SAFETY: lib/ffi.rb declared the function's signature, and each
        // value points to a slot converted for its type; addresses passed
        // as pointers are the Ruby caller's to vouch for.
        let result = unsafe { raw::call(&function.prepared, function.address, pointers.as_mut_slice()) };
        Ok((result, function.return_code))
    })?;
    match return_code {
        TYPE_VOID => Ok(Value::NIL),
        TYPE_BOOL => Ok(Value::from_bool(result != 0)),
        TYPE_STRING => {
            if result == 0 {
                Ok(Value::NIL)
            } else {
                // SAFETY: the function returns a NUL-terminated string, per its declared type.
                utf8_string(unsafe { raw::bytes(result as usize, None) })
            }
        }
        TYPE_DOUBLE => new_float(f64::from_bits(result)),
        TYPE_POINTER | TYPE_SIZE_T | 7 | 6 => natalie_runtime::ext::box_integer_magnitude(result, false),
        TYPE_INT64 => {
            let signed = result as i64;
            natalie_runtime::ext::box_integer_magnitude(signed.unsigned_abs(), signed < 0)
        }
        TYPE_INT8 => Ok(Value::from_fixnum(result as i8 as i64)),
        4 | 12 => Ok(Value::from_fixnum(result as u32 as i32 as i64)),
        _ => Ok(Value::from_fixnum(result as u32 as i64)),
    }
}

fn pointer_initialize(env: Env, pointer: Value, args: CallArgs) -> RubyResult<Value> {
    let address = integer_argument(env, args.get(0))? as usize;
    let data = Pointer { address: AtomicUsize::new(address), autorelease: AtomicBool::new(false) };
    match sys::attach_native(pointer, data) {
        Ok(()) => Ok(Value::NIL),
        Err(AttachError::NoMemory) => no_memory(env),
        Err(AttachError::NotNative) => natalie_runtime::ext::integer_error(env, c"TypeError", c"not an FFI::Pointer"),
    }
}

fn pointer_address(env: Env, pointer: Value, _: CallArgs) -> RubyResult<Value> {
    Ok(Value::from_fixnum(pointer_address_of(env, pointer)? as i64))
}

fn pointer_autorelease(env: Env, pointer: Value, _: CallArgs) -> RubyResult<Value> {
    Ok(Value::from_bool(with_pointer(env, pointer, |pointer| pointer.autorelease.load(Ordering::Acquire))?))
}

fn pointer_set_autorelease(env: Env, pointer: Value, args: CallArgs) -> RubyResult<Value> {
    let enabled = args.get(0).is_truthy();
    with_pointer(env, pointer, |pointer| pointer.autorelease.store(enabled, Ordering::Release))?;
    Ok(Value::from_bool(enabled))
}

fn pointer_free(env: Env, pointer: Value, _: CallArgs) -> RubyResult<Value> {
    let address = with_pointer(env, pointer, |pointer| pointer.address.swap(0, Ordering::AcqRel))?;
    // SAFETY: Pointer#free frees whatever address Ruby code gave it.
    unsafe { raw::free(address) };
    Ok(Value::NIL)
}

// [length or nil] => the bytes at the address, up to the first NUL when no
// length is given.
fn pointer_read_string(env: Env, pointer: Value, args: CallArgs) -> RubyResult<Value> {
    let address = pointer_address_of(env, pointer)?;
    let length = if args.get(0).is_nil() {
        None
    } else {
        let length = integer_argument(env, args.get(0))?;
        if length < 0 {
            return natalie_runtime::ext::integer_error(env, c"ArgumentError", c"length out of range");
        }
        Some(length as usize)
    };
    // SAFETY: Pointer#read_string reads whatever address Ruby code gave it.
    binary_string(unsafe { raw::bytes(address, length) })
}

// [string, length]
fn pointer_write_string(env: Env, pointer: Value, args: CallArgs) -> RubyResult<Value> {
    let address = pointer_address_of(env, pointer)?;
    let string = args.get(0);
    let length = if args.get(1).is_nil() { None } else { Some(integer_argument(env, args.get(1))?.max(0) as usize) };
    let written = with_string_bytes(string, |bytes| {
        let Some(bytes) = bytes.get(..length.unwrap_or(bytes.len())) else {
            return false;
        };
        // SAFETY: Pointer#write_string writes to whatever address Ruby code gave it.
        unsafe { raw::write(address, bytes) };
        true
    });
    if !written {
        return natalie_runtime::ext::integer_error(env, c"RangeError", c"index+length is greater than size of string");
    }
    Ok(pointer)
}

fn pointer_put_int8(env: Env, pointer: Value, args: CallArgs) -> RubyResult<Value> {
    let address = pointer_address_of(env, pointer)?;
    let offset = integer_argument(env, args.get(0))? as usize;
    let value = integer_argument(env, args.get(1))? as i8;
    // SAFETY: Pointer#put_int8 writes to whatever address Ruby code gave it.
    unsafe { raw::write_i8(address.wrapping_add(offset), value) };
    Ok(pointer)
}

fn pointer_to_obj(env: Env, pointer: Value, _: CallArgs) -> RubyResult<Value> {
    let address = pointer_address_of(env, pointer)?;
    // SAFETY: Pointer#to_obj reads a value from whatever address Ruby code gave it.
    Ok(Value::from_bits(unsafe { raw::read_u64(address) }))
}

// [size, clear] => the address of newly allocated memory.
fn allocate(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let size = integer_argument(env, args.get(0))?.max(0) as usize;
    let address = sys::allocate(size, args.get(1).is_truthy());
    if address.is_null() {
        return no_memory(env);
    }
    Ok(Value::from_fixnum(address as i64))
}

fn object_address(_: Env, object: Value, _: CallArgs) -> RubyResult<Value> {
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
