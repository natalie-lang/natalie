use crate::{
    array_object::{destructure_array, ArrayHandle},
    array_storage::{append_values, nat_rust_array_storage_append, ArrayStorage},
    read_outcome, write_outcome, write_value_outcome, RubyResult, Status, Value,
};
use core::{ffi::c_void, marker::PhantomData};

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

/// A C++ `Args` that borrows a frame on the argument stack without owning
/// it. args.cpp checks the size.
#[repr(C)]
pub(crate) struct NativeArgs {
    pub(crate) cursor: ArgsCursor,
    pub(crate) original_start: usize,
    pub(crate) original_size: usize,
    owns_stack_frame: bool,
}

const _: () = assert!(core::mem::size_of::<NativeArgs>() == 48);

impl NativeArgs {
    /// No arguments, at the top of the current fiber's argument stack.
    pub(crate) fn empty() -> Self {
        let top = unsafe { (*nat_rust_current_arg_stack()).len() };
        Self::borrowed(top, 0, false)
    }

    pub(crate) fn borrowed(start: usize, len: usize, has_keywords: bool) -> Self {
        let keyword_index = if has_keywords { start.wrapping_add(len).wrapping_sub(1) as isize } else { -1 };
        Self { cursor: ArgsCursor { start, len, keyword_index }, original_start: start, original_size: len, owns_stack_frame: false }
    }
}

impl ArgsCursor {
    /// The number of arguments, counting the keyword hash only when asked.
    pub(crate) fn size(&self, include_keywords: bool) -> usize {
        if self.keyword_index != -1 && !include_keywords { self.len.wrapping_sub(1) } else { self.len }
    }

    pub(crate) fn start(&self) -> usize {
        self.start
    }

    /// The frame's keyword Hash, if it has one.
    pub(crate) fn keyword_hash(&self) -> Option<Value> {
        let hash = self.keyword_value();
        (self.keyword_index >= 0 && unsafe { crate::object::nat_rust_value_type(hash) } == crate::object::HASH).then_some(hash)
    }

    // Popping positional arguments from the back shrinks the window but
    // leaves the keyword hash in its slot, so read it from there.
    fn keyword_value(&self) -> Value {
        if self.keyword_index < 0 {
            return Value::NIL;
        }
        unsafe { (*nat_rust_current_arg_stack()).get(self.keyword_index as usize).unwrap_or(Value::NIL) }
    }

    /// The frame's stack start, length, and whether its last value is the
    /// keyword hash.
    pub(crate) fn window(&self) -> (usize, usize, bool) {
        (self.start, self.len, self.keyword_index != -1)
    }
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
extern "C" {
    fn abort() -> !;
}

#[repr(C)]
pub(crate) struct KeywordNames {
    required: *const *mut c_void,
    required_len: usize,
    optional: *const *mut c_void,
    optional_len: usize,
}

impl KeywordNames {
    pub(crate) fn new(required: *const Value, required_len: usize, optional: *const Value, optional_len: usize) -> Self {
        Self { required: required.cast(), required_len, optional: optional.cast(), optional_len }
    }

