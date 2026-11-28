use crate::{
    array_object::{append_splat, case_equal, destructure_array},
    env::ExceptionScope, exception_object::matches_jump, once_cache::{OnceCache, OnceGuard},
    read_outcome, read_value_outcome, write_value_outcome, RubyExit, RubyResult,
    Status, Value,
};
use core::ffi::{c_char, c_void};
use core::ptr::null_mut;

type Callback = unsafe extern "C" fn(
    *mut c_void,
    Value,
    *mut c_void,
    *mut c_void,
    *mut u64,
    *mut c_void,
    *mut u64,
) -> Status;

type LoadedFile = unsafe extern "C" fn(
    *mut c_void, Value, *mut c_void, *mut c_void, *mut u64,
) -> Status;

/// # Safety
///
/// The environment and values must stay live across dispatch. The destination
/// is a compiler-owned Array and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_append_splat(
    env: *mut c_void, destination: Value, input: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = append_splat(env, destination, input, native_exception).map(|_| Value::NIL);
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment and input must stay live across conversion and both outcome
/// slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_destructure_array(
    env: *mut c_void, input: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = destructure_array(env, input, native_exception).map(|(_, array)| array);
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, input, and pattern must stay live across dispatch and both
/// outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_case_equal(
    env: *mut c_void, input: Value, pattern: Value, splat: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(case_equal(env, input, pattern, splat, native_exception), payload) }
}


unsafe fn is_file_return(exit: &RubyExit, point: i64) -> bool {
    matches!(*exit, RubyExit::Exception(exception) if unsafe { matches_jump(exception, point) })
}

/// # Safety
///
/// The bridge supplies a live environment, path, file body, and outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_load_file(
    env: *mut c_void, path: *const c_char, body: LoadedFile, require_once: bool, return_point: i64,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut filename = null_mut();
        let mut detail = 0;
        let status = unsafe {
            prepare_load(env, path, require_once, &mut filename, native_exception, &mut detail)
        };
        if !read_value_outcome(status, detail)?.is_truthy() {
            return Ok(Value::from_bool(false));
        }

        unsafe { payload.write(Value::NIL.to_bits()) };
        let status = unsafe { execute_loaded_file(env, path, body, payload) };
        match read_outcome(status, unsafe { *payload }) {
            Ok(_) => Ok(Value::from_bool(true)),
            Err(exit) if unsafe { is_file_return(&exit, return_point) } => Ok(Value::from_bool(true)),
            Err(exit) => {
                if require_once {
                    // Leave the original exit in the caller's GC-visible slot during rollback.
                    let status = unsafe {
                        cancel_loaded_file(env, filename, native_exception, &mut detail)
                    };
                    read_outcome(status, detail)?;
                }
                Err(exit)
            }
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Keep these values in sync with the LLVM switch and C++ bridge.
#[repr(u64)]
pub(crate) enum LoopBranch {
    Continue = 0,
    Break = 1,
    Next = 2,
    Redo = 3,
}

/// # Safety
///
/// The bridge supplies a live Ruby exception for the duration of the call.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_loop_branch(
    exception: u64,
    break_point: i64,
    next_point: i64,
    redo_point: i64,
) -> LoopBranch {
    if unsafe { matches_jump(exception, break_point) } {
        LoopBranch::Break
    } else if unsafe { matches_jump(exception, next_point) } {
        LoopBranch::Next
    } else if unsafe { matches_jump(exception, redo_point) } {
        LoopBranch::Redo
    } else {
        LoopBranch::Continue
    }
}

// All handles are supplied by the LLVM bridge and remain valid until it returns.
struct Region {
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    frame: *mut u64,
    native_exception: *mut c_void,
}

#[no_mangle]
unsafe extern "C" fn nat_rust_once_region(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, slot: *mut *mut OnceCache,
    body: Callback, frame: *mut u64, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut guard = unsafe { OnceGuard::acquire(env, slot, native_exception) }?;
        if let Some(value) = guard.value {
            return Ok(value);
        }
        let region = Region { env, receiver, args, block, frame, native_exception };
        unsafe { payload.write(Value::NIL.to_bits()) };
        let value = region.call(body, 0, unsafe { &mut *payload })?;
        guard.value = Some(value);
        Ok(value)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

impl Region {
    fn call(&self, callback: Callback, exception: u64, payload: &mut u64) -> RubyResult<Value> {
        let status = unsafe {
            nat_rust_call_region(
                self.env,
                self.receiver,
                self.args,
                self.block,
                callback,
                self.frame,
                exception,
                self.native_exception,
                payload,
            )
        };
        read_value_outcome(status, *payload)
    }

    fn enter_exception(&self, exception: u64, in_ensure: bool) -> ExceptionScope {
        unsafe { ExceptionScope::enter(self.env, exception, in_ensure) }
    }

    fn rescue(
        &self,
        body: Callback,
        handler: Callback,
        retry_point: i64,
        payload: &mut u64,
    ) -> RubyResult<Value> {
        loop {
            let exception = match self.call(body, 0, payload) {
                Ok(value) => {
                    crate::global_env::set_rescued(false);
                    return Ok(value);
                }
                Err(RubyExit::Exception(exception)) => exception,
                Err(exit) => return Err(exit),
            };

            let _scope = self.enter_exception(exception, false);
            match self.call(handler, exception, payload) {
                Ok(value) => {
                    crate::global_env::set_rescued(true);
                    return Ok(value);
                }
                Err(RubyExit::Exception(jump))
                    if unsafe { matches_jump(jump, retry_point) } =>
                {
                    continue;
                }
                Err(exit) => return Err(exit),
            }
        }
    }

    fn ensure(&self, body: Callback, handler: Callback, payload: &mut u64) -> RubyResult<Value> {
        let pending = match self.call(body, 0, payload) {
            Ok(value) => {
                // LLVM runs the normal-completion copy of ensure.
                crate::global_env::set_rescued(false);
                return Ok(value);
            }
            Err(exit) => exit,
        };
        let (exception, _scope) = match pending {
            RubyExit::Exception(exception) => (exception, Some(self.enter_exception(exception, true))),
            _ => (0, None),
        };

        // Keep Ruby payloads in the caller's GC-visible slot during cleanup.
        // The native exception slot holds the original exception unless cleanup
        // replaces it with another native exception.
        let mut replacement = 0;
        self.call(handler, exception, &mut replacement)?;
        if exception != 0 {
            crate::global_env::set_rescued(true);
        }
        Err(pending)
    }
}

/// # Safety
///
/// The bridge supplies live runtime handles, a checked LLVM callback, initialized
/// native exception storage, and valid output slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_probe_defined(
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    probe: Callback,
    frame: *mut u64,
    native_exception: *mut c_void,
    payload: *mut u64,
    defined: *mut bool,
) -> Status {
    let region = Region {
        env,
        receiver,
        args,
        block,
        frame,
        native_exception,
    };
    let present = match region.call(probe, 0, unsafe { &mut *payload }) {
        Ok(_) => true,
        Err(RubyExit::Exception(_)) => false,
        Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
    };
    unsafe { defined.write(present) };
    Status::Ok
}

/// # Safety
///
/// The bridge supplies live runtime handles, callbacks matching the checked
/// LLVM ABI, initialized native exception storage and an initialized payload
/// slot owned by this call.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_rescue_region(
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    body: Callback,
    handler: Callback,
    frame: *mut u64,
    retry_point: i64,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let region = Region {
        env,
        receiver,
        args,
        block,
        frame,
        native_exception,
    };
    let outcome = region.rescue(body, handler, retry_point, unsafe { &mut *payload });
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The bridge supplies live runtime handles, callbacks matching the checked
/// LLVM ABI, initialized native exception storage and an initialized payload
/// slot owned by this call.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ensure_region(
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    body: Callback,
    handler: Callback,
    frame: *mut u64,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let region = Region {
        env,
        receiver,
        args,
        block,
        frame,
        native_exception,
    };
    let outcome = region.ensure(body, handler, unsafe { &mut *payload });
    unsafe { write_value_outcome(outcome, payload) }
}

// Compiled code calls these literal constructors without an outcome slot, so
// an allocation failure ends the process.
fn value_or_abort(outcome: RubyResult<Value>) -> u64 {
    extern "C" {
        fn abort() -> !;
        fn write(fd: core::ffi::c_int, buffer: *const c_void, count: usize) -> isize;
    }
    match outcome {
        Ok(value) => value.to_bits(),
        Err(_) => {
            let message = b"[FATAL] failed to allocate a literal\n";
            unsafe { write(2, message.as_ptr().cast(), message.len()) };
            unsafe { abort() }
        }
    }
}

#[no_mangle]
extern "C" fn nat_llvm_float(number: f64) -> u64 {
    value_or_abort(crate::float_object::box_float(number, null_mut()))
}

/// # Safety
///
/// `name` points to `size` readable bytes.
#[no_mangle]
unsafe extern "C" fn nat_llvm_symbol(name: *const u8, size: u64) -> u64 {
    let _lock = crate::gc::GcLock::new();
    let mut payload = 0;
    let status = unsafe { crate::symbol_object::nat_rust_intern_symbol(name, size as usize, null_mut(), null_mut(), &mut payload) };
    value_or_abort(read_value_outcome(status, payload))
}

/// # Safety
///
/// `items` points to `count` values.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array(count: u64, items: *const Value) -> u64 {
    let outcome = (|| {
        let (handle, array) = crate::array_object::ArrayHandle::create(count as usize, null_mut())?;
        let _lock = crate::gc::GcLock::new();
        let mut index = 0;
        while index < count as usize {
            unsafe { handle.push_locked(items.add(index).read()) };
            index = index.wrapping_add(1);
        }
        Ok(array)
    })();
    value_or_abort(outcome)
}

