use crate::object::Gc;
use crate::{
    array_object::{destructure_array, ArrayObject},
    array_storage::{append_values, ArrayStorage},
    write_value_outcome, RubyResult, Status, Value,
};
use core::{ffi::c_void, marker::PhantomData};

#[no_mangle]
pub(crate) extern "C" fn nat_rust_argc_matches(count: usize, min: usize, max: usize) -> bool {
    count >= min && count <= max
}

// Keep this layout in sync with Rust::ArgsCursor in args.hpp.
// The fields are Cells: a frame is shared by reference while taking
// arguments moves its window. Frames never cross threads.
#[repr(C)]
pub(crate) struct ArgsCursor {
    start: core::cell::Cell<usize>,
    len: core::cell::Cell<usize>,
    keyword_index: core::cell::Cell<isize>,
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
        let cursor = ArgsCursor {
            start: core::cell::Cell::new(start),
            len: core::cell::Cell::new(len),
            keyword_index: core::cell::Cell::new(keyword_index),
        };
        Self { cursor, original_start: start, original_size: len, owns_stack_frame: false }
    }

    /// The frame's stack start, length, and whether its last value is the
    /// keyword hash.
    pub(crate) fn window(&self) -> (usize, usize, bool) {
        self.cursor.window()
    }

    /// The frame as compiled code and C callers take it. Callees may move
    /// the cursor, which is all Cells.
    pub(crate) fn as_ptr(&self) -> *const c_void {
        (self as *const Self).cast()
    }

    /// The number of arguments, keyword hash included.
    pub(crate) fn count(&self) -> usize {
        self.cursor.len.get()
    }

    /// Argument `index`, or nil past the end.
    pub(crate) fn value(&self, index: usize) -> Value {
        if index >= self.count() {
            return Value::NIL;
        }
        stack_value(self.cursor.start.get().wrapping_add(index))
    }

    /// The arguments as a new Array, with the keyword hash when `keywords`.
    pub(crate) fn to_array(&self, keywords: bool) -> RubyResult<Value> {
        let size = self.cursor.size(keywords);
        let start = self.cursor.start.get();
        let (handle, array) = Gc::<ArrayObject>::create(size)?;
        let _lock = crate::gc::GcLock::new();
        for index in 0..size {
            handle.push(stack_value(start.wrapping_add(index)));
        }
        Ok(array)
    }

    /// Removes and returns the first argument, keyword hash included.
    pub(crate) fn shift(&self) -> Value {
        take_argument(&self.cursor, true, true)
    }

    /// Drops a trailing empty keyword hash.
    pub(crate) fn drop_empty_keywords(&self) {
        let cursor = &self.cursor;
        if cursor.keyword_index.get() == -1 || cursor.len.get() == 0 {
            return;
        }
        let hash = cursor.keyword_value();
        if crate::object::type_of(hash) == crate::object::HASH && crate::hash_object::hash_len(hash) == 0 {
            cursor.remove_keyword();
        }
    }
}

/// The argument frame at `args`, as compiled code or a caller passed it.
///
/// # Safety
///
/// `args` points to a live NativeArgs on the current fiber for `'a`.
pub(crate) unsafe fn frame<'a>(args: *const c_void) -> &'a NativeArgs {
    unsafe { &*args.cast::<NativeArgs>() }
}

// The value at `index` on the current fiber's argument stack, or nil.
fn stack_value(index: usize) -> Value {
    unsafe { (*nat_rust_current_arg_stack()).get(index).unwrap_or(Value::NIL) }
}

impl ArgsCursor {
    /// The number of arguments, counting the keyword hash only when asked.
    pub(crate) fn size(&self, include_keywords: bool) -> usize {
        let len = self.len.get();
        if self.keyword_index.get() != -1 && !include_keywords {
            len.wrapping_sub(1)
        } else {
            len
        }
    }

    pub(crate) fn start(&self) -> usize {
        self.start.get()
    }

    /// The stack offset for an argument, or usize::MAX when it is missing.
    pub(crate) fn argument_offset(&self, stack_len: usize, index: usize) -> usize {
        if index >= self.len.get() || index >= stack_len.saturating_sub(self.start.get()) {
            return usize::MAX;
        }
        self.start.get().wrapping_add(index)
    }