    pub(crate) fn optional(names: &[*mut c_void]) -> Self {
        Self { required: core::ptr::null(), required_len: 0, optional: names.as_ptr(), optional_len: names.len() }
    }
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

// The keys of a keyword Hash, as an Array.
fn hash_keys(env: *mut c_void, hash: Value, native_exception: *mut c_void) -> RubyResult<crate::array_object::ArrayHandle> {
    let keys = crate::send_with_arguments(env, hash, c"keys", &[], native_exception)?;
    match crate::array_object::ArrayHandle::from_value(keys) {
        Some(keys) => Ok(keys),
        None => unsafe { abort() },
    }
}

/// `**rest`: a new Hash of the keyword arguments other than `excluded`.
///
/// # Safety
///
/// `kwargs` is nil or a live Hash, and the exclusion list holds live symbols.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_keyword_rest(
    env: *mut c_void, kwargs: Value, excluded: *const *mut c_void, excluded_len: usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let result = crate::hash_object::create_hash(native_exception)?;
        if kwargs.is_nil() {
            return Ok(result);
        }
        let keys = hash_keys(env, kwargs, native_exception)?;
        let mut index = 0;
        while let Some(key) = keys.get(index) {
            index = index.wrapping_add(1);
            if unsafe { keyword_list_contains(key, excluded, excluded_len) } {
                continue;
            }
            if let Some(value) = unsafe { crate::hash_object::lookup(env, kwargs.to_bits() as *mut c_void, key, native_exception) }? {
                crate::hash_object::store_entry(env, result, key, value, native_exception)?;
            }
        }
        Ok(result)
    })();
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// Checks keyword arguments against the declared names, raising MRI's
/// ArgumentError for missing, unknown, or forbidden keywords.
///
/// # Safety
///
/// `kwargs` is nil or a live Hash. The rest tag is an Args::KeywordRestType.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_check_keyword_args(
    env: *mut c_void, kwargs: Value, names: &KeywordNames, rest: core::ffi::c_int, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    const REST_PRESENT: core::ffi::c_int = 1;
    const REST_FORBIDDEN: core::ffi::c_int = 2;
    use crate::errors::{raise, Part};
    let outcome = (|| {
        let (invalid, invalid_array) = crate::array_object::ArrayHandle::create(0, native_exception)?;
        let push = |value: Value| {
            let mut detail = 0;
            let status = unsafe { crate::array_object::nat_rust_collect_array_element(invalid_array, value, native_exception, &mut detail) };
            read_outcome(status, detail).map(|_| ())
        };
        let mut index = 0usize;
        while index < names.required_len {
            let name = Value::from_bits(unsafe { names.required.wrapping_add(index).read() } as u64);
            let present = !kwargs.is_nil() && unsafe { crate::hash_object::lookup(env, kwargs.to_bits() as *mut c_void, name, native_exception) }?.is_some();
            if !present {
                push(name)?;
            }
            index = index.wrapping_add(1);
        }
        let kind: &[u8] = if invalid.len() > 0 {
            b"missing"
        } else {
            let has_entries = !kwargs.is_nil() && hash_keys(env, kwargs, native_exception)?.len() > 0;
            if rest == REST_PRESENT || !has_entries {
                return Ok(0);
            }
            if rest == REST_FORBIDDEN {
                return raise(env, c"ArgumentError", &[Part::Text(b"no keywords accepted")], native_exception);
            }
            let keys = hash_keys(env, kwargs, native_exception)?;
            let mut index = 0;
            while let Some(key) = keys.get(index) {
                if !unsafe { nat_rust_keyword_declared(key, names) } {
                    push(key)?;
                }
                index = index.wrapping_add(1);
            }
            if invalid.len() == 0 {
                return Ok(0);
            }
            b"unknown"
        };
        let message = crate::errors::message(env, &[Part::Text(kind), Part::Text(if invalid.len() == 1 { b" keyword: " } else { b" keywords: " })], native_exception)?;
        let mut index = 0;
        while let Some(name) = invalid.get(index) {
            if index > 0 {
                crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c", ", native_exception)?], native_exception)?;
            }
            let inspected = crate::send_with_arguments(env, name, c"inspect", &[], native_exception)?;
            crate::send_with_arguments(env, message, c"<<", &[inspected], native_exception)?;
            index = index.wrapping_add(1);
        }
        raise(env, c"ArgumentError", &[Part::Display(message)], native_exception)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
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

    /// Values already on the argument stack, starting at `offset`.
    pub(crate) fn stack(offset: usize) -> Self {
        Self { kind: ArgsSourceKind::Stack, data: core::ptr::null(), offset }
    }

    /// `count` values starting at `data`; the caller supplies the count.
    pub(crate) fn values(data: *const Value) -> Self {
        Self { kind: ArgsSourceKind::Tagged, data: data.cast(), offset: 0 }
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

// A TM::String: its bytes, length, and capacity.
#[repr(C)]
pub(crate) struct NativeString {
    bytes: *const u8,
    length: usize,
    capacity: usize,
}

impl NativeString {
    pub(crate) fn borrowed(bytes: *const u8, length: usize) -> Self {
        Self { bytes, length, capacity: 0 }
    }
}

/// Raises MRI's ArgumentError when `count` is outside `min..=max`; `max` of
/// usize::MAX means no upper bound. `keyword(index)` names each of the
/// `keywords_len` required keywords for the message.
pub(crate) fn check_argc(
    env: *mut c_void, count: usize, min: usize, max: usize, keywords_len: usize,
    keyword: &dyn Fn(usize) -> RubyResult<Value>, native_exception: *mut c_void,
) -> RubyResult<()> {
    use crate::errors::Part;
    if nat_rust_argc_matches(count, min, max) {
        return Ok(());
    }
    let given = Value::from_nonnegative_fixnum(count);
    let low = Value::from_nonnegative_fixnum(min);
    let message = crate::errors::message(env, &[Part::Text(b"wrong number of arguments (given "), Part::Display(given), Part::Text(b", expected "), Part::Display(low)], native_exception)?;
    let append = |text: Value| crate::send_with_arguments(env, message, c"<<", &[text], native_exception).map(|_| ());
    if max == usize::MAX {
        append(crate::format_start(c"+", native_exception)?)?;
    } else if max != min {
        append(crate::format_start(c"..", native_exception)?)?;
        append(crate::send_with_arguments(env, Value::from_nonnegative_fixnum(max), c"to_s", &[], native_exception)?)?;
    }
    if keywords_len > 0 {
        append(crate::format_start(if keywords_len == 1 { c"; required keyword: " } else { c"; required keywords: " }, native_exception)?)?;
        let mut index = 0;
        while index < keywords_len {
            if index > 0 {
                append(crate::format_start(c", ", native_exception)?)?;
            }
            append(keyword(index)?)?;
            index = index.wrapping_add(1);
        }
    }
    append(crate::format_start(c")", native_exception)?)?;
    crate::errors::raise(env, c"ArgumentError", &[Part::Display(message)], native_exception)
}

/// [`check_argc`] with the keyword names as TM::Strings.
///
/// # Safety
///
/// `keywords` points at `keywords_len` live TM::Strings.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_check_argc(
    env: *mut c_void, count: usize, min: usize, max: usize, keywords: *const NativeString, keywords_len: usize,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let keyword = |index: usize| {
        let name = unsafe { &*keywords.add(index) };
        crate::string_object::string_from_bytes(name.bytes, name.length, crate::string_object::utf8_encoding(), native_exception)
    };
    let outcome = check_argc(env, count, min, max, keywords_len, &keyword, native_exception).map(|_| 0);
    unsafe { crate::write_outcome(outcome, payload) }
}