#[no_mangle]
extern "C" fn nat_llvm_object_class() -> u64 {
    const OBJECT_CLASS_INDEX: usize = 9;
    unsafe { (*crate::global_env::global_env_data()).classes[OBJECT_CLASS_INDEX] as u64 }
}

/// # Safety
///
/// `env` is a live frame and `file` a static path string.
#[no_mangle]
unsafe extern "C" fn nat_llvm_set_location(env: *mut c_void, file: *const c_char, line: u64) {
    unsafe { crate::env::set_location(env, file, line as usize) };
}

/// # Safety
///
/// `env` is a live frame.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_llvm_build_vars(env: *mut c_void, count: u64) {
    let references = unsafe { crate::env::nat_rust_env_references(env) }.cast_mut();
    unsafe { (*references).vars = crate::env::nat_rust_allocate_local_variables(count as usize) };
}

// Allocates the local slots before closures capture the environment, so
// copies share one cell even for locals that are still unset.
/// # Safety
///
/// `env` is a live frame.
#[no_mangle]
unsafe extern "C" fn nat_llvm_grow_vars(env: *mut c_void, count: u64) {
    if count == 0 {
        return;
    }
    let index = count.wrapping_sub(1) as usize;
    let _lock = crate::gc::GcLock::new();
    unsafe { crate::env::set_env_variable(env, index, crate::env::env_variable(env, index)) };
}

// Each closure adds a callback environment between the invocation's locals
// and the captured Ruby environment.
unsafe fn llvm_outer(mut env: *mut c_void, mut depth: u64) -> *mut c_void {
    while depth > 0 {
        env = unsafe { crate::env::env_outer(crate::env::env_outer(env)) };
        depth = depth.wrapping_sub(1);
    }
    env
}

/// # Safety
///
/// `env` is a live frame with at least `depth` closure levels.
#[no_mangle]
unsafe extern "C" fn nat_llvm_var_get(env: *mut c_void, depth: u64, index: u64) -> u64 {
    let _lock = crate::gc::GcLock::new();
    unsafe { crate::env::env_variable(llvm_outer(env, depth), index as usize) }.to_bits()
}

/// # Safety
///
/// `env` is a live frame with at least `depth` closure levels.
#[no_mangle]
unsafe extern "C" fn nat_llvm_var_set(env: *mut c_void, depth: u64, index: u64, value: Value) {
    let _lock = crate::gc::GcLock::new();
    unsafe { crate::env::set_env_variable(llvm_outer(env, depth), index as usize, value) };
}

fn arg_stack() -> &'static crate::array_storage::ArrayStorage {
    unsafe { &*crate::args::nat_rust_current_arg_stack() }
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_arg(args: *const crate::args::NativeArgs, index: u64) -> u64 {
    let stack = arg_stack();
    let offset = unsafe { crate::args::nat_rust_argument_offset(&(*args).cursor, stack.len(), index as usize) };
    stack.get(offset).unwrap_or(Value::NIL).to_bits()
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_args_array(args: *const crate::args::NativeArgs, keywords: core::ffi::c_int) -> u64 {
    let cursor = unsafe { &(*args).cursor };
    let outcome = (|| {
        let size = cursor.size(keywords != 0);
        let (handle, array) = crate::array_object::ArrayHandle::create(size, null_mut())?;
        let _lock = crate::gc::GcLock::new();
        let stack = arg_stack();
        let mut index = 0;
        while index < size {
            unsafe { handle.push_locked(stack.get(cursor.start().wrapping_add(index)).unwrap_or(Value::NIL)) };
            index = index.wrapping_add(1);
        }
        Ok(array)
    })();
    value_or_abort(outcome)
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_args_empty(_env: *mut c_void, args: *const crate::args::NativeArgs, keywords: core::ffi::c_int) -> u64 {
    Value::from_bool(unsafe { (*args).cursor.size(keywords != 0) } == 0).to_bits()
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_args_shift(_env: *mut c_void, args: *mut crate::args::NativeArgs, keywords: core::ffi::c_int) -> u64 {
    unsafe { crate::args::take_argument(&mut (*args).cursor, true, keywords != 0) }.to_bits()
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_args_pop(_env: *mut c_void, args: *mut crate::args::NativeArgs, keywords: core::ffi::c_int) -> u64 {
    unsafe { crate::args::take_argument(&mut (*args).cursor, false, keywords != 0) }.to_bits()
}

// The compiler destructures through arrays it allocated itself, so these
// never see a frozen array.
unsafe fn take_compiled_element(array: Value, index: i64) -> u64 {
    let handle = crate::array_object::ArrayHandle::from_value(array);
    let Some(handle) = handle else { return Value::NIL.to_bits() };
    let mut value = Value::NIL;
    let _lock = crate::gc::GcLock::new();
    unsafe { crate::array_storage::nat_rust_array_storage_take_at(handle.storage, index, false, &mut value) };
    value.to_bits()
}

/// # Safety
///
/// `array` is a live Array.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_shift(array: Value) -> u64 {
    unsafe { take_compiled_element(array, 0) }
}

/// # Safety
///
/// `array` is a live Array.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_pop(array: Value) -> u64 {
    unsafe { take_compiled_element(array, -1) }
}

/// # Safety
///
/// `array` is a live Array.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_push(array: Value, value: Value) {
    if let Some(handle) = crate::array_object::ArrayHandle::from_value(array) {
        let _lock = crate::gc::GcLock::new();
        unsafe { handle.push_locked(value) };
    }
}

extern "C" {
    fn nat_rust_rethrow_native_exception(slot: *mut u64) -> !;
}

// Interns a NUL-terminated name the compiler emitted as a Symbol.
unsafe fn intern_c_name(name: *const c_char, ne: *mut c_void) -> RubyResult<Value> {
    let mut payload = 0;
    let status = unsafe { crate::value::nat_rust_intern_method_name(name, ne, &mut payload) };
    read_value_outcome(status, payload)
}

/// Runs an operation that writes its own status and payload, rethrowing a
/// native C++ exception as [`checked`] does.
fn checked_status(operation: impl FnOnce(*mut c_void) -> Status) -> Status {
    // A zeroed std::exception_ptr is empty.
    let mut native_exception: u64 = 0;
    let status = operation(core::ptr::addr_of_mut!(native_exception).cast());
    if matches!(status, Status::NativeException) {
        unsafe { nat_rust_rethrow_native_exception(&mut native_exception) };
    }
    status
}

/// Runs an operation for compiled code and writes its outcome: a value, or a
/// Ruby exit for the caller to branch on. A native C++ exception is
/// rethrown, since compiled code still unwinds those.
fn checked(payload: *mut u64, operation: impl FnOnce(*mut c_void) -> RubyResult<Value>) -> Status {
    // A zeroed std::exception_ptr is empty.
    let mut native_exception: u64 = 0;
    let outcome = operation(core::ptr::addr_of_mut!(native_exception).cast());
    if matches!(outcome, Err(RubyExit::NativeException)) {
        unsafe { nat_rust_rethrow_native_exception(&mut native_exception) };
    }
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// `env` is a live frame, `name` a NUL-terminated global name, and `payload`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_global_get_checked(env: *mut c_void, name: *const c_char, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let name = unsafe { intern_c_name(name, ne) }?;
        crate::global_env::read_global_variable(env, name, ne)
    })
}

/// # Safety
///
/// `env` is a live frame, `name` a NUL-terminated global name, and `payload`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_global_set_checked(env: *mut c_void, name: *const c_char, value: Value, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let name = unsafe { intern_c_name(name, ne) }?;
        crate::global_env::write_global_variable(env, name, value, ne)
    })
}

// Hash, range, and string literals, and the hash operations keyword
// arguments compile to.

/// # Safety
///
/// `items` points to `count` values (keys and values alternating) and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_checked(env: *mut c_void, count: u64, items: *const Value, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let hash = crate::hash_object::create_hash(ne)?;
        let mut detail = 0;
        let status = unsafe {
            crate::hash_object::nat_rust_hash_construct_words(env, hash.to_bits() as *mut c_void, items, count as usize, ne, &mut detail)
        };
        crate::read_outcome(status, detail)?;
        Ok(hash)
    })
}

/// # Safety
///
/// `hash` is a live Hash and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_put_checked(env: *mut c_void, hash: Value, key: Value, value: Value, payload: *mut u64) -> Status {
    checked(payload, |ne| crate::hash_object::store_entry(env, hash, key, value, ne).map(|_| Value::NIL))
}

/// Removes the Symbol key `name`, which the compiler checked is present.
///
/// # Safety
///
/// `hash` is a live Hash, `name` NUL-terminated, and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_delete_checked(env: *mut c_void, hash: Value, name: *const c_char, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let key = unsafe { intern_c_name(name, ne) }?;
        Ok(crate::hash_object::lookup_entry(env, hash, key, true, ne)?.unwrap_or(Value::NIL))
    })
}

/// # Safety
///
/// `hash` is a live Hash, `name` NUL-terminated, and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_has_key_checked(env: *mut c_void, hash: Value, name: *const c_char, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let key = unsafe { intern_c_name(name, ne) }?;
        Ok(Value::from_bool(crate::hash_object::lookup_key(env, hash, key, false, ne)?))
    })
}

/// # Safety
///
/// `env` is a live frame and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_range_checked(env: *mut c_void, begin: Value, end: Value, exclude: core::ffi::c_int, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let mut detail = 0;
        let status = unsafe { crate::range_object::nat_rust_new_range(env, begin, end, exclude != 0, ne, &mut detail) };
        read_value_outcome(status, detail)
    })
}