    /// Removes the trailing keyword argument from the cursor's window.
    /// The caller has already checked that the argument is a keyword Hash.
    pub(crate) fn remove_keyword(&self) {
        self.len.set(self.len.get().wrapping_sub(1));
        self.keyword_index.set(-1);
    }

    /// The frame's keyword Hash, if it has one.
    pub(crate) fn keyword_hash(&self) -> Option<Value> {
        let hash = self.keyword_value();
        (self.keyword_index.get() >= 0 && crate::object::type_of(hash) == crate::object::HASH).then_some(hash)
    }

    // Popping positional arguments from the back shrinks the window but
    // leaves the keyword hash in its slot, so read it from there.
    fn keyword_value(&self) -> Value {
        let index = self.keyword_index.get();
        if index < 0 {
            return Value::NIL;
        }
        stack_value(index as usize)
    }

    /// The frame's stack start, length, and whether its last value is the
    /// keyword hash.
    pub(crate) fn window(&self) -> (usize, usize, bool) {
        (self.start.get(), self.len.get(), self.keyword_index.get() != -1)
    }
}

#[repr(u32)]
pub(crate) enum ArgTake {
    Empty = 0,
    Positional,
    Keyword,
}

/// Takes the first or last positional argument's stack offset, or reports
/// that the keyword hash (handled by the caller) or nothing comes next.
pub(crate) fn take_arg(cursor: &ArgsCursor, from_front: bool, include_keywords: bool) -> (ArgTake, usize) {
    let keyword_count = usize::from(cursor.keyword_index.get() != -1);
    let len = cursor.len.get();
    if include_keywords && keyword_count != 0 && (!from_front || len == 1) {
        return (ArgTake::Keyword, 0);
    }
    if len <= keyword_count {
        return (ArgTake::Empty, 0);
    }
    let start = cursor.start.get();
    let offset = if from_front {
        cursor.start.set(start.wrapping_add(1));
        start
    } else {
        start.wrapping_add(len.wrapping_sub(keyword_count.wrapping_add(1)))
    };
    cursor.len.set(len.wrapping_sub(1));
    (ArgTake::Positional, offset)
}

