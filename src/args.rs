use crate::object::Gc;
use crate::{
    array_object::{destructure_array, ArrayObject},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::c_void;

// Read the active Ruby thread and fiber stack together, before borrowing
// either. No Ruby call or fiber switch can occur between this and the copy.
#[repr(C)]
struct ArgumentContext {
    thread: *mut c_void,
    stack: *mut c_void,
}

extern "C" {
    fn nat_rust_argument_context() -> ArgumentContext;
}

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
        stack_value(self.cursor.start.get().saturating_add(index))
    }

    /// The arguments as a new Array, with the keyword hash when `keywords`.
    pub(crate) fn to_array(&self, keywords: bool) -> RubyResult<Value> {
        let size = self.cursor.size(keywords);
        let start = self.cursor.start.get();
        nat_rust_materialize_block_args(start, size)
    }

    /// Removes and returns the first argument, keyword hash included.
    pub(crate) fn shift(&self) -> Value {
        take_argument(&self.cursor, true, true)
    }

    /// Drops a trailing empty keyword hash.
    #[inline]
    pub(crate) fn drop_empty_keywords(&self) {
        let cursor = &self.cursor;
        if cursor.keyword_index.get() == -1 || cursor.len.get() == 0 {
            return;
        }
        self.check_empty_keywords();
    }

    #[inline(never)]
    fn check_empty_keywords(&self) {
        let cursor = &self.cursor;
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
        let input = stack_value(start);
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

fn keyword_list_contains(key: Value, names: &[Value]) -> bool {
    names.iter().any(|name| name.to_bits() == key.to_bits())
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
pub(crate) fn keyword_rest(env: crate::env::EnvRef, kwargs: Value, excluded: &[Value]) -> RubyResult<Value> {
    let outcome = (|| {
        let result = crate::hash_object::create_hash()?;
        if kwargs.is_nil() {
            return Ok(result);
        }
        let keys = hash_keys(env, kwargs)?;
        let mut index = 0;
        while let Some(key) = keys.get(index) {
            index = index.wrapping_add(1);
            if keyword_list_contains(key, excluded) {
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
pub(crate) fn check_keyword_args(
    env: crate::env::EnvRef,
    kwargs: Value,
    required: &[Value],
    optional: &[Value],
    rest: core::ffi::c_int,
) -> RubyResult<u64> {
    const REST_PRESENT: core::ffi::c_int = 1;
    const REST_FORBIDDEN: core::ffi::c_int = 2;
    // Like MRI's passed keyword list, check small calls by Symbol
    // identity without allocating a keys Array or an error accumulator.
    if kwargs.is_nil() {
        if required.is_empty() {
            return Ok(0);
        }
    } else {
        let mut keys = [Value::NIL; crate::hash_object::SMALL_HASH_LIMIT];
        if let Some(len) = crate::hash_object::small_entries(kwargs, true, &mut keys) {
            let keys = &keys[..len];
            if required.iter().all(|&name| keyword_list_contains(name, keys))
                && (rest == REST_PRESENT
                    || keys.is_empty()
                    || (rest != REST_FORBIDDEN
                        && keys.iter().all(|&name| keyword_list_contains(name, required) || keyword_list_contains(name, optional))))
            {
                return Ok(0);
            }
        }
    }
    use crate::errors::{raise, Part};
    let outcome = (|| {
        let (invalid, invalid_array) = Gc::<ArrayObject>::create(0)?;
        let push = |value: Value| -> RubyResult<()> {
            crate::array_object::collect_array_element(invalid_array, value);
            Ok(())
        };
        for &name in required {
            let present = !kwargs.is_nil() && crate::hash_object::table_lookup(env, kwargs, name, false)?.is_some();
            if !present {
                push(name)?;
            }
        }
        let kind: &[u8] = if invalid.len() > 0 {
            b"missing"
        } else {
            if rest == REST_PRESENT || kwargs.is_nil() || crate::hash_object::hash_len(kwargs) == 0 {
                return Ok(0);
            }
            if rest == REST_FORBIDDEN {
                return raise(env, c"ArgumentError", &[Part::Text(b"no keywords accepted")]);
            }
            let keys = hash_keys(env, kwargs)?;
            let mut index = 0;
            while let Some(key) = keys.get(index) {
                if !keyword_list_contains(key, required) && !keyword_list_contains(key, optional) {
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

/// Arguments live in a separate buffer, a Ruby Array, or a window of the
/// current stack. Only offsets survive relocation of the stack itself.
pub(crate) enum ArgsSource<'a> {
    Values(&'a [Value]),
    Array { array: Value, count: usize },
    Stack { offset: usize, count: usize, prefix: Option<Value> },
    ArrayThenStack { array: Value, offset: usize, count: usize },
}

impl<'a> ArgsSource<'a> {
    pub(crate) fn array(array: Value) -> Self {
        let count = Gc::<ArrayObject>::from_value(array).map_or(0, |array| array.len());
        Self::Array { array, count }
    }

    pub(crate) fn stack(offset: usize, count: usize) -> Self {
        Self::Stack { offset, count, prefix: None }
    }

    pub(crate) fn forwarded(args: &NativeArgs, prefix: Value) -> (Self, bool) {
        let (offset, count, has_keywords) = args.window();
        let source = if prefix.is_nil() { Self::stack(offset, count) } else { Self::ArrayThenStack { array: prefix, offset, count } };
        (source, has_keywords)
    }
}

/// Owns a frame on the current fiber's argument stack.
pub(crate) struct Args {
    start: usize,
    len: usize,
    has_keywords: bool,
    // A non-empty frame must be dropped on its original fiber. Its stack
    // descriptor stays in the fiber even when the value buffer grows.
    stack: *mut crate::array_storage::ArrayStorage,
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
        Self::push(ArgsSource::Stack { offset, count: len, prefix }, has_keywords)
    }

    /// Drop the frame on the same fiber, in stack order.
    #[inline(always)]
    pub(crate) fn push(source: ArgsSource<'_>, has_keywords: bool) -> RubyResult<Self> {
        // An empty positional call owns no slots and can use any valid
        // offset. It never needs a current stack, even when forwarded.
        if matches!(source, ArgsSource::Values([])) && !has_keywords {
            return Ok(Self { start: 0, len: 0, has_keywords: false, stack: core::ptr::null_mut() });
        }
        let ArgumentContext { thread, stack } = unsafe { nat_rust_argument_context() };
        let thread = Value::from_bits(thread as u64);
        let stack = stack.cast::<crate::array_storage::ArrayStorage>();
        let start = unsafe { (*stack).len() };
        // No callbacks or fiber switches while the stack is borrowed.
        // An Array can shrink between the length check and the copy.
        let len = match source {
            ArgsSource::Array { array, count } if count != 0 => {
                Gc::<ArrayObject>::from_value(array).map_or(0, |array| array.push_arguments(count))
            }
            ArgsSource::Values(values) if !values.is_empty() => {
                crate::thread_object::edit_arguments(thread, || unsafe { (*stack).extend_from_slice(values) });
                values.len()
            }
            ArgsSource::Stack { offset, count, prefix } if count != 0 || prefix.is_some() => {
                crate::thread_object::edit_arguments(thread, || {
                    let stack = unsafe { &mut *stack };
                    if let Some(value) = prefix {
                        stack.push(value);
                    }
                    stack.append_from(None, offset, count);
                    stack.len().wrapping_sub(start)
                })
            }
            ArgsSource::ArrayThenStack { array, offset, count } => {
                if let Some(array) = Gc::<ArrayObject>::from_value(array) {
                    array.push_arguments(usize::MAX);
                }
                crate::thread_object::edit_arguments(thread, || unsafe {
                    (*stack).append_from(None, offset, count);
                    (*stack).len().wrapping_sub(start)
                })
            }
            _ => 0,
        };
        Ok(Self { start, len, has_keywords, stack })
    }

    pub(crate) fn push_values(values: &[Value], has_keywords: bool) -> RubyResult<Self> {
        Self::push(ArgsSource::Values(values), has_keywords)
    }

    pub(crate) fn push_array(array: Value, has_keywords: bool) -> RubyResult<Self> {
        Self::push(ArgsSource::array(array), has_keywords)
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
        if let Some(hash) = self.last() {
            if crate::hash_object::is_ruby2_keywords_hash(hash) {
                self.replace_last(crate::hash_object::copy_hash(env, hash)?);
                self.has_keywords = true;
            }
        }
        Ok(())
    }

    pub(crate) fn last(&self) -> Option<Value> {
        (self.len != 0).then(|| unsafe { (*self.stack).get(self.last_offset()).unwrap_or(Value::NIL) })
    }

    fn last_offset(&self) -> usize {
        self.start.wrapping_add(self.len).wrapping_sub(1)
    }

    fn replace_last(&mut self, value: Value) {
        let thread = crate::thread_object::current_thread_value();
        crate::thread_object::edit_arguments(thread, || unsafe { (*self.stack).set(self.last_offset(), value) });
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
            unsafe { (*self.stack).truncate(self.start) };
        }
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

pub(crate) fn check_positional_argc(env: crate::env::EnvRef, count: usize, min: usize, max: usize) -> RubyResult<()> {
    check_argc(env, count, min, max, 0, &|_| Ok(Value::NIL))
}

extern "C" {
    #[link_name = "nat_rust_current_arg_stack"]
    fn current_arg_stack() -> *mut c_void;
}

/// The current fiber's argument stack.
pub(crate) fn nat_rust_current_arg_stack() -> *mut crate::array_storage::ArrayStorage {
    unsafe { current_arg_stack() }.cast()
}

// A new Array of `count` arguments starting at `start` on the argument stack.
fn nat_rust_materialize_block_args(start: usize, count: usize) -> RubyResult<Value> {
    let stack = unsafe { &*nat_rust_current_arg_stack() };
    let values = stack.as_slice().get(start..).unwrap_or_default();
    let array = Gc::<ArrayObject>::from_values(&values[..count.min(values.len())])?;
    if count > values.len() {
        Gc::<ArrayObject>::from_value(array).unwrap_or_else(|| crate::abort()).resize(count, Value::NIL);
    }
    Ok(array)
}

// Truncates the block's argument Array to `target`, or pads it with nil.
fn nat_rust_resize_block_args(_env: crate::env::EnvRef, array: Value, target: usize, payload: &mut u64) -> Status {
    let Some(handle) = Gc::<ArrayObject>::from_value(array) else { return Status::Ok };
    handle.resize(target, Value::NIL);
    *payload = array.to_bits();
    Status::Ok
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