/// Appends an interpolated part, converting it with `to_s`.
///
/// # Safety
///
/// `string` is the String being built and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_string_append_checked(env: *mut c_void, string: Value, part: Value, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let mut detail = 0;
        let status = unsafe { crate::string_object::nat_rust_interpolate_string(env, string.to_bits() as *mut c_void, part, ne, &mut detail) };
        read_value_outcome(status, detail)
    })
}

/// # Safety
///
/// `object` is live and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_dup_object_checked(env: *mut c_void, object: Value, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let mut detail = 0;
        let status = unsafe { crate::object::nat_rust_duplicate_object_cell(env, object, ne, &mut detail) };
        read_value_outcome(status, detail)
    })
}

/// # Safety
///
/// `array` is a live Array.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_empty(array: Value) -> u64 {
    let empty = crate::array_object::ArrayHandle::from_value(array).is_none_or(|handle| handle.len() == 0);
    Value::from_bool(empty).to_bits()
}

/// # Safety
///
/// `env` is a live frame.
#[no_mangle]
unsafe extern "C" fn nat_llvm_last_match(env: *mut c_void) -> u64 {
    unsafe { crate::env::nat_rust_env_last_match(env, null_mut()) }.to_bits()
}

// Argument count and keyword checks at the top of compiled methods.

fn keyword_hash_or_nil(args: *const crate::args::NativeArgs) -> Value {
    unsafe { (*args).cursor.keyword_hash() }.unwrap_or(Value::NIL)
}

/// # Safety
///
/// `args` is the frame's arguments, `names` holds `count` required keyword
/// Symbols, and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_check_args_checked(
    env: *mut c_void, args: *const crate::args::NativeArgs, min: i64, max: i64, keywords: core::ffi::c_int, count: u64,
    names: *const Value, payload: *mut u64,
) -> Status {
    checked(payload, |ne| {
        let given = unsafe { (*args).cursor.size(keywords == 0) };
        let max = if max < 0 { usize::MAX } else { max as usize };
        let keyword = |index: usize| crate::symbol_object::symbol_name(unsafe { names.add(index).read() }.to_bits() as *const c_void, ne);
        crate::args::check_argc(env, given, min as usize, max, count as usize, &keyword, ne).map(|_| Value::NIL)
    })
}

/// # Safety
///
/// `args` is the frame's arguments, the name arrays hold Symbols, and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_check_keywords_checked(
    env: *mut c_void, args: *const crate::args::NativeArgs, required_count: u64, required: *const Value, optional_count: u64,
    optional: *const Value, rest: core::ffi::c_int, payload: *mut u64,
) -> Status {
    checked(payload, |ne| {
        let names = crate::args::KeywordNames::new(required, required_count as usize, optional, optional_count as usize);
        let mut detail = 0;
        let status = unsafe { crate::args::nat_rust_check_keyword_args(env, keyword_hash_or_nil(args), &names, rest, ne, &mut detail) };
        crate::read_outcome(status, detail).map(|_| Value::NIL)
    })
}

/// # Safety
///
/// `args` is the frame's arguments, `name` NUL-terminated, and `payload`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_keyword_get_checked(env: *mut c_void, args: *const crate::args::NativeArgs, name: *const c_char, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let hash = keyword_hash_or_nil(args);
        if hash.is_nil() {
            return Ok(Value::NIL);
        }
        let key = unsafe { intern_c_name(name, ne) }?;
        Ok(crate::hash_object::lookup_entry(env, hash, key, false, ne)?.unwrap_or(Value::NIL))
    })
}

/// # Safety
///
/// `args` is the frame's arguments, `name` NUL-terminated, and `payload`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_keyword_present_checked(env: *mut c_void, args: *const crate::args::NativeArgs, name: *const c_char, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let hash = keyword_hash_or_nil(args);
        if hash.is_nil() {
            return Ok(Value::from_bool(false));
        }
        let key = unsafe { intern_c_name(name, ne) }?;
        Ok(Value::from_bool(crate::hash_object::lookup_key(env, hash, key, false, ne)?))
    })
}

/// # Safety
///
/// `args` is the frame's arguments, `without` holds `count` Symbols, and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_keyword_rest_checked(
    env: *mut c_void, args: *const crate::args::NativeArgs, count: u64, without: *const Value, payload: *mut u64,
) -> Status {
    checked(payload, |ne| {
        let mut detail = 0;
        let status = unsafe { crate::args::nat_rust_keyword_rest(env, keyword_hash_or_nil(args), without.cast(), count as usize, ne, &mut detail) };
        read_value_outcome(status, detail)
    })
}

/// Removes and returns the keyword Hash, or a new empty Hash.
///
/// # Safety
///
/// `args` is the frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_pop_keywords(args: *mut crate::args::NativeArgs) -> u64 {
    let cursor = unsafe { &mut (*args).cursor };
    if let Some(hash) = cursor.keyword_hash() {
        unsafe { crate::args::nat_rust_remove_keyword_arg(cursor) };
        return hash.to_bits();
    }
    value_or_abort(crate::hash_object::create_hash(null_mut()))
}

// `defined?` probes. An undefined result is reported as a plain Exception,
// which the surrounding probe region turns into nil.

fn undefined(env: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    let class = crate::top_level_constant(env, c"Exception", ne)?;
    let exception = crate::exception_object::allocate_exception(class.to_bits() as *mut c_void, Value::NIL, ne)?;
    Err(RubyExit::Exception(exception.to_bits()))
}

/// # Safety
///
/// `receiver` is live, `name` NUL-terminated, and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_method_defined_checked(
    env: *mut c_void, receiver: Value, name: *const c_char, include_all: core::ffi::c_int, payload: *mut u64,
) -> Status {
    checked(payload, |ne| {
        let name = unsafe { intern_c_name(name, ne) }?;
        let hook = unsafe { intern_c_name(c"respond_to?".as_ptr(), ne) }?;
        let mut detail = 0;
        let status = unsafe { crate::value::nat_rust_value_respond_to(env, receiver, name, hook, include_all != 0, ne, &mut detail) };
        if read_value_outcome(status, detail)?.is_truthy() { Ok(Value::NIL) } else { undefined(env, ne) }
    })
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_global_defined_checked(env: *mut c_void, name: *const c_char, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let name = unsafe { intern_c_name(name, ne) }?;
        if crate::global_env::global_variable_defined(env, name, ne)? { Ok(Value::NIL) } else { undefined(env, ne) }
    })
}

/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_check_defined_checked(env: *mut c_void, value: Value, payload: *mut u64) -> Status {
    checked(payload, |ne| if value.is_nil() { undefined(env, ne) } else { Ok(Value::NIL) })
}

/// `alias $new $old`.
///
/// # Safety
///
/// Both names are live Symbols and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_alias_global_checked(env: *mut c_void, new_name: Value, old_name: Value, payload: *mut u64) -> Status {
    checked(payload, |ne| crate::global_env::alias_global_variable(env, new_name, old_name, ne))
}

/// An Integer literal too large for the compiler to emit as a fixnum.
///
/// # Safety
///
/// `digits` is a NUL-terminated decimal number.
#[no_mangle]
unsafe extern "C" fn nat_llvm_integer(digits: *const c_char) -> u64 {
    crate::bignum::Owned::parse(digits, 10).into_value().to_bits()
}

/// Sets `$0` to the program's path at startup.
///
/// # Safety
///
/// `env` is the main frame and `path` NUL-terminated.
#[no_mangle]
unsafe extern "C" fn nat_llvm_set_zero(env: *mut c_void, path: *const c_char) {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    let outcome = (|| {
        let name = unsafe { intern_c_name(c"$0".as_ptr(), null_mut()) }?;
        let value = crate::string_object::string_from_bytes(path.cast(), unsafe { strlen(path) }, crate::string_object::utf8_encoding(), null_mut())?;
        crate::global_env::write_global_variable(env, name, value, null_mut())
    })();
    value_or_abort(outcome);
}

/// A warning the compiler found, printed with `warn` when the program runs.
/// Verbose warnings only print with `-w`.
///
/// # Safety
///
/// `message` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_warn_checked(env: *mut c_void, receiver: Value, message: *const c_char, verbose: core::ffi::c_int, payload: *mut u64) -> Status {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    checked(payload, |ne| {
        if verbose != 0 && !unsafe { (*crate::global_env::global_env_data()).verbose } {
            return Ok(Value::NIL);
        }
        let text = crate::string_object::string_from_bytes(message.cast(), unsafe { strlen(message) }, crate::string_object::utf8_encoding(), ne)?;
        crate::send_with_arguments(env, receiver, c"warn", &[text], ne)
    })
}

/// `-> {}`: makes the literal's Proc a lambda.
///
/// # Safety
///
/// `proc` is the Proc the compiler built for the literal.
#[no_mangle]
unsafe extern "C" fn nat_llvm_lambda(_env: *mut c_void, proc: Value, break_point: i64) -> u64 {
    let block = crate::proc_object::proc_block(proc);
    unsafe { crate::block::nat_rust_block_make_lambda(block) };
    value_or_abort(crate::proc_object::new_proc(block, break_point, null_mut()))
}

/// The frame's block as a Proc, or nil. With `nearest`, the block of the
/// nearest enclosing method.
///
/// # Safety
///
/// `env` is a live frame and `block` null or a live Block.
#[no_mangle]
unsafe extern "C" fn nat_llvm_push_block(env: *mut c_void, block: *mut c_void, nearest: core::ffi::c_int) -> u64 {
    let block = if nearest != 0 { unsafe { crate::env::nat_rust_env_nearest_block(env) } } else { block };
    if block.is_null() {
        return Value::NIL.to_bits();
    }
    value_or_abort(crate::proc_object::new_proc(block, 0, null_mut()))
}