pub(crate) fn nat_rust_project_block_args(
    env: crate::env::EnvRef,
    start: usize,
    count: usize,
    min: isize,
    max: isize,
    spread: bool,
    as_method: bool,
    payload: &mut u64,
) -> Status {
    let unpack = !as_method && spread && count == 1;
    let direct_count = if !as_method && !unpack && max >= 0 { count.min(max as usize) } else { count };
    let mut len = direct_count;
    let status = if unpack {
        let input = nat_rust_block_argument_at(start);
        let outcome = destructure_array(env, input).map(|(array, value)| {
            len = array.len();
            value
        });
        write_value_outcome(outcome, payload)
    } else {
        crate::write_value_outcome(nat_rust_materialize_block_args(start, direct_count), payload)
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
    let array = Value::from_bits(*payload);
    nat_rust_resize_block_args(env, array, target, payload)
}

// Keep these layouts in sync with the keyword bridge in args.cpp.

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

/// # Safety
///
/// `list` points to `len` readable symbol pointers.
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
pub(crate) unsafe fn nat_rust_keyword_declared(key: Value, names: &KeywordNames) -> bool {
    unsafe {
        keyword_list_contains(key, names.required, names.required_len) || keyword_list_contains(key, names.optional, names.optional_len)
    }
}

// The keys of a keyword Hash, as an Array.
fn hash_keys(env: crate::env::EnvRef, hash: Value) -> RubyResult<Gc<ArrayObject>> {
    let keys = crate::send_with_arguments(env, hash, c"keys", &[])?;
    match Gc::<ArrayObject>::from_value(keys) {
        Some(keys) => Ok(keys),
        None => crate::abort(),
    }
}

/// `**rest`: a new Hash of the keyword arguments other than `excluded`.
///
/// # Safety
///
/// `kwargs` is nil or a live Hash, and the exclusion list holds live symbols.
pub(crate) unsafe fn nat_rust_keyword_rest(
    env: crate::env::EnvRef,
    kwargs: Value,
    excluded: *const *mut c_void,
    excluded_len: usize,
) -> RubyResult<Value> {
    let outcome = (|| {
        let result = crate::hash_object::create_hash()?;
        if kwargs.is_nil() {
            return Ok(result);
        }
        let keys = hash_keys(env, kwargs)?;
        let mut index = 0;
        while let Some(key) = keys.get(index) {
            index = index.wrapping_add(1);
            if unsafe { keyword_list_contains(key, excluded, excluded_len) } {
                continue;
            }
            if let Some(value) = crate::hash_object::table_lookup(env, kwargs, key, false)? {
                crate::hash_object::store_entry(env, result, key, value)?;
            }
        }
        Ok(result)
    })();
    outcome
}

/// Checks keyword arguments against the declared names, raising MRI's
/// ArgumentError for missing, unknown, or forbidden keywords.
///
/// # Safety
///
/// `kwargs` is nil or a live Hash. The rest tag is an Args::KeywordRestType.
pub(crate) unsafe fn nat_rust_check_keyword_args(
    env: crate::env::EnvRef,
    kwargs: Value,
    names: &KeywordNames,
    rest: core::ffi::c_int,
) -> RubyResult<u64> {
    const REST_PRESENT: core::ffi::c_int = 1;
    const REST_FORBIDDEN: core::ffi::c_int = 2;
    use crate::errors::{raise, Part};
    let outcome = (|| {
        let (invalid, invalid_array) = Gc::<ArrayObject>::create(0)?;
        let push = |value: Value| {
            crate::array_object::collect_array_element(invalid_array, value);
            Ok(())
        };
        let mut index = 0usize;
        while index < names.required_len {
            let name = Value::from_bits(unsafe { names.required.wrapping_add(index).read() } as u64);
            let present = !kwargs.is_nil() && crate::hash_object::table_lookup(env, kwargs, name, false)?.is_some();
            if !present {
                push(name)?;
            }
            index = index.wrapping_add(1);
        }
        let kind: &[u8] = if invalid.len() > 0 {
            b"missing"
        } else {
            let has_entries = !kwargs.is_nil() && hash_keys(env, kwargs)?.len() > 0;
            if rest == REST_PRESENT || !has_entries {
                return Ok(0);
            }
            if rest == REST_FORBIDDEN {
                return raise(env, c"ArgumentError", &[Part::Text(b"no keywords accepted")]);
            }
            let keys = hash_keys(env, kwargs)?;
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
        let message =
            crate::errors::message(env, &[Part::Text(kind), Part::Text(if invalid.len() == 1 { b" keyword: " } else { b" keywords: " })])?;
        let mut index = 0;
        while let Some(name) = invalid.get(index) {
            if index > 0 {
                crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c", ")?])?;
            }
            let inspected = crate::send_with_arguments(env, name, c"inspect", &[])?;
            crate::send_with_arguments(env, message, c"<<", &[inspected])?;
            index = index.wrapping_add(1);
        }
        raise(env, c"ArgumentError", &[Part::Display(message)])
    })();
    outcome
}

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
        Self { kind: ArgsSourceKind::Tagged, data: values.as_ptr().cast(), offset: 0 }
    }
}

