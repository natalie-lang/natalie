use crate::{
    array_object::{destructure_array, ArrayHandle},
    array_storage::{append_values, nat_rust_array_storage_append, ArrayStorage},
    read_outcome, write_outcome, write_value_outcome, RubyResult, Status, Value,
};
use core::{ffi::c_void, marker::PhantomData};

extern "C" {
    /// Reads a valid index of a live argument frame on the current fiber.
    /// Nested Ruby calls can grow the backing stack, so resolve each read afresh.
    pub(crate) fn nat_rust_argument_value(args: *const c_void, index: usize) -> Value;
    fn nat_rust_argument_window(args: *const c_void, start: *mut usize, has_keywords: *mut bool) -> usize;
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_argc_matches(count: usize, min: usize, max: usize) -> bool {
    count >= min && count <= max
}

// Keep this layout in sync with Rust::ArgsCursor in args.hpp.
#[repr(C)]
pub(crate) struct ArgsCursor {
    start: usize,
    len: usize,
    keyword_index: isize,
}

/// # Safety
///
/// The cursor must describe the current argument frame.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_argument_offset(
    cursor: &ArgsCursor,
    stack_len: usize,
    index: usize,
) -> usize {
    if index >= cursor.len || index >= stack_len.saturating_sub(cursor.start) {
        return usize::MAX;
    }
    cursor.start.wrapping_add(index)
}

#[repr(u32)]
pub(crate) enum ArgTake {
    Empty = 0,
    Positional,
    Keyword,
}

/// # Safety
///
/// The cursor must describe a valid live frame and the index slot must be
/// writable. The caller handles keyword removal after confirming its value.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_take_arg(
    cursor: &mut ArgsCursor,
    from_front: bool,
    include_keywords: bool,
    index: *mut usize,
) -> ArgTake {
    let keyword_count = usize::from(cursor.keyword_index != -1);
    if include_keywords && keyword_count != 0 && (!from_front || cursor.len == 1) {
        return ArgTake::Keyword;
    }
    if cursor.len <= keyword_count {
        return ArgTake::Empty;
    }
    let offset = if from_front {
        let offset = cursor.start;
        cursor.start = cursor.start.wrapping_add(1);
        offset
    } else {
        cursor
            .start
            .wrapping_add(cursor.len.wrapping_sub(keyword_count.wrapping_add(1)))
    };
    cursor.len = cursor.len.wrapping_sub(1);
    unsafe { index.write(offset) };
    ArgTake::Positional
}

/// # Safety
///
/// The cursor has a live, confirmed keyword hash.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_remove_keyword_arg(cursor: &mut ArgsCursor) {
    cursor.len = cursor.len.wrapping_sub(1);
    cursor.keyword_index = -1;
}