/// A String literal, cached in `cache` when the literal is frozen.
///
/// # Safety
///
/// `bytes` holds `size` bytes, `encoding` names an encoding, `cache` is null
/// or a process-lifetime slot, and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_string_checked(
    env: *mut c_void, bytes: *const c_char, size: u64, encoding: *const c_char, status: core::ffi::c_int, cache: *mut *mut c_void,
    payload: *mut u64,
) -> Status {
    checked(payload, |ne| {
        let _lock = crate::gc::GcLock::new();
        let mut detail = 0;
        let status = unsafe { crate::string_object::nat_rust_load_string_literal(env, bytes, size, encoding, status, cache, ne, &mut detail) };
        read_value_outcome(status, detail)
    })
}

/// A Regexp literal, compiled once into `cache`.
///
/// # Safety
///
/// `bytes` holds `size` bytes, `cache` is a process-lifetime slot, and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_regexp_checked(
    env: *mut c_void, bytes: *const c_char, size: u64, options: core::ffi::c_int, encoding: core::ffi::c_int,
    cache: *mut *mut OnceCache, payload: *mut u64,
) -> Status {
    checked(payload, |ne| {
        let mut detail = 0;
        let status = unsafe { crate::once_cache::nat_rust_cached_regexp(env, bytes, size, options, encoding, cache, ne, &mut detail) };
        read_value_outcome(status, detail)
    })
}

/// An interpolated Regexp literal.
///
/// # Safety
///
/// `source` is a String and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_string_regexp_checked(
    env: *mut c_void, source: Value, options: core::ffi::c_int, encoding: core::ffi::c_int, payload: *mut u64,
) -> Status {
    checked(payload, |ne| crate::regexp_object::interpolated_regexp(env, source, options, encoding, ne))
}

// Instance, class, and constant variables.

unsafe fn compiled_ivar(
    env: *mut c_void, receiver: Value, name: *const c_char, value: Value, operation: crate::instance_variables::IvarOperation, payload: *mut u64,
) -> Status {
    checked_status(|ne| {
        let name = match unsafe { intern_c_name(name, ne) } {
            Ok(name) => name,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        unsafe { crate::instance_variables::nat_rust_access_compiled_ivar(env, receiver, name.to_bits() as *mut c_void, value, operation, ne, payload) }
    })
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_ivar_get_checked(env: *mut c_void, receiver: Value, name: *const c_char, payload: *mut u64) -> Status {
    unsafe { compiled_ivar(env, receiver, name, Value::NIL, crate::instance_variables::IvarOperation::Get, payload) }
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_ivar_set_checked(env: *mut c_void, receiver: Value, name: *const c_char, value: Value, payload: *mut u64) -> Status {
    unsafe { compiled_ivar(env, receiver, name, value, crate::instance_variables::IvarOperation::Set, payload) }
}

/// `defined?(@name)`: nil when set, else the undefined signal.
///
/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_ivar_defined_checked(env: *mut c_void, receiver: Value, name: *const c_char, payload: *mut u64) -> Status {
    let status = unsafe { compiled_ivar(env, receiver, name, Value::NIL, crate::instance_variables::IvarOperation::Defined, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    checked(payload, |ne| {
        if Value::from_bits(unsafe { payload.read() }).is_truthy() { Ok(Value::NIL) } else { undefined(env, ne) }
    })
}

unsafe fn lexical_cvar(env: *mut c_void, name: *const c_char, value: Value, operation: crate::module_object::LexicalClassVariableOperation, payload: *mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    checked_status(|ne| {
        let name = match unsafe { intern_c_name(name, ne) } {
            Ok(name) => name,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let scope = unsafe { crate::env::env_lexical_scope(env) };
        unsafe { crate::module_object::nat_rust_lexical_cvar(env, scope, name.to_bits() as *mut c_void, value, operation, ne, payload) }
    })
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_cvar_get_checked(env: *mut c_void, name: *const c_char, nil_default: core::ffi::c_int, payload: *mut u64) -> Status {
    use crate::module_object::LexicalClassVariableOperation::{Read, ReadOrNil};
    unsafe { lexical_cvar(env, name, Value::NIL, if nil_default != 0 { ReadOrNil } else { Read }, payload) }
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_cvar_set_checked(env: *mut c_void, name: *const c_char, value: Value, payload: *mut u64) -> Status {
    unsafe { lexical_cvar(env, name, value, crate::module_object::LexicalClassVariableOperation::Write, payload) }
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_const_set_checked(
    env: *mut c_void, namespace: Value, name: *const c_char, value: Value, strict: core::ffi::c_int, payload: *mut u64,
) -> Status {
    checked_status(|ne| {
        let name = match unsafe { intern_c_name(name, ne) } {
            Ok(name) => name,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let global = unsafe { &*crate::global_env::global_env_data() };
        let object = Value::from_bits(global.classes[9] as u64);
        let main = Value::from_bits(global.main_obj as u64);
        let scope = unsafe { crate::env::env_lexical_scope(env) };
        unsafe {
            crate::constant::nat_rust_assign_compiled_constant(env, namespace, name.to_bits() as *mut c_void, value, strict != 0, scope, object, main, ne, payload)
        }
    })
}

// Array operations for splats and destructuring, and `case`/`in` matching.

/// # Safety
///
/// `array` is a compiler-owned Array and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_concat_checked(env: *mut c_void, array: Value, other: Value, payload: *mut u64) -> Status {
    checked_status(|ne| unsafe { nat_rust_append_splat(env, array, other, ne, payload) })
}

/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_to_array_checked(env: *mut c_void, value: Value, payload: *mut u64) -> Status {
    checked_status(|ne| unsafe { nat_rust_destructure_array(env, value, ne, payload) })
}

/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_case_equal_checked(env: *mut c_void, value: Value, pattern: Value, splat: core::ffi::c_int, payload: *mut u64) -> Status {
    checked_status(|ne| unsafe { nat_rust_case_equal(env, value, pattern, splat != 0, ne, payload) })
}

// Exception regions. The Rust drivers above run the compiled callbacks.

/// # Safety
///
/// The callbacks and frame are the compiled region's and `payload` is
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_rescue_checked(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, body: Callback, handler: Callback, frame: *mut u64,
    retry_point: i64, payload: *mut u64,
) -> Status {
    checked_status(|ne| unsafe { nat_rust_rescue_region(env, receiver, args, block, body, handler, frame, retry_point, ne, payload) })
}

/// # Safety
///
/// The callbacks and frame are the compiled region's and `payload` is
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_ensure_checked(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, body: Callback, handler: Callback, frame: *mut u64,
    payload: *mut u64,
) -> Status {
    checked_status(|ne| unsafe { nat_rust_ensure_region(env, receiver, args, block, body, handler, frame, ne, payload) })
}

/// # Safety
///
/// `cache` is a process-lifetime slot, the callback and frame are the
/// compiled region's, and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_once_checked(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, cache: *mut *mut OnceCache, body: Callback,
    frame: *mut u64, payload: *mut u64,
) -> Status {
    checked_status(|ne| unsafe { nat_rust_once_region(env, receiver, args, block, cache, body, frame, ne, payload) })
}

/// # Safety
///
/// `exception` is live, `patterns` an Array, and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_match_exception_checked(env: *mut c_void, exception: *mut c_void, patterns: Value, payload: *mut u64) -> Status {
    let status = checked_status(|ne| unsafe { crate::exception_object::nat_rust_match_exception(env, exception, patterns, ne, payload) });
    // A case-equality callback can collect while Rust reads the patterns;
    // keep both on the stack until the match is done.
    core::hint::black_box((exception, patterns));
    status
}

#[no_mangle]
extern "C" fn nat_llvm_rescued() -> u64 {
    Value::from_bool(unsafe { (*crate::global_env::global_env_data()).rescued }).to_bits()
}

/// `defined?(expression)`: the frozen description when the probe succeeds,
/// else nil.
///
/// # Safety
///
/// The callback and frame are the compiled probe's, `kind` is
/// NUL-terminated, and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_is_defined_checked(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, probe: Callback, frame: *mut u64, kind: *const c_char,
    payload: *mut u64,
) -> Status {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    let mut defined = false;
    let status = checked_status(|ne| unsafe { nat_rust_probe_defined(env, receiver, args, block, probe, frame, ne, payload, &mut defined) });
    if !matches!(status, Status::Ok) {
        return status;
    }
    checked(payload, |ne| {
        if !defined {
            return Ok(Value::NIL);
        }
        let description = crate::string_object::string_from_bytes(kind.cast(), unsafe { strlen(kind) }, crate::string_object::utf8_encoding(), ne)?;
        unsafe { crate::object::nat_rust_freeze_value(description) };
        Ok(description)
    })
}

type RustCallable = unsafe extern "C" fn(*mut c_void, Value, *const Value, usize, *mut c_void, *mut u64) -> Status;

/// Calls the Rust function a `__rust_call__` macro names.
///
/// # Safety
///
/// `function` is a `rust_call!` export, `args` holds `argc` values, and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_rust_call_checked(
    env: *mut c_void, receiver: Value, function: RustCallable, args: *const Value, argc: usize, payload: *mut u64,
) -> Status {
    checked_status(|ne| unsafe { function(env, receiver, args, argc, ne, payload) })
}

// Sends and yields from compiled code.

/// The Block a `&value` argument passes: none for nil, the Proc's block, or
/// the block of what `to_proc` returns.
fn block_from_value(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<*mut c_void> {
    use crate::errors::{raise, Part};
    if value.is_nil() {
        return Ok(null_mut());
    }
    let is_proc = |value: Value| unsafe { crate::object::nat_rust_value_type(value) } == crate::object::PROC;
    if is_proc(value) {
        return Ok(crate::proc_object::proc_block(value));
    }
    if !crate::responds_to(env, value, c"to_proc", ne)? {
        return raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), Part::ClassOf(value), Part::Text(b" into Proc")], ne);
    }
    let proc = crate::send_with_arguments(env, value, c"to_proc", &[], ne)?;
    if !is_proc(proc) {
        return raise(
            env,
            c"TypeError",
            &[
                Part::Text(b"can't convert "),
                Part::ClassOf(value),
                Part::Text(b" to Proc ("),
                Part::ClassOf(value),
                Part::Text(b"#to_proc gives "),
                Part::ClassOf(proc),
                Part::Text(b")"),
            ],
            ne,
        );
    }
    Ok(crate::proc_object::proc_block(proc))
}

// Pushes the call's arguments as a frame and sends `name` with them. A
// setter send returns the assigned value, its last argument.
#[allow(clippy::too_many_arguments)]
unsafe fn compiled_send(
    env: *mut c_void, caller: Value, receiver: Value, name: *const c_char, source: crate::args::ArgsSource, count: usize, keywords: bool,
    public_only: bool, block: Value, setter: bool, payload: *mut u64,
) -> Status {
    checked_status(|ne| {
        let prepared = (|| {
            let name = unsafe { intern_c_name(name, ne) }?;
            let block = block_from_value(env, block, ne)?;
            let frame = unsafe { crate::args::Args::push(&source, count, keywords, ne) }?;
            Ok((name, block, frame))
        })();
        let (name, block, frame) = match prepared {
            Ok(parts) => parts,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let assigned = if setter && frame.len() > 0 { arg_stack().get(frame.start().wrapping_add(frame.len()).wrapping_sub(1)) } else { None };
        let profile_start = if crate::native_profiler::nat_rust_profiler_enabled() { Some(crate::native_profiler::nat_rust_profiler_now()) } else { None };
        let mut args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), frame.has_keywords());
        let status = unsafe {
            crate::value::send_from_compiled_code(
                env, receiver, name.to_bits() as *mut c_void, core::ptr::addr_of_mut!(args).cast(), block, public_only, caller, ne, payload,
            )
        };
        if let Some(start) = profile_start {
            let kind = if public_only { crate::native_profiler::EventKind::PublicSend } else { crate::native_profiler::EventKind::Send };
            let arguments = arg_stack().data_pointer().wrapping_add(frame.start());
            unsafe { crate::native_profiler::record_send(kind, receiver, name, arguments, frame.len(), start) };
        }
        if let (Status::Ok, Some(assigned)) = (&status, assigned) {
            unsafe { payload.write(assigned.to_bits()) };
        }
        status
    })
}

/// # Safety
///
/// `argv` holds `argc` values, `name` and `file` are NUL-terminated, and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_send_checked(
    env: *mut c_void, caller: Value, receiver: Value, name: *const c_char, argc: u64, argv: *const Value, public_only: core::ffi::c_int,
    keywords: core::ffi::c_int, file: *const c_char, line: u64, block: Value, payload: *mut u64,
) -> Status {
    unsafe { crate::env::set_location(env, file, line as usize) };
    let source = crate::args::ArgsSource::values(argv);
    unsafe { compiled_send(env, caller, receiver, name, source, argc as usize, keywords != 0, public_only != 0, block, false, payload) }
}

/// A send whose arguments are an Array (a splat) or the method's own
/// arguments (`...`).
///
/// # Safety
///
/// `array` is an Array unless `forwarded` is the frame's arguments, the
/// strings are NUL-terminated, and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_send_dynamic_checked(
    env: *mut c_void, caller: Value, receiver: Value, name: *const c_char, array: Value, forwarded: *const crate::args::NativeArgs,
    public_only: core::ffi::c_int, keywords: core::ffi::c_int, file: *const c_char, line: u64, block: Value, setter: core::ffi::c_int,
    payload: *mut u64,
) -> Status {
    unsafe { crate::env::set_location(env, file, line as usize) };
    let (source, count, keywords) = if forwarded.is_null() {
        let count = crate::array_object::ArrayHandle::from_value(array).map_or(0, |array| array.len());
        (crate::args::ArgsSource::array(array), count, keywords != 0)
    } else {
        let (start, len, has_keywords) = unsafe { (*forwarded).cursor.window() };
        (crate::args::ArgsSource::stack(start), len, has_keywords)
    };
    unsafe { compiled_send(env, caller, receiver, name, source, count, keywords, public_only != 0, block, setter != 0, payload) }
}