/// # Safety
///
/// The caller holds the GC lock on worker threads or when copying from an
/// Array. The stack and source stay live and describe initialized values.
unsafe fn nat_rust_append_arguments(stack: *mut ArrayStorage, source: &ArgsSource, count: usize) {
    match source.kind {
        ArgsSourceKind::Tagged => unsafe { append_values(stack, source.data.cast(), count) },
        ArgsSourceKind::Array => {
            let array = Value::from_bits(source.data as u64);
            if let Some(array) = Gc::<ArrayObject>::from_value(array) {
                unsafe { array.copy_arguments_to(stack, count) };
            }
        }
        ArgsSourceKind::Stack => unsafe {
            (*stack).append_from(None, source.offset, count);
        },
        ArgsSourceKind::PrefixedStack => unsafe {
            let prefix = source.data.cast::<Value>().read();
            (*stack).push(prefix);
            (*stack).append_from(None, source.offset, count.wrapping_sub(1));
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
    /// A copy of `args`'s window, after `prefix` if given. The copy must be
    /// dropped on the current fiber before the original.
    pub(crate) fn copy_window(args: &NativeArgs, prefix: Option<Value>) -> RubyResult<Self> {
        let (offset, len, has_keywords) = args.window();
        Self::copy_stack_window(offset, len, has_keywords, prefix)
    }

    /// The first argument and a copy of the rest. Drop the copy on the
    /// current fiber before the original frame.
    pub(crate) fn split_first(args: &NativeArgs) -> RubyResult<Option<(Value, Self)>> {
        let (offset, len, has_keywords) = args.window();
        if len == 0 {
            return Ok(None);
        }
        let tail = Self::copy_stack_window(offset.wrapping_add(1), len.wrapping_sub(1), has_keywords && len > 1, None)?;
        Ok(Some((args.value(0), tail)))
    }

    fn copy_stack_window(offset: usize, len: usize, has_keywords: bool, prefix: Option<Value>) -> RubyResult<Self> {
        let source = if let Some(first) = prefix.as_ref() {
            ArgsSource { kind: ArgsSourceKind::PrefixedStack, data: (first as *const Value).cast(), offset }
        } else {
            ArgsSource { kind: ArgsSourceKind::Stack, data: core::ptr::null(), offset }
        };
        unsafe { Self::push(&source, len.wrapping_add(usize::from(prefix.is_some())), has_keywords) }
    }

    /// # Safety
    ///
    /// The caller supplies a live fiber and the source must contain at least
    /// len initialized values.
    /// The frame must be dropped on the same fiber, in stack order.
    pub(crate) unsafe fn push(source: &ArgsSource, len: usize, has_keywords: bool) -> RubyResult<Self> {
        let stack = nat_rust_current_arg_stack();
        let start = unsafe { (*stack).len() };
        let len = if len == 0 {
            0
        } else {
            // Only the main thread collects. A thread-owned copy can grow
            // the buffer without allocating on the Ruby heap.
            let _lock = (matches!(source.kind, ArgsSourceKind::Array)
                || !crate::thread_object::is_main_thread(crate::thread_object::current_thread_value()))
            .then(crate::gc::GcLock::new);
            unsafe { nat_rust_append_arguments(stack, source, len) };
            // An Array source may have shrunk; the frame holds what was copied.
            unsafe { (*stack).len() }.wrapping_sub(start).min(len)
        };
        Ok(Self { start, len, has_keywords, _local: PhantomData })
    }

    /// A frame holding `values`.
    pub(crate) fn push_values(values: &[Value], has_keywords: bool) -> RubyResult<Self> {
        unsafe { Self::push(&ArgsSource::tagged(values), values.len(), has_keywords) }
    }

    /// A frame holding the elements of `array` (none if it isn't an Array).
    pub(crate) fn push_array(array: Value, has_keywords: bool) -> RubyResult<Self> {
        let len = Gc::<ArrayObject>::from_value(array).map_or(0, |array| array.len());
        unsafe { Self::push(&ArgsSource::array(array), len, has_keywords) }
    }

    /// A positional frame for a ruby2_keywords method, with a marked copy
    /// of the passed keyword hash as the last argument.
    pub(crate) fn with_marked_keywords(env: crate::env::EnvRef, args: &NativeArgs, hash: Value) -> RubyResult<Self> {
        let hash = crate::hash_object::ruby2_keywords_hash(env, hash)?;
        let (start, len, _) = args.window();
        let mut frame = Self::copy_stack_window(start, len, false, None)?;
        frame.replace_last(hash);
        Ok(frame)
    }

    /// A marked hash at the end of splatted arguments becomes keywords.
    pub(crate) fn promote_splat_keywords(&mut self, env: crate::env::EnvRef) -> RubyResult<()> {
        if self.len > 0 {
            let hash = stack_value(self.last_offset());
            if crate::hash_object::is_ruby2_keywords_hash(hash) {
                self.replace_last(crate::hash_object::copy_hash(env, hash)?);
                self.has_keywords = true;
            }
        }
        Ok(())
    }

    fn last_offset(&self) -> usize {
        self.start.wrapping_add(self.len).wrapping_sub(1)
    }

    fn replace_last(&mut self, value: Value) {
        let _lock = crate::gc::GcLock::new();
        unsafe { (*nat_rust_current_arg_stack()).set(self.last_offset(), value) };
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
        if self.len != 0 {
            unsafe { nat_rust_pop_args(self.start) };
        }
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
    env: crate::env::EnvRef,
    count: usize,
    min: usize,
    max: usize,
    keywords_len: usize,
    keyword: &dyn Fn(usize) -> RubyResult<Value>,
) -> RubyResult<()> {
    use crate::errors::Part;
    if nat_rust_argc_matches(count, min, max) {
        return Ok(());
    }
    let given = Value::from_nonnegative_fixnum(count);
    let low = Value::from_nonnegative_fixnum(min);
    let message = crate::errors::message(
        env,
        &[Part::Text(b"wrong number of arguments (given "), Part::Display(given), Part::Text(b", expected "), Part::Display(low)],
    )?;
    let append = |text: Value| crate::send_with_arguments(env, message, c"<<", &[text]).map(|_| ());
    if max == usize::MAX {
        append(crate::format_start(c"+")?)?;
    } else if max != min {
        append(crate::format_start(c"..")?)?;
        append(crate::send_with_arguments(env, Value::from_nonnegative_fixnum(max), c"to_s", &[])?)?;
    }
    if keywords_len > 0 {
        append(crate::format_start(if keywords_len == 1 { c"; required keyword: " } else { c"; required keywords: " })?)?;
        let mut index = 0;
        while index < keywords_len {
            if index > 0 {
                append(crate::format_start(c", ")?)?;
            }
            append(keyword(index)?)?;
            index = index.wrapping_add(1);
        }
    }
    append(crate::format_start(c")")?)?;
    crate::errors::raise(env, c"ArgumentError", &[Part::Display(message)])
}

/// [`check_argc`] with the keyword names as TM::Strings.
///
/// # Safety
///
/// `keywords` points at `keywords_len` live TM::Strings.
pub(crate) unsafe fn nat_rust_check_argc(
    env: crate::env::EnvRef,
    count: usize,
    min: usize,
    max: usize,
    keywords: *const NativeString,
    keywords_len: usize,
) -> RubyResult<u64> {
    let keyword = |index: usize| {
        let name = unsafe { &*keywords.add(index) };
        unsafe { crate::string_object::string_from_bytes(name.bytes, name.length, crate::string_object::utf8_encoding()) }
    };
    let outcome = check_argc(env, count, min, max, keywords_len, &keyword).map(|_| 0);
    outcome
}

extern "C" {
    #[link_name = "nat_rust_current_arg_stack"]
    fn current_arg_stack() -> *mut c_void;
}

/// The current fiber's argument stack.
pub(crate) fn nat_rust_current_arg_stack() -> *mut crate::array_storage::ArrayStorage {
    unsafe { current_arg_stack() }.cast()
}

fn nat_rust_block_argument_at(index: usize) -> Value {
    unsafe { (*nat_rust_current_arg_stack()).get(index).unwrap_or(Value::NIL) }
}

// A new Array of `count` arguments starting at `start` on the argument stack.
fn nat_rust_materialize_block_args(start: usize, count: usize) -> RubyResult<Value> {
    let outcome = Gc::<ArrayObject>::create(count).map(|(handle, array)| {
        let stack = unsafe { &*nat_rust_current_arg_stack() };
        let _lock = crate::gc::GcLock::new();
        let mut index = 0;
        while index < count {
            handle.push(stack.get(start.wrapping_add(index)).unwrap_or(Value::NIL));
            index = index.wrapping_add(1);
        }
        array
    });
    outcome
}

// Truncates the block's argument Array to `target`, or pads it with nil.
fn nat_rust_resize_block_args(_env: crate::env::EnvRef, array: Value, target: usize, payload: &mut u64) -> Status {
    let Some(handle) = Gc::<ArrayObject>::from_value(array) else { return Status::Ok };
    let _lock = crate::gc::GcLock::new();
    if target < handle.len() {
        let mut kept = 0usize;
        unsafe {
            handle.retain(|_| {
                kept = kept.wrapping_add(1);
                kept <= target
            })
        };
    }
    while handle.len() < target {
        handle.push(Value::NIL);
    }
    *payload = array.to_bits();
    Status::Ok
}

/// Drops the argument stack back to `start`.
///
/// # Safety
///
/// The current fiber's argument stack must be live.
pub(crate) unsafe fn nat_rust_pop_args(start: usize) {
    unsafe { (*nat_rust_current_arg_stack()).truncate(start) };
}

/// Removes and returns the first or last argument of a frame, or nil when it
/// has none.
pub(crate) fn take_argument(cursor: &ArgsCursor, from_front: bool, include_keywords: bool) -> Value {
    match take_arg(cursor, from_front, include_keywords) {
        (ArgTake::Keyword, _) => {
            let hash = cursor.keyword_value();
            cursor.remove_keyword();
            hash
        }
        (ArgTake::Positional, index) => stack_value(index),
        (ArgTake::Empty, _) => Value::NIL,
    }
}