extern "C" {
    pub(crate) fn nat_rust_current_arg_stack() -> *mut crate::array_storage::ArrayStorage;
}

unsafe fn nat_rust_block_argument_at(index: usize) -> Value {
    unsafe { (*nat_rust_current_arg_stack()).get(index).unwrap_or(Value::NIL) }
}

// A new Array of `count` arguments starting at `start` on the argument stack.
unsafe fn nat_rust_materialize_block_args(start: usize, count: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::array_object::ArrayHandle::create(count, native_exception).map(|(handle, array)| {
        let stack = unsafe { &*nat_rust_current_arg_stack() };
        let _lock = crate::gc::GcLock::new();
        let mut index = 0;
        while index < count {
            unsafe { handle.push_locked(stack.get(start.wrapping_add(index)).unwrap_or(Value::NIL)) };
            index = index.wrapping_add(1);
        }
        array
    });
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// Truncates the block's argument Array to `target`, or pads it with nil.
unsafe fn nat_rust_resize_block_args(_env: *mut c_void, array: Value, target: usize, _native_exception: *mut c_void, payload: *mut u64) -> Status {
    let Some(handle) = crate::array_object::ArrayHandle::from_value(array) else { return Status::Ok };
    let _lock = crate::gc::GcLock::new();
    if target < handle.len() {
        let mut kept = 0usize;
        unsafe {
            handle.retain_locked(|_| {
                kept = kept.wrapping_add(1);
                kept <= target
            })
        };
    }
    while handle.len() < target {
        unsafe { handle.push_locked(Value::NIL) };
    }
    unsafe { payload.write(array.to_bits()) };
    Status::Ok
}

// Appends `count` values from `source` to the argument stack, recording
// where they start.
unsafe fn nat_rust_push_args(count: usize, source: &ArgsSource, start: *mut usize, _native_exception: *mut c_void, _payload: *mut u64) -> Status {
    let stack = unsafe { nat_rust_current_arg_stack() };
    unsafe { start.write((*stack).len()) };
    let _lock = crate::gc::GcLock::new();
    unsafe { nat_rust_append_arguments(stack, source, count) };
    Status::Ok
}

/// Drops the argument stack back to `start`.
///
/// # Safety
///
/// The current fiber's argument stack must be live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_pop_args(start: usize) {
    unsafe { (*nat_rust_current_arg_stack()).truncate(start) };
}