unsafe fn compiled_yield(env: *mut c_void, source: crate::args::ArgsSource, count: usize, keywords: bool, payload: *mut u64) -> Status {
    checked_status(|ne| {
        let prepared = (|| {
            let block = unsafe { crate::env::nat_rust_env_nearest_block(env) };
            if block.is_null() {
                return crate::errors::raise(env, c"LocalJumpError", &[crate::errors::Part::Text(b"no block given (yield)")], ne);
            }
            let frame = unsafe { crate::args::Args::push(&source, count, keywords, ne) }?;
            Ok((block, frame))
        })();
        let (block, frame) = match prepared {
            Ok(parts) => parts,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let mut args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), frame.has_keywords());
        unsafe {
            crate::block::nat_rust_run_block_checked(block, env, core::ptr::addr_of_mut!(args).cast(), null_mut(), Value::NIL, false, ne, payload)
        }
    })
}

/// # Safety
///
/// `argv` holds `argc` values and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_yield_checked(env: *mut c_void, argc: u64, argv: *const Value, keywords: core::ffi::c_int, payload: *mut u64) -> Status {
    unsafe { compiled_yield(env, crate::args::ArgsSource::values(argv), argc as usize, keywords != 0, payload) }
}

/// # Safety
///
/// `array` is an Array and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_yield_array_checked(env: *mut c_void, array: Value, keywords: core::ffi::c_int, payload: *mut u64) -> Status {
    let count = crate::array_object::ArrayHandle::from_value(array).map_or(0, |array| array.len());
    unsafe { compiled_yield(env, crate::args::ArgsSource::array(array), count, keywords != 0, payload) }
}

// Constants, block arguments, non-local jumps, and class-level operations.

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_const_checked(
    env: *mut c_void, namespace: Value, receiver: Value, name: *const c_char, strict: core::ffi::c_int, raise: core::ffi::c_int,
    payload: *mut u64,
) -> Status {
    use crate::constant::{LookupMode, MissingConstant};
    checked_status(|ne| {
        let name = match unsafe { intern_c_name(name, ne) } {
            Ok(name) => name,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let global = unsafe { &*crate::global_env::global_env_data() };
        let mode = if strict != 0 { LookupMode::Qualified } else { LookupMode::Lexical };
        let failure = if raise != 0 { MissingConstant::Raise } else { MissingConstant::CallHook };
        let mut present = false;
        unsafe {
            crate::constant::nat_rust_read_compiled_constant(
                env, namespace, receiver, crate::env::env_lexical_scope(env), name.to_bits() as *mut c_void, mode, failure, true,
                global.classes[9], global.classes[1], &mut present, ne, payload,
            )
        }
    })
}

/// A block's parameters from its arguments, splatting a lone Array when
/// the block takes more than one.
///
/// # Safety
///
/// `args` is the block frame's arguments and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_block_args_checked(
    env: *mut c_void, args: *const crate::args::NativeArgs, min: i64, max: i64, autosplat: core::ffi::c_int, keywords: core::ffi::c_int,
    payload: *mut u64,
) -> Status {
    let cursor = unsafe { &(*args).cursor };
    let in_method = !unsafe { crate::env::env_method(env) }.is_null();
    checked_status(|ne| unsafe {
        crate::args::nat_rust_project_block_args(
            env, cursor.start(), cursor.size(keywords != 0), min as isize, max as isize, autosplat != 0, in_method, ne, payload,
        )
    })
}

/// A non-local `return` or `break` to the frame at `point`, as an exception
/// the target frame catches.
///
/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_jump_checked(env: *mut c_void, value: Value, is_return: core::ffi::c_int, point: i64, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        let exception = crate::exception_object::local_jump_error(env, value, is_return != 0, point, ne)?;
        Err(RubyExit::Exception(exception))
    })
}

/// The value a `break` to `point` carries, or the exception re-raised when
/// it targets another frame.
///
/// # Safety
///
/// `exception` is live and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_match_break_checked(env: *mut c_void, exception: u64, point: i64, payload: *mut u64) -> Status {
    checked(payload, |ne| {
        if !unsafe { matches_jump(exception, point) } {
            return unsafe { crate::env::raise_prepared(env, exception, ne) };
        }
        let mut detail = 0;
        let status = unsafe { crate::method::nat_rust_method_exit_value(env, exception, ne, &mut detail) };
        read_value_outcome(status, detail)
    })
}

/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_singleton_class_checked(env: *mut c_void, object: Value, payload: *mut u64) -> Status {
    checked_status(|ne| unsafe { crate::object::nat_rust_singleton_class(env, object, ne, payload) })
}