extern "C" {
    fn nat_rust_materialize_block_args(
        start: usize,
        count: usize,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_block_argument_at(index: usize) -> Value;
    fn nat_rust_resize_block_args(
        env: *mut c_void,
        array: Value,
        target: usize,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The range, environment, and output slots must remain live across conversion.
/// The maximum is nonnegative or -1 for an unbounded range.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_project_block_args(
    env: *mut c_void,
    start: usize,
    count: usize,
    min: isize,
    max: isize,
    spread: bool,
    as_method: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let unpack = !as_method && spread && count == 1;
    let direct_count = if !as_method && !unpack && max >= 0 {
        count.min(max as usize)
    } else {
        count
    };
    let mut len = direct_count;
    let status = if unpack {
        let input = unsafe { nat_rust_block_argument_at(start) };
        let outcome = destructure_array(env, input, native_exception).map(|(array, value)| {
            len = array.len();
            value
        });
        unsafe { write_value_outcome(outcome, payload) }
    } else {
        unsafe { nat_rust_materialize_block_args(start, direct_count, native_exception, payload) }
    };
    if !matches!(status, Status::Ok) || as_method {
        return status;
    }

    let target = if unpack && max >= 0 && len > max as usize {
        max as usize
    } else if min > 0 && len < min as usize {
        min as usize
    } else {
        return status;
    };
    let array = Value::from_bits(unsafe { payload.read() });
    unsafe { nat_rust_resize_block_args(env, array, target, native_exception, payload) }
}

// Keep these layouts in sync with the keyword bridge in args.cpp.
#[repr(C)]
pub(crate) struct KeywordNames {
    required: *const *mut c_void,
    required_len: usize,
    optional: *const *mut c_void,
    optional_len: usize,
}

#[repr(u32)]
pub(crate) enum KeywordError {
    None = 0,
    Missing,
    Forbidden,
    Unknown,
}

extern "C" {
    fn nat_rust_collect_missing_keyword(
        check: *mut c_void,
        name: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_collect_unknown_keywords(
        check: *mut c_void,
        names: &KeywordNames,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_has_invalid_keywords(check: *const c_void) -> bool;
    fn nat_rust_has_keyword_entries(check: *const c_void) -> bool;
    fn nat_rust_keyword_rest_entry(
        cursor: *mut c_void,
        key: *mut Value,
        value: *mut Value,
    ) -> bool;
    fn nat_rust_keyword_rest_advance(cursor: *mut c_void);
    fn nat_rust_keyword_rest_insert(
        env: *mut c_void,
        result: *mut c_void,
        key: Value,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

unsafe fn keyword_list_contains(key: Value, list: *const *mut c_void, len: usize) -> bool {
    let mut index = 0usize;
    while index < len {
        let name = unsafe { list.wrapping_add(index).read() };
        if key.to_bits() == name as usize as u64 {
            return true;
        }
        index = index.wrapping_add(1);
    }
    false
}

/// # Safety
///
/// Both name lists contain live symbol pointers for their stated lengths.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_keyword_declared(key: Value, names: &KeywordNames) -> bool {
    unsafe {
        keyword_list_contains(key, names.required, names.required_len)
            || keyword_list_contains(key, names.optional, names.optional_len)
    }
}

/// # Safety
///
/// The cursor, result, environment, and output slots remain live across
/// insertion. The exclusion list contains live symbol pointers.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_build_keyword_rest(
    env: *mut c_void,
    cursor: *mut c_void,
    result: *mut c_void,
    excluded: *const *mut c_void,
    excluded_len: usize,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut key = Value::NIL;
    let mut value = Value::NIL;
    while unsafe { nat_rust_keyword_rest_entry(cursor, &mut key, &mut value) } {
        if !unsafe { keyword_list_contains(key, excluded, excluded_len) } {
            let status = unsafe {
                nat_rust_keyword_rest_insert(env, result, key, value, native_exception, payload)
            };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
        // Insertion can invoke Ruby, so advance after it returns.
        unsafe { nat_rust_keyword_rest_advance(cursor) };
    }
    Status::Ok
}

/// # Safety
///
/// The check context, name lists, and output slots must remain live during
/// native hash access. The rest tag is an Args::KeywordRestType.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_validate_keywords(
    check: *mut c_void,
    names: &KeywordNames,
    rest: core::ffi::c_int,
    diagnostic: *mut KeywordError,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    const REST_PRESENT: core::ffi::c_int = 1;
    const REST_FORBIDDEN: core::ffi::c_int = 2;

    let mut index = 0usize;
    while index < names.required_len {
        let name = unsafe { names.required.wrapping_add(index).read() };
        let status = unsafe { nat_rust_collect_missing_keyword(check, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }

    let error = if names.required_len != 0 && unsafe { nat_rust_has_invalid_keywords(check) } {
        KeywordError::Missing
    } else if rest == REST_PRESENT || !unsafe { nat_rust_has_keyword_entries(check) } {
        KeywordError::None
    } else if rest == REST_FORBIDDEN {
        KeywordError::Forbidden
    } else {
        let status = unsafe { nat_rust_collect_unknown_keywords(check, names, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        if unsafe { nat_rust_has_invalid_keywords(check) } {
            KeywordError::Unknown
        } else {
            KeywordError::None
        }
    };
    unsafe { diagnostic.write(error) };
    Status::Ok
}

type FrameCallback = unsafe extern "C" fn(
    *mut c_void,
    usize,
    usize,
    bool,
    *mut c_void,
    *mut u64,
) -> Status;

#[repr(u32)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // The LLVM bridge supplies Array sources.
enum ArgsSourceKind {
    Tagged,
    Array,
    Stack,
    PrefixedStack,
}

// Keep the source layout and tags in sync with rust_runtime.hpp.
#[repr(C)]
pub(crate) struct ArgsSource {
    kind: ArgsSourceKind,
    data: *const c_void,
    offset: usize,
}

impl ArgsSource {
    pub(crate) fn array(array: Value) -> Self {
        Self { kind: ArgsSourceKind::Array, data: array.to_bits() as *const c_void, offset: 0 }
    }

    pub(crate) fn tagged(values: &[Value]) -> Self {
        Self {
            kind: ArgsSourceKind::Tagged,
            data: values.as_ptr().cast(),
            offset: 0,
        }
    }
}

/// # Safety
///
/// The bridge holds the GC lock. The stack and source stay live for the
/// entire copy and describe initialized values.
#[no_mangle]
unsafe extern "C" fn nat_rust_append_arguments(stack: *mut ArrayStorage, source: &ArgsSource, count: usize) {
    match source.kind {
        ArgsSourceKind::Tagged => unsafe { append_values(stack, source.data.cast(), count) },
        ArgsSourceKind::Array => {
            let array = Value::from_bits(source.data as u64);
            if let Some(array) = ArrayHandle::from_value(array) {
                unsafe { array.copy_arguments_to(stack, count) };
            }
        }
        ArgsSourceKind::Stack => unsafe {
            nat_rust_array_storage_append(stack, stack, source.offset, count);
        },
        ArgsSourceKind::PrefixedStack => unsafe {
            let prefix = source.data.cast::<Value>().read();
            (*stack).push(prefix);
            nat_rust_array_storage_append(stack, stack, source.offset, count.wrapping_sub(1));
        },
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
    /// # Safety
    ///
    /// The original frame and exception slot must be live. The returned frame
    /// must be dropped on the current fiber before the original.
    pub(crate) unsafe fn copy_window(
        args: *const c_void, prefix: Option<Value>, native_exception: *mut c_void,
    ) -> RubyResult<Self> {
        let mut offset = 0;
        let mut has_keywords = false;
        let len = unsafe { nat_rust_argument_window(args, &mut offset, &mut has_keywords) };
        unsafe { Self::copy_stack_window(offset, len, has_keywords, prefix, native_exception) }
    }

    /// # Safety
    ///
    /// The original frame and exception slot must be live. Drop the returned
    /// tail on the current fiber before dropping the original frame.
    pub(crate) unsafe fn split_first(args: *const c_void, native_exception: *mut c_void) -> RubyResult<Option<(Value, Self)>> {
        let mut offset = 0;
        let mut has_keywords = false;
        let len = unsafe { nat_rust_argument_window(args, &mut offset, &mut has_keywords) };
        if len == 0 {
            return Ok(None);
        }

        let first = unsafe { nat_rust_argument_value(args, 0) };
        let tail = unsafe {
            Self::copy_stack_window(offset.wrapping_add(1), len.wrapping_sub(1), has_keywords && len > 1, None, native_exception)
        }?;
        Ok(Some((first, tail)))
    }

    /// # Safety
    ///
    /// The native frame must be live.
    pub(crate) unsafe fn count(args: *const c_void) -> usize {
        let mut offset = 0;
        let mut has_keywords = false;
        unsafe { nat_rust_argument_window(args, &mut offset, &mut has_keywords) }
    }

    unsafe fn copy_stack_window(
        offset: usize, len: usize, has_keywords: bool, prefix: Option<Value>, native_exception: *mut c_void,
    ) -> RubyResult<Self> {
        let source = if let Some(first) = prefix.as_ref() {
            ArgsSource { kind: ArgsSourceKind::PrefixedStack, data: (first as *const Value).cast(), offset }
        } else {
            ArgsSource { kind: ArgsSourceKind::Stack, data: core::ptr::null(), offset }
        };
        unsafe { Self::push(&source, len.wrapping_add(usize::from(prefix.is_some())), has_keywords, native_exception) }
    }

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