// A C++ Args starts with its cursor.
unsafe fn native_cursor(args: *const c_void) -> &'static ArgsCursor {
    unsafe { &*args.cast::<ArgsCursor>() }
}

/// The window a C++ Args covers on the argument stack.
///
/// # Safety
///
/// `args` must be a live C++ Args.
pub(crate) unsafe fn nat_rust_argument_window(args: *const c_void, start: *mut usize, has_keywords: *mut bool) -> usize {
    let cursor = unsafe { native_cursor(args) };
    unsafe {
        start.write(cursor.start);
        has_keywords.write(cursor.keyword_index != -1);
    }
    cursor.len
}

/// Argument `index` of a C++ Args. Nested Ruby calls can grow the backing
/// stack, so each read resolves it afresh.
///
/// # Safety
///
/// `args` must be a live C++ Args with more than `index` arguments.
pub(crate) unsafe fn nat_rust_argument_value(args: *const c_void, index: usize) -> Value {
    let cursor = unsafe { native_cursor(args) };
    unsafe { (*nat_rust_current_arg_stack()).get(cursor.start.wrapping_add(index)).unwrap_or(Value::NIL) }
}

/// Removes and returns the first or last argument of a frame, or nil when it
/// has none.
///
/// # Safety
///
/// The cursor describes a live frame on the current argument stack.
pub(crate) unsafe fn take_argument(cursor: &mut ArgsCursor, from_front: bool, include_keywords: bool) -> Value {
    let mut index = 0;
    match unsafe { nat_rust_take_arg(cursor, from_front, include_keywords, &mut index) } {
        ArgTake::Keyword => {
            let hash = cursor.keyword_value();
            unsafe { nat_rust_remove_keyword_arg(cursor) };
            hash
        }
        ArgTake::Positional => unsafe { (*nat_rust_current_arg_stack()).get(index).unwrap_or(Value::NIL) },
        ArgTake::Empty => Value::NIL,
    }
}

/// The arguments of a frame as a new Array, with the keyword hash when
/// `keywords`.
///
/// # Safety
///
/// `args` is a live argument frame.
pub(crate) unsafe fn args_to_array(args: *const c_void, keywords: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    let cursor = unsafe { &*args.cast::<ArgsCursor>() };
    let size = cursor.size(keywords);
    let (handle, array) = crate::array_object::ArrayHandle::create(size, native_exception)?;
    let _lock = crate::gc::GcLock::new();
    let stack = unsafe { &*nat_rust_current_arg_stack() };
    let mut index = 0;
    while index < size {
        unsafe { handle.push_locked(stack.get(cursor.start().wrapping_add(index)).unwrap_or(Value::NIL)) };
        index = index.wrapping_add(1);
    }
    Ok(array)
}

/// Shifts the first argument off a C++ Args, keyword hash included.
///
/// # Safety
///
/// `args` must be a live C++ Args with at least one argument.
pub(crate) unsafe fn shift_native_argument(args: *mut c_void) -> Value {
    unsafe { take_argument(&mut *args.cast::<ArgsCursor>(), true, true) }
}

/// Drops a trailing empty keyword hash from a C++ Args.
///
/// # Safety
///
/// `args` must be a live C++ Args.
pub(crate) unsafe fn drop_empty_native_keywords(args: *mut c_void) {
    let cursor = unsafe { &mut *args.cast::<ArgsCursor>() };
    if cursor.keyword_index == -1 || cursor.len == 0 {
        return;
    }
    let hash = cursor.keyword_value();
    if unsafe { crate::object::nat_rust_value_type(hash) } == crate::object::HASH
        && crate::hash_object::hash_len(hash) == 0
    {
        unsafe { nat_rust_remove_keyword_arg(cursor) };
    }
}