/// `alias new old` in the current class body or method.
///
/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_alias_checked(env: *mut c_void, receiver: Value, new_name: Value, old_name: Value, payload: *mut u64) -> Status {
    checked_status(|ne| {
        let require_symbol = |name: Value| {
            if unsafe { crate::object::nat_rust_value_type(name) } == crate::object::SYMBOL {
                return Ok(());
            }
            crate::errors::raise(
                env, c"TypeError", &[crate::errors::Part::Text(b"no implicit conversion of "), crate::errors::Part::ClassOf(name), crate::errors::Part::Text(b" into Symbol")], ne,
            )
        };
        let symbols = require_symbol(new_name).and_then(|_| require_symbol(old_name));
        if let Err(exit) = symbols {
            return unsafe { write_value_outcome(Err(exit), payload) };
        }
        let global = unsafe { &*crate::global_env::global_env_data() };
        let main_class = if receiver.to_bits() == global.main_obj as u64 { Value::from_bits(unsafe { crate::object::nat_rust_value_class(receiver) } as u64) } else { Value::NIL };
        let supported = !matches!(unsafe { crate::object::nat_rust_value_type(receiver) }, crate::object::FLOAT | crate::object::SYMBOL | crate::object::INTEGER);
        let instance_eval = unsafe { crate::fiber_object::instance_eval_slot().read() };
        let module_body = crate::module_object::is_module(receiver) && instance_eval.is_null();
        unsafe {
            crate::object::nat_rust_method_alias(
                env, receiver, main_class, supported, module_body, new_name.to_bits() as *mut c_void, old_name.to_bits() as *mut c_void, ne, payload,
            )
        }
    })
}

/// `undef name` in the current class body (or the receiver's class).
///
/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_undef_method_checked(env: *mut c_void, receiver: Value, name: Value, payload: *mut u64) -> Status {
    let owner = if crate::module_object::is_module(receiver) { receiver } else { Value::from_bits(unsafe { crate::object::nat_rust_value_class(receiver) } as u64) };
    checked_status(|ne| unsafe { crate::module_object::nat_rust_module_undefine_method(env, owner, name, ne, payload) })
}

/// Merges a `**other` into the keyword Hash being built.
///
/// # Safety
///
/// `hash` is the Hash being built and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_merge_checked(env: *mut c_void, hash: Value, other: Value, payload: *mut u64) -> Status {
    if other.is_nil() {
        unsafe { payload.write(hash.to_bits()) };
        return Status::Ok;
    }
    checked_status(|ne| {
        let frame = match unsafe { crate::args::Args::push(&crate::args::ArgsSource::values(&other), 1, false, ne) } {
            Ok(frame) => frame,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        unsafe { crate::hash_object::nat_rust_hash_merge(env, null_mut(), hash.to_bits() as *mut c_void, true, core::ptr::addr_of!(args).cast(), 1, ne, payload) }
    })
}

fn string_is(string: Value, expected: &[u8]) -> bool {
    let string = string.to_bits() as *mut c_void;
    let length = unsafe { crate::string_object::string_length_at(string) };
    if length != expected.len() {
        return false;
    }
    let address = unsafe { crate::string_object::string_bytes_address(string) };
    let mut index = 0;
    while let Some(&byte) = expected.get(index) {
        if unsafe { address.add(index).read() } != byte {
            return false;
        }
        index = index.wrapping_add(1);
    }
    true
}

/// Whether `pattern` is the LocalJumpError class, which a `rescue` matches
/// against jumps without calling `===`.
///
/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_rescue_pattern_is_local_jump(pattern: Value, _native_exception: *mut c_void, payload: *mut u64) -> Status {
    let is_class = unsafe { crate::object::nat_rust_value_type(pattern) } == crate::object::CLASS;
    let local_jump = is_class
        && matches!(
            crate::module_object::module_name(pattern.to_bits() as *mut c_void, false, null_mut()),
            Ok(Some(name)) if string_is(name, b"LocalJumpError")
        );
    unsafe { payload.write(u64::from(local_jump)) };
    Status::Ok
}

/// `pattern === exception` for a `rescue` clause.
///
/// # Safety
///
/// `exception` is live and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_rescue_case_equal(env: *mut c_void, pattern: Value, exception: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let name = crate::value::intern_method_name(c"===", native_exception)?;
        let frame = unsafe { crate::args::Args::push(&crate::args::ArgsSource::values(&exception), 1, false, native_exception) }?;
        let mut args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let mut detail = 0;
        let status = unsafe {
            crate::value::send_from_compiled_code(env, pattern, name.to_bits() as *mut c_void, core::ptr::addr_of_mut!(args).cast(), null_mut(), false, Value::NIL, native_exception, &mut detail)
        };
        read_value_outcome(status, detail)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Blocks and methods compiled from Ruby. A compiled body is an LLVM function
// with this signature; its block's closure keeps the function's address and
// the jump targets in three local slots.

type LlvmCheckedFn = unsafe extern "C" fn(*mut c_void, Value, *mut c_void, *mut c_void, *mut u64) -> Status;

const CALLBACK_SLOT: usize = 0;
const RETURN_SLOT: usize = 1;
const REDO_SLOT: usize = 2;

// Runs a compiled block body. A `redo` or a `return` that targets this
// block finishes here; other exits propagate.
unsafe extern "C" fn llvm_block_callback(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let closure = unsafe { crate::env::env_outer(env) };
    let slot = |index: usize| unsafe { crate::env::env_variable(closure, index) }.to_bits() as i64 >> 1;
    let function: LlvmCheckedFn = unsafe { core::mem::transmute(slot(CALLBACK_SLOT) as usize) };
    let status = unsafe { function(env, receiver, args, block, payload) };
    if !matches!(status, Status::RubyException) {
        return status;
    }
    match unsafe { crate::block::nat_rust_block_jump(payload.read(), slot(REDO_SLOT), slot(RETURN_SLOT)) } {
        crate::block::BlockJump::Redo => {
            crate::fiber_object::set_redo_flag();
            unsafe { payload.write(Value::NIL.to_bits()) };
            Status::Ok
        }
        crate::block::BlockJump::Return => unsafe { crate::method::nat_rust_method_exit_value(env, payload.read(), native_exception, payload) },
        crate::block::BlockJump::Propagate => status,
    }
}

/// A Block running `function`. With `capture`, it closes over a copy of
/// `env` (sharing its locals); a method body captures nothing.
#[allow(clippy::too_many_arguments)]
unsafe fn llvm_block(
    env: *mut c_void, receiver: Value, function: LlvmCheckedFn, arity: core::ffi::c_int, capture: bool, return_point: i64,
    has_return: bool, redo_point: i64, parameters: *const c_void,
) -> *mut c_void {
    let _lock = crate::gc::GcLock::new();
    let outer = if capture { unsafe { crate::env::nat_rust_copy_env(env) } } else { null_mut() };
    let closure = crate::env::nat_rust_allocate_env(outer);
    unsafe {
        if capture {
            crate::env::nat_rust_share_match_scope(closure, env);
        }
        crate::env::set_env_transparent(closure);
        crate::env::set_env_lexical_scope(closure, crate::env::env_lexical_scope(env));
        let (file, line) = crate::env::env_location(env);
        crate::env::set_location(closure, file, line);
        (*crate::env::nat_rust_env_references(closure).cast_mut()).vars = crate::env::nat_rust_allocate_local_variables(3);
        crate::env::set_env_variable(closure, CALLBACK_SLOT, Value::from_fixnum(function as usize as i64));
        crate::env::set_env_variable(closure, RETURN_SLOT, Value::from_fixnum(return_point));
        crate::env::set_env_variable(closure, REDO_SLOT, Value::from_fixnum(redo_point));
    }
    let captured = unsafe { crate::env::nat_rust_copy_env(closure) };
    unsafe { crate::env::nat_rust_share_match_scope(captured, closure) };
    unsafe { crate::block::checked_block(receiver, captured, llvm_block_callback, arity, has_return, parameters) }
}

/// A block literal as a Proc.
///
/// # Safety
///
/// `function` is a compiled block body, `parameters` null or static
/// descriptors, and `file` NUL-terminated.
#[no_mangle]
unsafe extern "C" fn nat_llvm_block_checked(
    env: *mut c_void, receiver: Value, function: LlvmCheckedFn, arity: core::ffi::c_int, return_point: i64, has_return: core::ffi::c_int,
    redo_point: i64, parameters: *const c_void, file: *const c_char, line: u64,
) -> u64 {
    let block = unsafe { llvm_block(env, receiver, function, arity, true, return_point, has_return != 0, redo_point, parameters) };
    unsafe { crate::env::set_location(crate::block::block_env(block), file, line as usize) };
    value_or_abort(crate::proc_object::new_proc(block, 0, null_mut()))
}

/// `def name`: defines the compiled method body where `def` puts it (the
/// class body's module, a singleton under instance_eval, Object at the top
/// level, or the receiver's class).
///
/// # Safety
///
/// `function` is a compiled method body, the strings are NUL-terminated,
/// `parameters` is null or static descriptors, and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_install_method_checked(
    env: *mut c_void, target: Value, name: *const c_char, function: LlvmCheckedFn, arity: core::ffi::c_int, file: *const c_char, line: u64,
    return_point: i64, parameters: *const c_void, payload: *mut u64,
) -> Status {
    use crate::object::MethodDefinitionTarget;
    unsafe { crate::env::set_location(env, file, line as usize) };
    checked_status(|ne| {
        let name = match unsafe { intern_c_name(name, ne) } {
            Ok(name) => name,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let block = unsafe { llvm_block(env, target, function, arity, false, return_point, false, 0, parameters) };
        let global = unsafe { &*crate::global_env::global_env_data() };
        let instance_eval = !unsafe { crate::fiber_object::instance_eval_slot().read() }.is_null();
        let top_level = target.to_bits() == global.main_obj as u64;
        let class = Value::from_bits(unsafe { crate::object::nat_rust_value_class(target) } as u64);
        let name_cell = name.to_bits() as *mut c_void;
        match crate::object::nat_rust_method_definition_target(crate::module_object::is_module(target), instance_eval, top_level) {
            MethodDefinitionTarget::Module => unsafe { crate::module_object::nat_rust_define_block_body(env, target, name_cell, block, ne, payload) },
            MethodDefinitionTarget::Class => unsafe { crate::module_object::nat_rust_define_block_body(env, class, name_cell, block, ne, payload) },
            MethodDefinitionTarget::Singleton => {
                let outcome = (|| {
                    let mut detail = 0;
                    let status = unsafe { crate::object::nat_rust_singleton_class(env, target, ne, &mut detail) };
                    let singleton = read_value_outcome(status, detail)?;
                    if unsafe { crate::object::nat_rust_value_is_frozen(singleton) } {
                        return crate::errors::raise(env, c"FrozenError", &[crate::errors::Part::Text(b"can't modify frozen object: "), crate::errors::Part::Display(target)], ne);
                    }
                    Ok(singleton)
                })();
                match outcome {
                    Ok(singleton) => unsafe { crate::module_object::nat_rust_define_block_body(env, singleton, name_cell, block, ne, payload) },
                    Err(exit) => unsafe { write_value_outcome(Err(exit), payload) },
                }
            }
            MethodDefinitionTarget::TopLevel => {
                let status = unsafe { crate::module_object::nat_rust_define_block_body(env, class, name_cell, block, ne, payload) };
                if !matches!(status, Status::Ok) {
                    return status;
                }
                let visibility = global.top_level_method_visibility as u32;
                unsafe { crate::module_object::nat_rust_update_named_method_visibility(env, class, name_cell, visibility, ne, payload) }
            }
        }
    })
}

/// A static `autoload :Name, "path"` whose file the compiler built in.
///
/// # Safety
///
/// `function` is the compiled file body, the strings are NUL-terminated,
/// and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_autoload_checked(
    env: *mut c_void, receiver: Value, name: *const c_char, path: *const c_char, function: LlvmCheckedFn, payload: *mut u64,
) -> Status {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    checked_status(|ne| {
        let prepared = (|| {
            let global = unsafe { &*crate::global_env::global_env_data() };
            let owner = if receiver.to_bits() == global.main_obj as u64 {
                Value::from_bits(global.classes[9] as u64)
            } else if crate::module_object::is_module(receiver) {
                receiver
            } else {
                return crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Inspect(receiver), crate::errors::Part::Text(b" is not a class/module")], ne);
            };
            let name = unsafe { intern_c_name(name, ne) }?;
            let path = crate::string_object::string_from_bytes(path.cast(), unsafe { strlen(path) }, crate::string_object::utf8_encoding(), ne)?;
            Ok((owner, name, path))
        })();
        let (owner, name, path) = match prepared {
            Ok(parts) => parts,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let loader = unsafe { llvm_block(env, receiver, function, 0, false, 0, false, 0, core::ptr::null()) };
        let _lock = crate::gc::GcLock::new();
        let table = crate::module_object::constants_slot(owner.to_bits() as *mut c_void).cast();
        unsafe {
            crate::constant::nat_rust_register_autoload(
                env, owner, table, name.to_bits() as *mut c_void, loader, path.to_bits() as *mut c_void, 0, ne, payload,
            )
        }
    })
}

/// `redo` in a block body.
#[no_mangle]
extern "C" fn nat_llvm_redo() {
    crate::fiber_object::set_redo_flag();
}

// Loading compiled files and running class bodies.

// Interns the file's feature name and, for a require, claims it. The
// payload is whether the file should run.
unsafe fn prepare_load(
    env: *mut c_void, path: *const c_char, require_once: bool, filename: *mut *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let name = match unsafe { intern_c_name(path, native_exception) } {
        Ok(name) => name,
        Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
    };
    unsafe { filename.write(name.to_bits() as *mut c_void) };
    if !require_once {
        unsafe { payload.write(Value::from_bool(true).to_bits()) };
        return Status::Ok;
    }
    let _lock = crate::gc::GcLock::new();
    let files = unsafe { core::ptr::addr_of_mut!((*crate::global_env::global_env_data()).files) };
    unsafe { crate::global_env::loaded_files::nat_rust_begin_require(files.cast(), env, name.to_bits() as *mut c_void, native_exception, payload) }
}

// Runs a loaded file's body at the top level of the main object.
unsafe fn execute_loaded_file(env: *mut c_void, path: *const c_char, body: LoadedFile, payload: *mut u64) -> Status {
    let global = unsafe { &*crate::global_env::global_env_data() };
    let scope = unsafe { crate::env::env_lexical_scope(global.main_env) };
    let mut loaded = crate::env::StackEnv::body_frame(env, scope, null_mut(), path);
    let mut args = crate::args::NativeArgs::empty();
    unsafe {
        body(
            core::ptr::addr_of_mut!(loaded).cast(), Value::from_bits(global.main_obj as u64), core::ptr::addr_of_mut!(args).cast(), null_mut(),
            payload,
        )
    }
}

// Releases a require claimed by a file that failed to load.
unsafe fn cancel_loaded_file(env: *mut c_void, filename: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    let files = unsafe { (*crate::global_env::global_env_data()).files };
    unsafe { crate::global_env::loaded_files::nat_rust_cancel_require(files.cast(), env, filename, native_exception, payload) }
}

/// `require`/`load` of a file the compiler built in.
///
/// # Safety
///
/// `path` is NUL-terminated, `body` is the compiled file, and `payload` is
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_load_checked(
    env: *mut c_void, path: *const c_char, body: LoadedFile, require_once: core::ffi::c_int, return_point: i64, payload: *mut u64,
) -> Status {
    checked_status(|ne| unsafe { nat_rust_load_file(env, path, body, require_once != 0, return_point, ne, payload) })
}

// Runs a class or module body with the module as self, in a scope nested in
// the caller's.
unsafe fn eval_type(env: *mut c_void, module: Value, body: LlvmCheckedFn, payload: *mut u64) -> Status {
    let module_cell = module.to_bits() as *mut c_void;
    let scope = crate::lexical_scope::allocate_lexical_scope(unsafe { crate::env::env_lexical_scope(env) }, module_cell);
    let mut frame = crate::env::StackEnv::body_frame(env, scope, module_cell, core::ptr::null());
    let mut args = crate::args::NativeArgs::empty();
    let status = unsafe { body(core::ptr::addr_of_mut!(frame).cast(), module, core::ptr::addr_of_mut!(args).cast(), null_mut(), payload) };
    if matches!(status, Status::Ok) {
        crate::module_object::reset_definition_defaults(module_cell);
    }
    status
}

/// `class Name < Super` / `module Name`: finds or creates the type, then
/// runs its body.
///
/// # Safety
///
/// `name` is NUL-terminated, `body` is the compiled body, and `payload` is
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_declare_type_checked(
    env: *mut c_void, namespace: Value, receiver: Value, name: *const c_char, superclass: Value, body: LlvmCheckedFn,
    is_private: core::ffi::c_int, is_module: core::ffi::c_int, explicit_superclass: core::ffi::c_int, payload: *mut u64,
) -> Status {
    const STRICT: core::ffi::c_int = 1;
    const STRICT_PRIVATE: core::ffi::c_int = 2;
    let status = checked_status(|ne| {
        let name = match unsafe { intern_c_name(name, ne) } {
            Ok(name) => name,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let mode = if is_private != 0 { STRICT_PRIVATE } else { STRICT };
        unsafe {
            crate::object::nat_rust_define_type(
                env, namespace, receiver, name.to_bits() as *mut c_void, mode, superclass, is_module != 0, explicit_superclass != 0, ne, payload,
            )
        }
    });
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { eval_type(env, Value::from_bits(payload.read()), body, payload) }
}

/// `class << object`: runs the body in the object's singleton class.
///
/// # Safety
///
/// `body` is the compiled body and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_with_singleton_checked(env: *mut c_void, object: Value, body: LlvmCheckedFn, payload: *mut u64) -> Status {
    let status = checked_status(|ne| unsafe { crate::object::nat_rust_singleton_class(env, object, ne, payload) });
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { eval_type(env, Value::from_bits(payload.read()), body, payload) }
}

/// `module_eval` with a string: constants in the string resolve in the
/// receiver when it is a module.
///
/// # Safety
///
/// `env` is the evaluated code's frame.
#[no_mangle]
unsafe extern "C" fn nat_llvm_module_eval_string_scope(env: *mut c_void, receiver: Value) {
    if crate::module_object::is_module(receiver) {
        let scope = crate::lexical_scope::allocate_lexical_scope(unsafe { crate::env::env_lexical_scope(env) }, receiver.to_bits() as *mut c_void);
        unsafe { crate::env::set_env_lexical_scope(env, scope) };
    }
}

// Runs one region callback of a rescue, ensure, once, or defined? driver.
// Compiled callbacks report every exit as a status.
#[allow(clippy::too_many_arguments)]
unsafe fn nat_rust_call_region(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, callback: Callback, frame: *mut u64, exception: u64,
    _native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { callback(env, receiver, args, block, frame, exception as *mut c_void, payload) }
}

/// One pass through a `while`/`until` body. `branch` says how the loop
/// continues: on, break (with the payload as the loop's value), next, or
/// redo.
///
/// # Safety
///
/// The callback and frame are the compiled loop's, and `branch` and
/// `payload` are writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_loop_step_checked(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, body: Callback, frame: *mut u64, exception: *mut c_void,
    branch: *mut LoopBranch, break_point: i64, next_point: i64, redo_point: i64, payload: *mut u64,
) -> Status {
    unsafe { branch.write(LoopBranch::Continue) };
    let status = checked_status(|ne| {
        let status = unsafe { crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::NonBlocking, ne, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        unsafe { body(env, receiver, args, block, frame, exception, payload) }
    });
    if !matches!(status, Status::RubyException) {
        return status;
    }
    let taken = unsafe { nat_rust_loop_branch(payload.read(), break_point, next_point, redo_point) };
    let (continuing, breaking) = (matches!(taken, LoopBranch::Continue), matches!(taken, LoopBranch::Break));
    unsafe { branch.write(taken) };
    if continuing {
        status
    } else if breaking {
        checked_status(|ne| unsafe { crate::method::nat_rust_method_exit_value(env, payload.read(), ne, payload) })
    } else {
        Status::Ok
    }
}

// `super`.

// Calls the method `super` resolves to from the current method, with the
// given arguments and block.
unsafe fn call_super(env: *mut c_void, receiver: Value, args: *mut crate::args::NativeArgs, block: *mut c_void, ne: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let current = unsafe { crate::env::nat_rust_env_current_method(env) };
    if current.is_null() {
        let outcome: RubyResult<Value> = raise(env, c"NoMethodError", &[Part::Text(b"super called outside of method")], ne);
        return unsafe { write_value_outcome(outcome, payload) };
    }
    let mut lookup = crate::method::SuperLookup { env, class: unsafe { crate::object::dispatch_class(receiver) }, name: null_mut() };
    let mut method = null_mut();
    let status = unsafe { crate::method::nat_rust_resolve_super(core::ptr::addr_of_mut!(lookup).cast(), current, &mut method, ne, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    if method.is_null() {
        let name = Value::from_bits(lookup.name as u64);
        // Like MRI: "class X", "an instance of Y", or, for an object with
        // its own singleton methods, its inspect.
        let has_singleton = !crate::module_object::is_module(receiver)
            && unsafe { crate::object::dispatch_class(receiver) } != unsafe { crate::object::nat_rust_value_class(receiver) };
        let outcome: RubyResult<Value> = (|| {
            let label = if has_singleton {
                crate::send_with_arguments(env, receiver, c"inspect", &[], ne)?
            } else {
                crate::value::missing_method_receiver_label(env, receiver, ne)?
            };
            raise(env, c"NoMethodError", &[Part::Text(b"super: no superclass method '"), Part::Display(name), Part::Text(b"' for "), Part::Display(label)], ne)
        })();
        return unsafe { write_value_outcome(outcome, payload) };
    }
    unsafe { crate::args::drop_empty_native_keywords(args.cast()) };
    let mut exit = crate::method::CheckedExit { status: Status::Ok, payload: 0 };
    let status = unsafe { crate::method::nat_rust_call_method(env, method, receiver, args.cast(), block, &mut exit, ne, payload) };
    if !matches!(status, Status::Ok) || matches!(exit.status, Status::Ok) {
        return status;
    }
    unsafe { payload.write(exit.payload) };
    exit.status
}

/// `super(args)`, `super(*args)`, or a zsuper forwarding the method's own
/// arguments (`forwarded`).
///
/// # Safety
///
/// `array` is an Array or nil, `forwarded` null or the frame's arguments,
/// `default_block` null or the method's block, and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_super_checked(
    env: *mut c_void, receiver: Value, array: Value, forwarded: *const crate::args::NativeArgs, block: Value, default_block: *mut c_void,
    with_block: core::ffi::c_int, keywords: core::ffi::c_int, payload: *mut u64,
) -> Status {
    checked_status(|ne| {
        let prepared = (|| {
            let block = if with_block != 0 { block_from_value(env, block, ne)? } else { default_block };
            let frame = if !forwarded.is_null() {
                let forwarded = unsafe { &*forwarded };
                let has_keywords = forwarded.cursor.window().2;
                unsafe { crate::args::Args::push(&crate::args::ArgsSource::stack(forwarded.original_start), forwarded.original_size, has_keywords, ne) }?
            } else if array.is_nil() {
                // A zsuper outside a method has no arguments to forward.
                unsafe { crate::args::Args::push(&crate::args::ArgsSource::values(core::ptr::null()), 0, false, ne) }?
            } else {
                let count = crate::array_object::ArrayHandle::from_value(array).map_or(0, |array| array.len());
                unsafe { crate::args::Args::push(&crate::args::ArgsSource::array(array), count, keywords != 0, ne) }?
            };
            Ok((block, frame))
        })();
        let (block, frame) = match prepared {
            Ok(parts) => parts,
            Err(exit) => return unsafe { write_value_outcome(Err(exit), payload) },
        };
        let mut args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), frame.has_keywords());
        unsafe { call_super(env, receiver, &mut args, block, ne, payload) }
    })
}

// Entering compiled code: the program's top level, a REPL input, and a
// shared library's or object's initializer. Each entry returns a status.

type ProgramEntry = unsafe extern "C" fn(*mut c_void, Value, *mut u64) -> Status;

/// Runs a file's top level. A `return` at the top level ends it with the
/// returned value.
///
/// # Safety
///
/// `body` is the compiled file and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_run_entry(env: *mut c_void, receiver: Value, body: ProgramEntry, point: i64, payload: *mut u64) -> Status {
    let status = unsafe { body(env, receiver, payload) };
    if matches!(status, Status::RubyException) && unsafe { matches_jump(payload.read(), point) } {
        return checked_status(|ne| unsafe { crate::method::nat_rust_method_exit_value(env, payload.read(), ne, payload) });
    }
    status
}

/// Runs a shared library's or object's top level in a frame of its own under
/// the loader's environment.
///
/// # Safety
///
/// `entry` is the library's compiled entry and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_run_library_initializer(env: *mut c_void, receiver: Value, entry: ProgramEntry, payload: *mut u64) -> Status {
    let file_env = unsafe { crate::env::nat_rust_copy_env(env) };
    unsafe { crate::env::set_env_caller(file_env, crate::env::caller_environment(env)) };
    unsafe { entry(file_env, receiver, payload) }
}

/// Calls a library's `nat_init_<name>` for a native loader.
///
/// # Safety
///
/// `initializer` is a library's `nat_init_<name>` and the outcome slots are
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_call_library_initializer(
    initializer: ProgramEntry, env: *mut c_void, receiver: Value, _native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { initializer(env, receiver, payload) }
}

// Finishes a program or REPL input: on success, runs the `at_exit`
// handlers and writes the value; otherwise reports the exception. A
// top-level `return` that reached here through an `ensure` ends the program
// quietly. Returns the process status (0 or 1).
unsafe fn finish_program(env: *mut c_void, status: Status, payload: u64, result: *mut Value) -> core::ffi::c_int {
    let mut native_exception: u64 = 0;
    let ne = core::ptr::addr_of_mut!(native_exception).cast::<c_void>();
    match read_value_outcome(status, payload) {
        Ok(value) => match crate::top_level::run_at_exit_handlers(env, ne) {
            Ok(()) => {
                unsafe { result.write(value) };
                0
            }
            Err(exit) => {
                let exception = crate::fiber_object::root_exit_exception(env, exit, ne);
                let _ = crate::top_level::handle_top_level_exception(env, Value::from_bits(exception), false, ne);
                1
            }
        },
        Err(RubyExit::Exception(exception)) if unsafe { crate::exception_object::is_return_jump(exception) } => {
            let _ = crate::top_level::run_at_exit_handlers(env, ne);
            0
        }
        Err(exit) => {
            let exception = crate::fiber_object::root_exit_exception(env, exit, ne);
            let _ = crate::top_level::handle_top_level_exception(env, Value::from_bits(exception), true, ne);
            1
        }
    }
}

/// Runs the program's top level for `main`.
///
/// # Safety
///
/// `env` is the top frame, `entry` the compiled program, and `result`
/// writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_eval_program(env: *mut c_void, result: *mut Value, entry: ProgramEntry) -> core::ffi::c_int {
    let main = Value::from_bits(unsafe { (*crate::global_env::global_env_data()).main_obj } as u64);
    let mut payload = 0;
    let status = unsafe { entry(env, main, &mut payload) };
    unsafe { finish_program(env, status, payload, result) }
}

/// Runs one REPL input: 0 with its value in `result`, or 1 after reporting
/// an uncaught exception.
///
/// # Safety
///
/// `env` is the REPL's frame, `entry` the compiled input, and `result`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_repl_eval(env: *mut c_void, result: *mut Value, entry: ProgramEntry) -> core::ffi::c_int {
    unsafe { nat_rust_eval_program(env, result, entry) }
}

/// Checks a built-in Ruby file's initializer at startup. A failure means
/// the runtime is broken, so it is reported and the process aborts.
///
/// # Safety
///
/// `name` is NUL-terminated and `payload` is the initializer's outcome.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_builtin_file(name: *const c_char, status: Status, payload: u64) {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
        fn write(fd: core::ffi::c_int, buffer: *const c_void, count: usize) -> isize;
        fn abort() -> !;
    }
    if matches!(status, Status::Ok) {
        return;
    }
    unsafe {
        crate::errors::write_stderr(b"[FATAL] the built-in file ");
        write(2, name.cast(), strlen(name));
        crate::errors::write_stderr(b".rb failed to load\n");
    }
    let _ = payload;
    unsafe { abort() }
}
