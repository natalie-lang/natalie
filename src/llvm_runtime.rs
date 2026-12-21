use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    array_object::{append_splat, case_equal, destructure_array},
    env::ExceptionScope,
    exception_object::matches_jump,
    once_cache::{OnceCache, OnceGuard},
    read_outcome, read_value_outcome, write_value_outcome, RubyExit, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};

type Callback =
    unsafe extern "C" fn(crate::env::EnvRef, Value, *mut c_void, Option<crate::block::BlockRef>, *mut u64, *mut c_void, *mut u64) -> Status;

type LoadedFile = unsafe extern "C" fn(crate::env::EnvRef, Value, *mut c_void, Option<crate::block::BlockRef>, *mut u64) -> Status;

fn nat_rust_append_splat(env: crate::env::EnvRef, destination: Value, input: Value) -> RubyResult<Value> {
    let outcome = append_splat(env, destination, input).map(|_| Value::NIL);
    outcome
}

fn nat_rust_destructure_array(env: crate::env::EnvRef, input: Value) -> RubyResult<Value> {
    let outcome = destructure_array(env, input).map(|(_, array)| array);
    outcome
}

fn nat_rust_case_equal(env: crate::env::EnvRef, input: Value, pattern: Value, splat: bool) -> RubyResult<Value> {
    case_equal(env, input, pattern, splat)
}

/// # Safety
///
/// The bridge supplies a live environment, path, file body, and outcome slots.
pub(crate) unsafe fn nat_rust_load_file(
    env: crate::env::EnvRef,
    path: *const c_char,
    body: LoadedFile,
    require_once: bool,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        let mut filename = null_mut();
        let mut detail = 0;
        let status = unsafe { prepare_load(env, path, require_once, &mut filename, &mut detail) };
        if !read_value_outcome(status, detail)?.is_truthy() {
            return Ok(Value::from_bool(false));
        }

        *payload = Value::NIL.to_bits();
        let status = unsafe { execute_loaded_file(env, path, body, payload) };
        match read_outcome(status, *payload) {
            Ok(_) => Ok(Value::from_bool(true)),
            Err(exit) => {
                if require_once {
                    // Leave the original exit in the caller's GC-visible slot during rollback.
                    cancel_loaded_file(env, filename)?;
                }
                Err(exit)
            }
        }
    })();
    write_value_outcome(outcome, payload)
}

// Keep these values in sync with the LLVM switch and C++ bridge.
#[repr(u64)]
pub(crate) enum LoopBranch {
    Continue = 0,
    Break = 1,
    Next = 2,
    Redo = 3,
}

pub(crate) fn nat_rust_loop_branch(exception: u64, break_target: i64, next_point: i64, redo_point: i64) -> LoopBranch {
    if matches_jump(exception, break_target) {
        LoopBranch::Break
    } else if matches_jump(exception, next_point) {
        LoopBranch::Next
    } else if matches_jump(exception, redo_point) {
        LoopBranch::Redo
    } else {
        LoopBranch::Continue
    }
}

// All handles are supplied by the LLVM bridge and remain valid until it returns.
struct Region {
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    frame: *mut u64,
}

/// # Safety
///
/// `slot` is the compiled once-cache slot, `body` is a compiled region
/// callback, and `env`, `args`, `block`, and `frame` are the live handles of the
/// compiled frame that owns them.
unsafe fn nat_rust_once_region(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    slot: *mut *mut OnceCache,
    body: Callback,
    frame: *mut u64,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        let mut guard = unsafe { OnceGuard::acquire(env, slot) }?;
        if let Some(value) = guard.value {
            return Ok(value);
        }
        let region = Region { env, receiver, args, block, frame };
        *payload = Value::NIL.to_bits();
        let value = region.call(body, 0, payload)?;
        guard.value = Some(value);
        Ok(value)
    })();
    write_value_outcome(outcome, payload)
}

impl Region {
    fn call(&self, callback: Callback, exception: u64, payload: &mut u64) -> RubyResult<Value> {
        let status =
            unsafe { nat_rust_call_region(self.env, self.receiver, self.args, self.block, callback, self.frame, exception, payload) };
        read_value_outcome(status, *payload)
    }

    fn enter_exception(&self, exception: u64, in_ensure: bool) -> ExceptionScope {
        unsafe { ExceptionScope::enter(self.env, exception, in_ensure) }
    }

    fn rescue(&self, body: Callback, handler: Callback, retry_point: i64, payload: &mut u64) -> RubyResult<Value> {
        loop {
            let exception = match self.call(body, 0, payload) {
                Ok(value) => {
                    crate::global_env::set_rescued(false);
                    return Ok(value);
                }
                Err(RubyExit::Exception(exception))
                    if !crate::exception_object::is_local_jump(exception)
                        && !crate::thread_object::nat_rust_thread_is_kill_exception(Value::from_bits(exception)) =>
                {
                    exception
                }
                Err(exit) => return Err(exit),
            };

            let _scope = self.enter_exception(exception, false);
            match self.call(handler, exception, payload) {
                Ok(value) => {
                    crate::global_env::set_rescued(true);
                    return Ok(value);
                }
                Err(RubyExit::Exception(jump)) if matches_jump(jump, retry_point) => {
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

pub(crate) fn nat_rust_probe_defined(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    probe: Callback,
    frame: *mut u64,
    payload: &mut u64,
    defined: &mut bool,
) -> Status {
    let region = Region { env, receiver, args, block, frame };
    let present = match region.call(probe, 0, payload) {
        Ok(_) => true,
        Err(RubyExit::Exception(_)) => false,
        Err(exit) => return write_value_outcome(Err(exit), payload),
    };
    *defined = present;
    Status::Ok
}

pub(crate) fn nat_rust_rescue_region(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    body: Callback,
    handler: Callback,
    frame: *mut u64,
    retry_point: i64,
    payload: &mut u64,
) -> Status {
    let region = Region { env, receiver, args, block, frame };
    let outcome = region.rescue(body, handler, retry_point, payload);
    write_value_outcome(outcome, payload)
}

pub(crate) fn nat_rust_ensure_region(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    body: Callback,
    handler: Callback,
    frame: *mut u64,
    payload: &mut u64,
) -> Status {
    let region = Region { env, receiver, args, block, frame };
    let outcome = region.ensure(body, handler, payload);
    write_value_outcome(outcome, payload)
}

// Compiled code calls these literal constructors without an outcome slot, so
// an allocation failure ends the process.
fn value_or_abort(outcome: RubyResult<Value>) -> u64 {
    match outcome {
        Ok(value) => value.to_bits(),
        Err(_) => {
            let message = b"[FATAL] failed to allocate a literal\n";
            crate::sys::write_bytes(2, message);
            crate::abort()
        }
    }
}

#[no_mangle]
extern "C" fn nat_llvm_float(number: f64) -> u64 {
    value_or_abort(crate::float_object::box_float(number))
}

/// # Safety
///
/// `name` points to `size` readable bytes.
#[no_mangle]
unsafe extern "C" fn nat_llvm_symbol(name: *const u8, size: u64) -> u64 {
    value_or_abort(crate::symbol_object::intern_method_name(unsafe { crate::encoding::raw_slice(name, size as usize) }))
}

/// # Safety
///
/// `items` points to `count` values.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array(count: u64, items: *const Value) -> u64 {
    let items = unsafe { crate::encoding::raw_slice_of(items, count as usize) };
    value_or_abort(crate::ext::new_array(items))
}

#[no_mangle]
extern "C" fn nat_llvm_object_class() -> u64 {
    crate::global_env::global_env().class(crate::object::BuiltinClass::Object) as u64
}

/// # Safety
///
/// `env` is a live frame and `file` a static path string.
#[no_mangle]
unsafe extern "C" fn nat_llvm_set_location(env: crate::env::EnvRef, file: *const c_char, line: u64) {
    unsafe { crate::env::set_location(env, file, line as usize) };
}

/// # Safety
///
/// `env` is a live frame.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_llvm_build_vars(env: crate::env::EnvRef, count: u64) {
    crate::env::build_locals(env, count as usize);
}

// Allocates the local slots before closures capture the environment, so
// copies share one cell even for locals that are still unset.
/// # Safety
///
/// `env` is a live frame.
#[no_mangle]
unsafe extern "C" fn nat_llvm_grow_vars(env: crate::env::EnvRef, count: u64) {
    if count == 0 {
        return;
    }
    crate::env::ensure_locals(env, count as usize);
}

// Each closure adds a callback environment between the invocation's locals
// and the captured Ruby environment.
fn llvm_outer(mut env: crate::env::EnvRef, mut depth: u64) -> crate::env::EnvRef {
    while depth > 0 {
        let outer = crate::env::env_outer(env).and_then(|callback| crate::env::env_outer(callback));
        let Some(outer) = outer else { crate::abort() };
        env = outer;
        depth = depth.wrapping_sub(1);
    }
    env
}

/// # Safety
///
/// `env` is a live frame with at least `depth` closure levels.
#[no_mangle]
unsafe extern "C" fn nat_llvm_var_get(env: crate::env::EnvRef, depth: u64, index: u64) -> u64 {
    crate::env::env_variable(llvm_outer(env, depth), index as usize).to_bits()
}

/// # Safety
///
/// `env` is a live frame with at least `depth` closure levels.
#[no_mangle]
unsafe extern "C" fn nat_llvm_var_set(env: crate::env::EnvRef, depth: u64, index: u64, value: Value) {
    crate::env::set_env_variable(llvm_outer(env, depth), index as usize, value);
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_arg(args: *const crate::args::NativeArgs, index: u64) -> u64 {
    unsafe { &*args }.value(index as usize).to_bits()
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_args_array(args: *const crate::args::NativeArgs, keywords: core::ffi::c_int) -> u64 {
    value_or_abort(unsafe { crate::args::frame(args.cast()) }.to_array(keywords != 0))
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_args_empty(
    _env: crate::env::EnvRef,
    args: *const crate::args::NativeArgs,
    keywords: core::ffi::c_int,
) -> u64 {
    Value::from_bool(unsafe { (*args).cursor.size(keywords != 0) } == 0).to_bits()
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_args_shift(_env: crate::env::EnvRef, args: *mut crate::args::NativeArgs, keywords: core::ffi::c_int) -> u64 {
    unsafe { crate::args::take_argument(&mut (*args).cursor, true, keywords != 0) }.to_bits()
}

/// # Safety
///
/// `args` is the current frame's arguments.
#[no_mangle]
unsafe extern "C" fn nat_llvm_args_pop(_env: crate::env::EnvRef, args: *mut crate::args::NativeArgs, keywords: core::ffi::c_int) -> u64 {
    unsafe { crate::args::take_argument(&mut (*args).cursor, false, keywords != 0) }.to_bits()
}

// The compiler destructures through arrays it allocated itself, so these
// never see a frozen array.
fn take_compiled_element(array: Value, index: i64) -> u64 {
    let handle = Gc::<ArrayObject>::from_value(array);
    let Some(handle) = handle else { return Value::NIL.to_bits() };
    handle.take_at(index, false).unwrap_or(Value::NIL).to_bits()
}

/// # Safety
///
/// `array` is a live Array.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_shift(array: Value) -> u64 {
    take_compiled_element(array, 0)
}

/// # Safety
///
/// `array` is a live Array.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_pop(array: Value) -> u64 {
    take_compiled_element(array, -1)
}

/// # Safety
///
/// `array` is a live Array.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_push(array: Value, value: Value) {
    if let Some(handle) = Gc::<ArrayObject>::from_value(array) {
        let _lock = crate::gc::GcLock::new();
        handle.push(value);
    }
}

/// Interns a NUL-terminated name the compiler emitted as a Symbol.
///
/// # Safety
///
/// `name` is a NUL-terminated string.
unsafe fn intern_c_name(name: *const c_char) -> RubyResult<Value> {
    crate::value::intern_method_name(unsafe { core::ffi::CStr::from_ptr(name) })
}

/// Runs an operation that writes its own status and payload.
fn checked_status(operation: impl FnOnce() -> Status) -> Status {
    operation()
}

/// Runs an operation for compiled code and writes its outcome: a value, or a
/// Ruby exit for the caller to branch on.
fn checked(payload: &mut u64, operation: impl FnOnce() -> RubyResult<Value>) -> Status {
    write_value_outcome(operation(), payload)
}

/// # Safety
/// Each non-null slot belongs to a single NUL-terminated method name.
/// The symbol is permanent, and racing initializers intern the same name.
unsafe fn compiled_method_name(name: *const c_char, cache: *const AtomicPtr<c_void>) -> RubyResult<Value> {
    let Some(cache) = (unsafe { cache.as_ref() }) else {
        return unsafe { intern_c_name(name) };
    };
    let symbol = cache.load(Ordering::Acquire);
    if !symbol.is_null() {
        return Ok(Value::from_bits(symbol as u64));
    }
    let value = unsafe { intern_c_name(name) }?;
    cache.store(value.to_bits() as *mut c_void, Ordering::Release);
    Ok(value)
}

/// # Safety
///
/// `env` is a live frame, `name` a NUL-terminated global name, and `payload`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_global_get_checked(env: crate::env::EnvRef, name: *const c_char, payload: &mut u64) -> Status {
    checked(payload, || {
        let name = unsafe { intern_c_name(name) }?;
        crate::global_env::read_global_variable(env, name)
    })
}

/// # Safety
///
/// `env` is a live frame, `name` a NUL-terminated global name, and `payload`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_global_set_checked(env: crate::env::EnvRef, name: *const c_char, value: Value, payload: &mut u64) -> Status {
    checked(payload, || {
        let name = unsafe { intern_c_name(name) }?;
        crate::global_env::write_global_variable(env, name, value)
    })
}

// Hash, range, and string literals, and the hash operations keyword
// arguments compile to.

/// # Safety
///
/// `items` points to `count` values (keys and values alternating) and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_checked(env: crate::env::EnvRef, count: u64, items: *const Value, payload: &mut u64) -> Status {
    checked(payload, || {
        let hash = crate::hash_object::create_hash()?;
        let items = unsafe { crate::encoding::raw_slice_of(items, count as usize) };
        crate::hash_object::construct_flat(env, hash.to_bits() as *mut c_void, items.len(), |index| items[index])?;
        Ok(hash)
    })
}

/// # Safety
///
/// `hash` is a live Hash and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_put_checked(
    env: crate::env::EnvRef,
    hash: Value,
    key: Value,
    value: Value,
    payload: &mut u64,
) -> Status {
    checked(payload, || crate::hash_object::store_entry(env, hash, key, value).map(|_| Value::NIL))
}

/// Removes the Symbol key `name`, which the compiler checked is present.
///
/// # Safety
///
/// `hash` is a live Hash, `name` NUL-terminated, and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_delete_checked(env: crate::env::EnvRef, hash: Value, name: *const c_char, payload: &mut u64) -> Status {
    checked(payload, || {
        let key = unsafe { intern_c_name(name) }?;
        Ok(crate::hash_object::lookup_entry(env, hash, key, true)?.unwrap_or(Value::NIL))
    })
}

/// # Safety
///
/// `hash` is a live Hash, `name` NUL-terminated, and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_has_key_checked(env: crate::env::EnvRef, hash: Value, name: *const c_char, payload: &mut u64) -> Status {
    checked(payload, || {
        let key = unsafe { intern_c_name(name) }?;
        Ok(Value::from_bool(crate::hash_object::lookup_key(env, hash, key, false)?))
    })
}

/// # Safety
///
/// `env` is a live frame and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_range_checked(
    env: crate::env::EnvRef,
    begin: Value,
    end: Value,
    exclude: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    checked(payload, || crate::range_object::nat_rust_new_range(env, begin, end, exclude != 0))
}

/// Appends an interpolated part, converting it with `to_s`.
///
/// # Safety
///
/// `string` is the String being built and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_string_append_checked(env: crate::env::EnvRef, string: Value, part: Value, payload: &mut u64) -> Status {
    checked(payload, || crate::string_object::nat_rust_interpolate_string(env, string.to_bits() as *mut c_void, part).map(Value::from_bits))
}

/// # Safety
///
/// `object` is live and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_dup_object_checked(env: crate::env::EnvRef, object: Value, payload: &mut u64) -> Status {
    checked(payload, || crate::object::nat_rust_duplicate_object_cell(env, object))
}

/// # Safety
///
/// `array` is a live Array.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_empty(array: Value) -> u64 {
    let empty = Gc::<ArrayObject>::from_value(array).is_none_or(|handle| handle.len() == 0);
    Value::from_bool(empty).to_bits()
}

/// # Safety
///
/// `env` is a live frame.
#[no_mangle]
unsafe extern "C" fn nat_llvm_last_match(env: crate::env::EnvRef) -> u64 {
    crate::env::last_match(env).to_bits()
}

// Argument count and keyword checks at the top of compiled methods.

fn keyword_hash_or_nil(args: &crate::args::NativeArgs) -> Value {
    args.cursor.keyword_hash().unwrap_or(Value::NIL)
}

/// # Safety
///
/// `args` is the frame's arguments, `names` holds `count` required keyword
/// Symbols, and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_check_args_checked(
    env: crate::env::EnvRef,
    args: *const crate::args::NativeArgs,
    min: i64,
    max: i64,
    keywords: core::ffi::c_int,
    count: u64,
    names: *const Value,
    payload: &mut u64,
) -> Status {
    checked(payload, || {
        let given = unsafe { (*args).cursor.size(keywords == 0) };
        let max = if max < 0 { usize::MAX } else { max as usize };
        let names = unsafe { crate::encoding::raw_slice_of(names, count as usize) };
        let keyword = |index: usize| crate::symbol_object::symbol_name(names[index].to_bits() as *const c_void);
        crate::args::check_argc(env, given, min as usize, max, count as usize, &keyword).map(|_| Value::NIL)
    })
}

/// # Safety
///
/// `args` is the frame's arguments, the name arrays hold Symbols, and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_check_keywords_checked(
    env: crate::env::EnvRef,
    args: *const crate::args::NativeArgs,
    required_count: u64,
    required: *const Value,
    optional_count: u64,
    optional: *const Value,
    rest: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    checked(payload, || {
        let required = unsafe { crate::encoding::raw_slice_of(required, required_count as usize) };
        let optional = unsafe { crate::encoding::raw_slice_of(optional, optional_count as usize) };
        let kwargs = keyword_hash_or_nil(unsafe { crate::args::frame(args.cast()) });
        crate::args::check_keyword_args(env, kwargs, required, optional, rest).map(|_| Value::NIL)
    })
}

/// # Safety
///
/// `args` is the frame's arguments, `name` NUL-terminated, and `payload`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_keyword_get_checked(
    env: crate::env::EnvRef,
    args: *const crate::args::NativeArgs,
    name: *const c_char,
    payload: &mut u64,
) -> Status {
    checked(payload, || {
        let hash = keyword_hash_or_nil(unsafe { crate::args::frame(args.cast()) });
        if hash.is_nil() {
            return Ok(Value::NIL);
        }
        let key = unsafe { intern_c_name(name) }?;
        Ok(crate::hash_object::lookup_entry(env, hash, key, false)?.unwrap_or(Value::NIL))
    })
}

/// # Safety
///
/// `args` is the frame's arguments, `name` NUL-terminated, and `payload`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_keyword_present_checked(
    env: crate::env::EnvRef,
    args: *const crate::args::NativeArgs,
    name: *const c_char,
    payload: &mut u64,
) -> Status {
    checked(payload, || {
        let hash = keyword_hash_or_nil(unsafe { crate::args::frame(args.cast()) });
        if hash.is_nil() {
            return Ok(Value::from_bool(false));
        }
        let key = unsafe { intern_c_name(name) }?;
        Ok(Value::from_bool(crate::hash_object::lookup_key(env, hash, key, false)?))
    })
}

/// # Safety
///
/// `args` is the frame's arguments, `without` holds `count` Symbols, and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_keyword_rest_checked(
    env: crate::env::EnvRef,
    args: *const crate::args::NativeArgs,
    count: u64,
    without: *const Value,
    payload: &mut u64,
) -> Status {
    checked(payload, || unsafe {
        crate::args::keyword_rest(
            env,
            keyword_hash_or_nil(crate::args::frame(args.cast())),
            crate::encoding::raw_slice_of(without, count as usize),
        )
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
        cursor.remove_keyword();
        return hash.to_bits();
    }
    value_or_abort(crate::hash_object::create_hash())
}

// `defined?` probes. An undefined result is reported as a plain Exception,
// which the surrounding probe region turns into nil.

fn undefined(env: crate::env::EnvRef) -> RubyResult<Value> {
    let class = crate::top_level_constant(env, c"Exception")?;
    let exception = crate::exception_object::allocate_exception(class.to_bits() as *mut c_void, Value::NIL)?;
    Err(RubyExit::Exception(exception.to_bits()))
}

/// # Safety
///
/// `receiver` is live, `name` NUL-terminated, and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_method_defined_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *const c_char,
    include_all: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    checked(payload, || {
        let name = unsafe { intern_c_name(name) }?;
        let hook = unsafe { intern_c_name(c"respond_to?".as_ptr()) }?;
        if crate::value::nat_rust_value_respond_to(env, receiver, name, hook, include_all != 0)?.is_truthy() {
            Ok(Value::NIL)
        } else {
            undefined(env)
        }
    })
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_global_defined_checked(env: crate::env::EnvRef, name: *const c_char, payload: &mut u64) -> Status {
    checked(payload, || {
        let name = unsafe { intern_c_name(name) }?;
        if crate::global_env::global_variable_defined(env, name)? {
            Ok(Value::NIL)
        } else {
            undefined(env)
        }
    })
}

/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_check_defined_checked(env: crate::env::EnvRef, value: Value, payload: &mut u64) -> Status {
    checked(payload, || if value.is_nil() { undefined(env) } else { Ok(Value::NIL) })
}

/// `alias $new $old`.
///
/// # Safety
///
/// Both names are live Symbols and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_alias_global_checked(env: crate::env::EnvRef, new_name: Value, old_name: Value, payload: &mut u64) -> Status {
    checked(payload, || crate::global_env::alias_global_variable(env, new_name, old_name))
}

/// An Integer literal too large for the compiler to emit as a fixnum.
///
/// # Safety
///
/// `digits` is a NUL-terminated decimal number.
#[no_mangle]
unsafe extern "C" fn nat_llvm_integer(digits: *const c_char) -> u64 {
    unsafe { crate::bignum::Owned::parse(digits, 10) }.into_value().to_bits()
}

/// Sets `$0` to the program's path at startup.
///
/// # Safety
///
/// `env` is the main frame and `path` NUL-terminated.
#[no_mangle]
unsafe extern "C" fn nat_llvm_set_zero(env: crate::env::EnvRef, path: *const c_char) {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    let outcome = (|| {
        let name = unsafe { intern_c_name(c"$0".as_ptr()) }?;
        let value = unsafe { crate::string_object::string_from_bytes(path.cast(), strlen(path), crate::string_object::utf8_encoding()) }?;
        let global = crate::global_env::global_env();
        let binding = crate::env::new_binding(env, Value::from_bits(global.main_obj() as u64))?;
        let constant = unsafe { intern_c_name(c"TOPLEVEL_BINDING".as_ptr()) }?;
        let object = Value::from_bits(global.class(crate::object::BuiltinClass::Object) as u64);
        let _lock = crate::gc::GcLock::new();
        crate::constant::nat_rust_assign_constant_locked(None, object, constant.to_bits() as *mut c_void, binding)?;
        crate::global_env::write_global_variable(env, name, value)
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
unsafe extern "C" fn nat_llvm_warn_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    message: *const c_char,
    verbose: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    checked(payload, || {
        if verbose != 0 && !crate::global_env::global_env().verbose() {
            return Ok(Value::NIL);
        }
        let text =
            unsafe { crate::string_object::string_from_bytes(message.cast(), strlen(message), crate::string_object::utf8_encoding()) }?;
        crate::send_with_arguments(env, receiver, c"warn", &[text])
    })
}

/// `-> {}`: makes the literal's Proc a lambda.
///
/// # Safety
///
/// `proc` is the Proc the compiler built for the literal.
#[no_mangle]
unsafe extern "C" fn nat_llvm_lambda(_env: crate::env::EnvRef, proc: Value) -> u64 {
    let block = crate::proc_object::proc_block(proc);
    if let Some(block) = block {
        crate::block::nat_rust_block_make_lambda(block);
    }
    value_or_abort(crate::proc_object::new_proc(block))
}

/// The frame's block as a Proc, or nil. With `nearest`, the block of the
/// nearest enclosing method.
///
/// # Safety
///
/// `env` is a live frame and `block` null or a live Block.
#[no_mangle]
unsafe extern "C" fn nat_llvm_push_block(env: crate::env::EnvRef, block: Option<crate::block::BlockRef>, nearest: core::ffi::c_int) -> u64 {
    let block = if nearest != 0 { crate::env::nat_rust_env_nearest_block(Some(env)) } else { block };
    if block.is_none() {
        return Value::NIL.to_bits();
    }
    value_or_abort(crate::proc_object::new_proc(block))
}

/// A String literal, cached in `cache` when the literal is frozen.
///
/// # Safety
///
/// `bytes` holds `size` bytes, `encoding` names an encoding, `cache` is null
/// or a process-lifetime slot, and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_string_checked(
    env: crate::env::EnvRef,
    bytes: *const c_char,
    size: u64,
    encoding: *const c_char,
    status: core::ffi::c_int,
    cache: *mut *mut c_void,
    payload: &mut u64,
) -> Status {
    checked(payload, || unsafe { crate::string_object::nat_rust_load_string_literal(env, bytes, size, encoding, status, cache) })
}

/// A Regexp literal, compiled once into `cache`.
///
/// # Safety
///
/// `bytes` holds `size` bytes, `cache` is a process-lifetime slot, and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_regexp_checked(
    env: crate::env::EnvRef,
    bytes: *const c_char,
    size: u64,
    options: core::ffi::c_int,
    encoding: core::ffi::c_int,
    cache: *mut *mut OnceCache,
    payload: &mut u64,
) -> Status {
    checked(payload, || {
        let mut detail = 0;
        let status = unsafe { crate::once_cache::nat_rust_cached_regexp(env, bytes, size, options, encoding, cache, &mut detail) };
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
    env: crate::env::EnvRef,
    source: Value,
    options: core::ffi::c_int,
    encoding: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    checked(payload, || crate::regexp_object::interpolated_regexp(env, source, options, encoding))
}

// Instance, class, and constant variables.

/// # Safety
///
/// `name` is a NUL-terminated string and `env` is live.
unsafe fn compiled_ivar(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *const c_char,
    value: Value,
    operation: crate::instance_variables::IvarOperation,
    payload: &mut u64,
) -> Status {
    checked_status(|| {
        let name = match unsafe { intern_c_name(name) } {
            Ok(name) => name,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        crate::write_value_outcome(
            crate::instance_variables::nat_rust_access_compiled_ivar(env, receiver, name.to_bits() as *mut c_void, value, operation),
            payload,
        )
    })
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_ivar_get_checked(env: crate::env::EnvRef, receiver: Value, name: *const c_char, payload: &mut u64) -> Status {
    unsafe { compiled_ivar(env, receiver, name, Value::NIL, crate::instance_variables::IvarOperation::Get, payload) }
}

/// # Safety
///
/// `name` is NUL-terminated, `payload` is writable, and `cache` is the
/// zero-initialized cache for this compiled ivar read.
#[no_mangle]
unsafe extern "C" fn nat_llvm_ivar_get_cached_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *const c_char,
    cache: *mut crate::instance_variables::IvarReadCache,
    payload: &mut u64,
) -> Status {
    checked(payload, || unsafe { crate::instance_variables::read_cached_ivar(env, receiver, cache, || intern_c_name(name)) })
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_ivar_set_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *const c_char,
    value: Value,
    payload: &mut u64,
) -> Status {
    unsafe { compiled_ivar(env, receiver, name, value, crate::instance_variables::IvarOperation::Set, payload) }
}

/// `defined?(@name)`: nil when set, else the undefined signal.
///
/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_ivar_defined_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *const c_char,
    payload: &mut u64,
) -> Status {
    let status = unsafe { compiled_ivar(env, receiver, name, Value::NIL, crate::instance_variables::IvarOperation::Defined, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let defined = Value::from_bits(*payload).is_truthy();
    checked(payload, || if defined { Ok(Value::NIL) } else { undefined(env) })
}

/// # Safety
///
/// `name` is a NUL-terminated string and `env` is live.
unsafe fn lexical_cvar(
    env: crate::env::EnvRef,
    name: *const c_char,
    value: Value,
    operation: crate::module_object::LexicalClassVariableOperation,
    payload: &mut u64,
) -> Status {
    let _lock = crate::gc::GcLock::new();
    checked_status(|| {
        let name = match unsafe { intern_c_name(name) } {
            Ok(name) => name,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let scope = crate::env::env_lexical_scope(env);
        crate::write_value_outcome(
            crate::module_object::nat_rust_lexical_cvar(env, scope, name.to_bits() as *mut c_void, value, operation),
            payload,
        )
    })
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_cvar_get_checked(
    env: crate::env::EnvRef,
    name: *const c_char,
    nil_default: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    use crate::module_object::LexicalClassVariableOperation::{Read, ReadOrNil};
    unsafe { lexical_cvar(env, name, Value::NIL, if nil_default != 0 { ReadOrNil } else { Read }, payload) }
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_cvar_set_checked(env: crate::env::EnvRef, name: *const c_char, value: Value, payload: &mut u64) -> Status {
    unsafe { lexical_cvar(env, name, value, crate::module_object::LexicalClassVariableOperation::Write, payload) }
}

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_const_set_checked(
    env: crate::env::EnvRef,
    namespace: Value,
    name: *const c_char,
    value: Value,
    strict: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    checked_status(|| {
        let name = match unsafe { intern_c_name(name) } {
            Ok(name) => name,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let global = crate::global_env::global_env();
        let object = Value::from_bits(global.class(crate::object::BuiltinClass::Object) as u64);
        let main = Value::from_bits(global.main_obj() as u64);
        let scope = crate::env::env_lexical_scope(env);
        {
            crate::constant::nat_rust_assign_compiled_constant(
                env,
                namespace,
                name.to_bits() as *mut c_void,
                value,
                strict != 0,
                scope,
                object,
                main,
                payload,
            )
        }
    })
}

// Array operations for splats and destructuring, and `case`/`in` matching.

/// # Safety
///
/// `array` is a compiler-owned Array and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_array_concat_checked(env: crate::env::EnvRef, array: Value, other: Value, payload: &mut u64) -> Status {
    checked_status(|| crate::write_value_outcome(nat_rust_append_splat(env, array, other), payload))
}

/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_to_array_checked(env: crate::env::EnvRef, value: Value, payload: &mut u64) -> Status {
    checked_status(|| crate::write_value_outcome(nat_rust_destructure_array(env, value), payload))
}

/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_case_equal_checked(
    env: crate::env::EnvRef,
    value: Value,
    pattern: Value,
    splat: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    checked_status(|| crate::write_value_outcome(nat_rust_case_equal(env, value, pattern, splat != 0), payload))
}

// Exception regions. The Rust drivers above run the compiled callbacks.

/// # Safety
///
/// The callbacks and frame are the compiled region's and `payload` is
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_rescue_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    body: Callback,
    handler: Callback,
    frame: *mut u64,
    retry_point: i64,
    payload: &mut u64,
) -> Status {
    checked_status(|| nat_rust_rescue_region(env, receiver, args, block, body, handler, frame, retry_point, payload))
}

/// # Safety
///
/// The callbacks and frame are the compiled region's and `payload` is
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_ensure_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    body: Callback,
    handler: Callback,
    frame: *mut u64,
    payload: &mut u64,
) -> Status {
    checked_status(|| nat_rust_ensure_region(env, receiver, args, block, body, handler, frame, payload))
}

/// # Safety
///
/// `cache` is a process-lifetime slot, the callback and frame are the
/// compiled region's, and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_once_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    cache: *mut *mut OnceCache,
    body: Callback,
    frame: *mut u64,
    payload: &mut u64,
) -> Status {
    checked_status(|| unsafe { nat_rust_once_region(env, receiver, args, block, cache, body, frame, payload) })
}

/// # Safety
///
/// `exception` is live, `patterns` an Array, and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_match_exception_checked(
    env: crate::env::EnvRef,
    exception: *mut c_void,
    patterns: Value,
    payload: &mut u64,
) -> Status {
    let status =
        checked_status(|| crate::write_value_outcome(crate::exception_object::nat_rust_match_exception(env, exception, patterns), payload));
    // A case-equality callback can collect while Rust reads the patterns;
    // keep both on the stack until the match is done.
    core::hint::black_box((exception, patterns));
    status
}

#[no_mangle]
extern "C" fn nat_llvm_rescued() -> u64 {
    Value::from_bool(crate::global_env::global_env().rescued()).to_bits()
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
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    probe: Callback,
    frame: *mut u64,
    kind: *const c_char,
    payload: &mut u64,
) -> Status {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    let mut defined = false;
    let status = checked_status(|| nat_rust_probe_defined(env, receiver, args, block, probe, frame, payload, &mut defined));
    if !matches!(status, Status::Ok) {
        return status;
    }
    checked(payload, || {
        if !defined {
            return Ok(Value::NIL);
        }
        let description =
            unsafe { crate::string_object::string_from_bytes(kind.cast(), strlen(kind), crate::string_object::utf8_encoding()) }?;
        crate::object::nat_rust_freeze_value(description);
        Ok(description)
    })
}

type RustCallable = unsafe extern "C" fn(crate::env::EnvRef, Value, *const Value, usize, &mut u64) -> Status;

/// Calls the Rust function a `rust_call!` macro names.
///
/// # Safety
///
/// `function` is a `rust_call!` export, `args` holds `argc` values, and
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_rust_call_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    function: RustCallable,
    args: *const Value,
    argc: usize,
    payload: &mut u64,
) -> Status {
    checked_status(|| unsafe { function(env, receiver, args, argc, payload) })
}

/// Forwards the remaining positional arguments after the explicit prefix.
///
/// # Safety
///
/// As for nat_llvm_rust_call_checked. The forwarding frame belongs to
/// this fiber and remains live until the call returns.
#[no_mangle]
unsafe extern "C" fn nat_llvm_rust_call_forward_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    function: RustCallable,
    prefix: *const Value,
    prefix_len: usize,
    frame: &crate::args::NativeArgs,
    payload: &mut u64,
) -> Status {
    checked_status(|| {
        let (start, len, _) = frame.window();
        let count = prefix_len + len;
        // A Ruby callback can relocate the argument stack. Keep a stable
        // snapshot in this frame, spilling to a Vec for large calls.
        let mut local = [Value::NIL; 8];
        let mut heap;
        let args = if let Some(slice) = local.get_mut(..count) {
            slice
        } else {
            heap = alloc::vec![Value::NIL; count];
            &mut heap[..]
        };
        if prefix_len != 0 {
            args[..prefix_len].copy_from_slice(unsafe { core::slice::from_raw_parts(prefix, prefix_len) });
        }
        if len != 0 {
            let stack = unsafe { &*crate::args::nat_rust_current_arg_stack() };
            args[prefix_len..].copy_from_slice(&stack.as_slice()[start..start + len]);
        }
        unsafe { function(env, receiver, args.as_ptr(), count, payload) }
    })
}

// Sends and yields from compiled code.

/// The Block a `&value` argument passes: none for nil, the Proc's block, or
/// the block of what `to_proc` returns.
fn block_from_value(env: crate::env::EnvRef, value: Value) -> RubyResult<Option<crate::block::BlockRef>> {
    use crate::errors::{raise, Part};
    if value.is_nil() {
        return Ok(None);
    }
    let is_proc = |value: Value| crate::object::type_of(value) == crate::object::PROC;
    if is_proc(value) {
        return Ok(crate::proc_object::proc_block(value));
    }
    if !crate::responds_to(env, value, c"to_proc")? {
        return raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), Part::ClassOf(value), Part::Text(b" into Proc")]);
    }
    let proc = crate::send_with_arguments(env, value, c"to_proc", &[])?;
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
        );
    }
    Ok(crate::proc_object::proc_block(proc))
}

/// Keyword mode at a compiled call site: 0 for positional arguments, 1
/// for explicit keywords, and 2 for a positional splat that may forward
/// a ruby2_keywords hash.
fn push_call_arguments(
    env: crate::env::EnvRef,
    source: crate::args::ArgsSource<'_>,
    keywords: core::ffi::c_int,
) -> RubyResult<crate::args::Args> {
    let mut frame = crate::args::Args::push(source, keywords == 1)?;
    if keywords == 2 {
        frame.promote_splat_keywords(env)?;
    }
    Ok(frame)
}

/// Pushes the call's arguments as a frame and sends `name` with them. A
/// setter send returns the assigned value, its last argument.
///
/// # Safety
///
/// `env` is the live current frame and `name` is a NUL-terminated string.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
unsafe fn compiled_send(
    env: crate::env::EnvRef,
    caller: Value,
    receiver: Value,
    name: *const c_char,
    cache: *const AtomicPtr<c_void>,
    source: crate::args::ArgsSource<'_>,
    keywords: core::ffi::c_int,
    public_only: bool,
    block: Value,
    setter: bool,
    catches_break: bool,
    payload: &mut u64,
) -> Status {
    checked_status(|| {
        let prepared = (|| {
            let name = unsafe { compiled_method_name(name, cache) }?;
            let block = block_from_value(env, block)?;
            let mut frame = crate::args::Args::push(source, keywords == 1)?;
            let assigned = if setter { frame.last() } else { None };
            if keywords == 2 {
                frame.promote_splat_keywords(env)?;
            }
            Ok((name, block, frame, assigned))
        })();
        let (name, block, frame, assigned) = match prepared {
            Ok(parts) => parts,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let profile_start =
            if crate::native_profiler::nat_rust_profiler_enabled() { Some(crate::native_profiler::nat_rust_profiler_now()) } else { None };
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), frame.has_keywords());
        let target = if catches_break { block } else { None };
        let status = crate::block::with_break_target(env, target, payload, |payload| {
            let status = crate::value::send_from_compiled_code(
                env,
                receiver,
                crate::symbol_object::SymbolRef::expect(name),
                &args,
                block,
                public_only,
                caller,
                payload,
            );
            if let (Status::Ok, Some(assigned)) = (&status, assigned) {
                *payload = assigned.to_bits();
            }
            status
        });
        if let Some(start) = profile_start {
            let kind = if public_only { crate::native_profiler::EventKind::PublicSend } else { crate::native_profiler::EventKind::Send };
            let arguments = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), frame.has_keywords());
            crate::native_profiler::record_send(kind, receiver, name, &arguments, start);
        }
        status
    })
}

/// # Safety
///
/// For nonzero `argc`, `argv` must hold that many readable values outside the
/// fiber's argument stack. LLVM's `argument_array` uses a separate alloca.
/// Forwarded arguments use `nat_llvm_send_dynamic_checked` with stack offsets.
/// `name` and `file` are NUL-terminated and `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_send_checked(
    env: crate::env::EnvRef,
    caller: Value,
    receiver: Value,
    name: *const c_char,
    argc: u64,
    argv: *const Value,
    public_only: core::ffi::c_int,
    keywords: core::ffi::c_int,
    file: *const c_char,
    line: u64,
    block: Value,
    setter: core::ffi::c_int,
    catches_break: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    unsafe {
        nat_llvm_send_checked_cached(
            env,
            caller,
            receiver,
            name,
            core::ptr::null(),
            argc,
            argv,
            public_only,
            keywords,
            file,
            line,
            block,
            setter,
            catches_break,
            payload,
        )
    }
}

/// # Safety
/// Same as nat_llvm_send_checked. When non-null the cache is a writable
/// slot dedicated to this method name in the compiled unit.
#[no_mangle]
unsafe extern "C" fn nat_llvm_send_checked_cached(
    env: crate::env::EnvRef,
    caller: Value,
    receiver: Value,
    name: *const c_char,
    cache: *const AtomicPtr<c_void>,
    argc: u64,
    argv: *const Value,
    public_only: core::ffi::c_int,
    keywords: core::ffi::c_int,
    file: *const c_char,
    line: u64,
    block: Value,
    setter: core::ffi::c_int,
    catches_break: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    unsafe { crate::env::set_location(env, file, line as usize) };
    let values = unsafe { crate::encoding::raw_slice_of(argv, argc as usize) };
    // Ordinary positional sends need no block conversion, setter result or break target.
    if keywords == 0 && block.is_nil() && setter == 0 && !crate::native_profiler::nat_rust_profiler_enabled() {
        if let [other] = values {
            if let (Some(left), Some(right)) = (receiver.as_fixnum(), other.as_fixnum()) {
                let op = unsafe { core::ffi::CStr::from_ptr(name) };
                if let Some(value) = crate::integer_methods::try_fixnum_operator(op, left, right) {
                    *payload = value.to_bits();
                    return Status::Ok;
                }
            }
        }
        let name = match unsafe { compiled_method_name(name, cache) } {
            Ok(name) => crate::symbol_object::SymbolRef::expect(name),
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let frame = match crate::args::Args::push_values(values, false) {
            Ok(frame) => frame,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        return crate::value::send_from_compiled_code(env, receiver, name, &args, None, public_only != 0, caller, payload);
    }
    let source = crate::args::ArgsSource::Values(values);
    unsafe {
        compiled_send(
            env,
            caller,
            receiver,
            name,
            cache,
            source,
            keywords,
            public_only != 0,
            block,
            setter != 0,
            catches_break != 0,
            payload,
        )
    }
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
    env: crate::env::EnvRef,
    caller: Value,
    receiver: Value,
    name: *const c_char,
    array: Value,
    forwarded: *const crate::args::NativeArgs,
    public_only: core::ffi::c_int,
    keywords: core::ffi::c_int,
    file: *const c_char,
    line: u64,
    block: Value,
    setter: core::ffi::c_int,
    catches_break: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    unsafe { crate::env::set_location(env, file, line as usize) };
    let (source, keywords) = if forwarded.is_null() {
        (crate::args::ArgsSource::array(array), keywords)
    } else {
        let (start, len, has_keywords) = unsafe { (*forwarded).cursor.window() };
        (crate::args::ArgsSource::stack(start, len), i32::from(has_keywords))
    };
    unsafe {
        compiled_send(
            env,
            caller,
            receiver,
            name,
            core::ptr::null(),
            source,
            keywords,
            public_only != 0,
            block,
            setter != 0,
            catches_break != 0,
            payload,
        )
    }
}

#[no_mangle]
extern "C" fn nat_llvm_check_eval_yield(env: crate::env::EnvRef, invalid: i32, payload: &mut u64) -> Status {
    checked(payload, || {
        if invalid != 0 || crate::env::nat_rust_env_current_method(Some(env)).is_none() {
            return crate::errors::raise(env, c"SyntaxError", &[crate::errors::Part::Text(b"Invalid yield")]);
        }
        Ok(Value::NIL)
    })
}

fn compiled_yield(env: crate::env::EnvRef, source: crate::args::ArgsSource<'_>, keywords: core::ffi::c_int, payload: &mut u64) -> Status {
    checked_status(|| {
        let prepared = (|| {
            let block = crate::env::nat_rust_env_nearest_block(Some(env));
            if block.is_none() {
                return crate::errors::raise(env, c"LocalJumpError", &[crate::errors::Part::Text(b"no block given (yield)")]);
            }
            let frame = push_call_arguments(env, source, keywords)?;
            Ok((block, frame))
        })();
        let (block, frame) = match prepared {
            Ok(parts) => parts,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), frame.has_keywords());
        {
            crate::block::nat_rust_run_block_checked(block, env, &args, None, Value::NIL, false, payload)
        }
    })
}

/// # Safety
///
/// For nonzero `argc`, `argv` must hold that many readable values outside the
/// fiber's argument stack. LLVM's `argument_array` uses a separate alloca.
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_yield_checked(
    env: crate::env::EnvRef,
    argc: u64,
    argv: *const Value,
    keywords: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    let source = crate::args::ArgsSource::Values(unsafe { crate::encoding::raw_slice_of(argv, argc as usize) });
    compiled_yield(env, source, keywords, payload)
}

/// # Safety
///
/// `array` is an Array and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_yield_array_checked(
    env: crate::env::EnvRef,
    array: Value,
    keywords: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    compiled_yield(env, crate::args::ArgsSource::array(array), keywords, payload)
}

// Constants, block arguments, non-local jumps, and class-level operations.

/// # Safety
///
/// `name` is NUL-terminated and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_const_checked(
    env: crate::env::EnvRef,
    namespace: Value,
    _receiver: Value,
    name: *const c_char,
    strict: core::ffi::c_int,
    raise: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    use crate::constant::{LookupMode, MissingConstant};
    checked_status(|| {
        let name = match unsafe { intern_c_name(name) } {
            Ok(name) => name,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let global = crate::global_env::global_env();
        let mode = if strict != 0 { LookupMode::Qualified } else { LookupMode::Lexical };
        let failure = if raise != 0 { MissingConstant::Raise } else { MissingConstant::CallHook };
        let mut present = false;
        {
            crate::constant::nat_rust_read_compiled_constant(
                env,
                namespace,
                crate::env::env_lexical_scope(env),
                name.to_bits() as *mut c_void,
                mode,
                failure,
                true,
                global.class(crate::object::BuiltinClass::Object),
                global.class(crate::object::BuiltinClass::BasicObject),
                &mut present,
                payload,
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
    env: crate::env::EnvRef,
    args: *const crate::args::NativeArgs,
    min: i64,
    max: i64,
    autosplat: core::ffi::c_int,
    keywords: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    let cursor = unsafe { &(*args).cursor };
    let in_method = crate::env::env_method(env).is_some();
    checked_status(|| {
        crate::args::nat_rust_project_block_args(
            env,
            cursor.start(),
            cursor.size(keywords != 0),
            min as isize,
            max as isize,
            autosplat != 0,
            in_method,
            payload,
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
unsafe extern "C" fn nat_llvm_jump_checked(
    env: crate::env::EnvRef,
    value: Value,
    is_return: core::ffi::c_int,
    point: i64,
    payload: &mut u64,
) -> Status {
    checked(payload, || {
        let exception = crate::exception_object::local_jump_error(env, value, is_return != 0, point)?;
        Err(RubyExit::Exception(exception))
    })
}

/// A Ruby return exits its lexical method, lambda, or file invocation.
#[no_mangle]
unsafe extern "C" fn nat_llvm_return_checked(env: crate::env::EnvRef, value: Value, payload: &mut u64) -> Status {
    let point = crate::env::active_return_target(env);
    unsafe { nat_llvm_jump_checked(env, value, 1, point, payload) }
}

/// A block break exits its original call while that call is active.
/// After the call returns it raises an ordinary LocalJumpError.
///
/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_block_break_checked(env: crate::env::EnvRef, value: Value, payload: &mut u64) -> Status {
    match crate::env::current_block(env) {
        Some(block) if !crate::block::block_is_lambda(block) => {
            let point = crate::block::break_target(block);
            unsafe { nat_llvm_jump_checked(env, value, 0, point, payload) }
        }
        // A lambda or a block installed as a method exits its own invocation.
        _ => unsafe { nat_llvm_return_checked(env, value, payload) },
    }
}

/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_singleton_class_checked(env: crate::env::EnvRef, object: Value, payload: &mut u64) -> Status {
    checked_status(|| crate::write_value_outcome(crate::object::nat_rust_singleton_class(env, object), payload))
}

/// `alias new old` in the current class body or method.
///
/// # Safety
///
/// `payload` is writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_alias_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    new_name: Value,
    old_name: Value,
    payload: &mut u64,
) -> Status {
    checked_status(|| {
        let require_symbol = |name: Value| {
            if crate::object::type_of(name) == crate::object::SYMBOL {
                return Ok(());
            }
            crate::errors::raise(
                env,
                c"TypeError",
                &[
                    crate::errors::Part::Text(b"no implicit conversion of "),
                    crate::errors::Part::ClassOf(name),
                    crate::errors::Part::Text(b" into Symbol"),
                ],
            )
        };
        let symbols = require_symbol(new_name).and_then(|_| require_symbol(old_name));
        if let Err(exit) = symbols {
            return write_value_outcome(Err(exit), payload);
        }
        let global = crate::global_env::global_env();
        let main_class = if receiver.to_bits() == global.main_obj() as u64 {
            Value::from_bits(crate::object::value_class(receiver) as u64)
        } else {
            Value::NIL
        };
        let supported = !matches!(crate::object::type_of(receiver), crate::object::FLOAT | crate::object::SYMBOL | crate::object::INTEGER);
        let instance_eval = unsafe { crate::fiber_object::instance_eval_slot().read() };
        let module_body = crate::module_object::is_module(receiver) && instance_eval.is_null();
        {
            crate::object::nat_rust_method_alias(
                env,
                receiver,
                main_class,
                supported,
                module_body,
                new_name.to_bits() as *mut c_void,
                old_name.to_bits() as *mut c_void,
                payload,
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
unsafe extern "C" fn nat_llvm_undef_method_checked(env: crate::env::EnvRef, receiver: Value, name: Value, payload: &mut u64) -> Status {
    let owner =
        if crate::module_object::is_module(receiver) { receiver } else { Value::from_bits(crate::object::value_class(receiver) as u64) };
    checked_status(|| crate::write_value_outcome(crate::module_object::nat_rust_module_undefine_method(env, owner, name), payload))
}

/// Merges a `**other` into the keyword Hash being built.
///
/// # Safety
///
/// `hash` is the Hash being built and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_hash_merge_checked(env: crate::env::EnvRef, hash: Value, other: Value, payload: &mut u64) -> Status {
    if other.is_nil() {
        *payload = hash.to_bits();
        return Status::Ok;
    }
    checked_status(|| {
        let frame = match crate::args::Args::push_values(core::slice::from_ref(&other), false) {
            Ok(frame) => frame,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let block = crate::Block::empty(env);
        let result = crate::hash_object::merge(
            env,
            &block,
            hash,
            true,
            unsafe { crate::rust_method::MethodArgs::from_frame(core::ptr::addr_of!(args).cast()) },
            1,
        );
        write_value_outcome(result, payload)
    })
}

/// `pattern === exception` for a `rescue` clause.
pub(crate) fn nat_rust_rescue_case_equal(env: crate::env::EnvRef, pattern: Value, exception: Value) -> RubyResult<Value> {
    let outcome = (|| {
        let name = crate::value::intern_method_name(c"===")?;
        let frame = crate::args::Args::push_values(core::slice::from_ref(&exception), false)?;
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let mut detail = 0;
        let status = {
            crate::value::send_from_compiled_code(
                env,
                pattern,
                crate::symbol_object::SymbolRef::expect(name),
                &args,
                None,
                false,
                Value::NIL,
                &mut detail,
            )
        };
        read_value_outcome(status, detail)
    })();
    outcome
}

// Blocks and methods compiled from Ruby. A compiled body is an LLVM function
// with this signature; its block's closure keeps the function's address and
// the jump targets in three local slots.

type LlvmCheckedFn = unsafe extern "C" fn(crate::env::EnvRef, Value, *mut c_void, Option<crate::block::BlockRef>, &mut u64) -> Status;

#[no_mangle]
extern "C" fn nat_llvm_is_binding(receiver: Value) -> bool {
    crate::env::is_binding(receiver)
}

// The compiler emits a permanent NUL-terminated list of local names and
// a regular checked Ruby function for the parsed literal.
#[no_mangle]
unsafe extern "C" fn nat_llvm_binding_eval(
    env: crate::env::EnvRef,
    binding: Value,
    body: LlvmCheckedFn,
    locals: *const c_char,
    payload: &mut u64,
) -> Status {
    let names = unsafe { core::ffi::CStr::from_ptr(locals) }.to_bytes();
    let (frame, receiver) = crate::env::literal_eval_frame(binding, names);
    crate::env::set_env_caller(frame, Some(env));
    let mut args = crate::args::NativeArgs::empty();
    let status = unsafe { body(frame, receiver, core::ptr::addr_of_mut!(args).cast(), None, payload) };
    crate::env::set_env_caller(frame, None);
    status
}

#[no_mangle]
unsafe extern "C" fn nat_llvm_eval_read(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *const c_char,
    depth: u64,
    index: i64,
    payload: &mut u64,
) -> Status {
    checked(payload, || {
        let name = unsafe { core::ffi::CStr::from_ptr(name) };
        if let Some((scope, index)) = crate::env::local_slot(env, name.to_bytes()) {
            let _lock = crate::gc::GcLock::new();
            return Ok(crate::env::env_variable(scope, index));
        }
        if index >= 0 {
            let _lock = crate::gc::GcLock::new();
            return Ok(crate::env::env_variable(llvm_outer(env, depth), index as usize));
        }
        // A bare identifier that isn't a captured local is a method call.
        crate::send_without_arguments(env, receiver, name)
    })
}

#[no_mangle]
unsafe extern "C" fn nat_llvm_eval_write(
    env: crate::env::EnvRef,
    name: *const c_char,
    depth: u64,
    index: u64,
    value: Value,
    payload: &mut u64,
) -> Status {
    checked(payload, || {
        let name = unsafe { core::ffi::CStr::from_ptr(name) };
        let (scope, index) = crate::env::local_slot(env, name.to_bytes()).unwrap_or_else(|| (llvm_outer(env, depth), index as usize));
        let _lock = crate::gc::GcLock::new();
        crate::env::set_env_variable(scope, index, value);
        Ok(value)
    })
}

/// Runs a compiled method or block body, consuming a local `next`.
///
/// # Safety
///
/// `env` is the frame of a block made by `llvm_block`, and its closure
/// holds the compiled function and jump target. The other arguments are what that compiled
/// body expects.
unsafe extern "C" fn llvm_block_callback(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let Some(closure) = crate::env::env_outer(env) else { crate::abort() };
    let (function, next_point) = crate::env::compiled_body(closure);
    let run = |payload: &mut u64| unsafe { function(env, receiver, args, block, payload) };
    let status = if crate::env::current_block(env).is_none_or(crate::block::block_is_lambda) {
        crate::env::with_return_target(env, payload, run)
    } else {
        run(payload)
    };
    if matches!(status, Status::RubyException) && matches_jump(*payload, next_point) {
        return crate::method::nat_rust_method_exit_value(env, *payload, payload);
    }
    status
}

/// A Block running `function`. With `capture`, it closes over a copy of
/// `env` (sharing its locals); a method body captures nothing.
///
/// # Safety
///
/// `env` is live, `function` is a compiled block body, and `parameters` is null
/// or static descriptors.
#[allow(clippy::too_many_arguments)]
unsafe fn llvm_block(
    env: crate::env::EnvRef,
    receiver: Value,
    function: LlvmCheckedFn,
    arity: core::ffi::c_int,
    capture: bool,
    next_point: i64,
    parameters: *const c_void,
) -> crate::block::BlockRef {
    let captured = crate::env::compiled_closure(env, capture, function, next_point);
    unsafe { crate::block::checked_block(receiver, captured, llvm_block_callback, arity, parameters) }
}

/// A block literal as a Proc.
///
/// # Safety
///
/// `function` is a compiled block body, `parameters` null or static
/// descriptors, and `file` NUL-terminated.
#[no_mangle]
unsafe extern "C" fn nat_llvm_block_checked(
    env: crate::env::EnvRef,
    receiver: Value,
    function: LlvmCheckedFn,
    arity: core::ffi::c_int,
    next_point: i64,
    parameters: *const c_void,
    file: *const c_char,
    line: u64,
) -> u64 {
    let block = unsafe { llvm_block(env, receiver, function, arity, true, next_point, parameters) };
    unsafe { crate::env::set_location(crate::block::block_env(block), file, line as usize) };
    value_or_abort(crate::proc_object::new_proc(Some(block)))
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
    env: crate::env::EnvRef,
    target: Value,
    name: *const c_char,
    function: LlvmCheckedFn,
    arity: core::ffi::c_int,
    file: *const c_char,
    line: u64,
    parameters: *const c_void,
    payload: &mut u64,
) -> Status {
    use crate::object::MethodDefinitionTarget;
    unsafe { crate::env::set_location(env, file, line as usize) };
    checked_status(|| {
        let name = match unsafe { intern_c_name(name) } {
            Ok(name) => name,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let block = unsafe { llvm_block(env, target, function, arity, false, 0, parameters) };
        let global = crate::global_env::global_env();
        let instance_eval = crate::object::instance_eval_target(target);
        let top_level = target.to_bits() == global.main_obj() as u64;
        let class = Value::from_bits(crate::object::value_class(target) as u64);
        let name_cell = name.to_bits() as *mut c_void;
        let define = |owner| crate::module_object::define_block_body(env, owner, name_cell, block, None);
        let outcome =
            match crate::object::nat_rust_method_definition_target(crate::module_object::is_module(target), instance_eval, top_level) {
                MethodDefinitionTarget::Module => define(target),
                MethodDefinitionTarget::Class => define(class),
                MethodDefinitionTarget::Singleton => (|| {
                    let singleton = crate::object::nat_rust_singleton_class(env, target)?;
                    if crate::object::value_is_frozen(singleton) {
                        return crate::errors::raise(
                            env,
                            c"FrozenError",
                            &[crate::errors::Part::Text(b"can't modify frozen object: "), crate::errors::Part::Display(target)],
                        );
                    }
                    define(singleton)
                })(),
                MethodDefinitionTarget::TopLevel => {
                    let visibility = global.top_level_method_visibility() as u32;
                    crate::module_object::define_block_body(env, class, name_cell, block, Some(visibility))
                }
            };
        write_value_outcome(outcome, payload)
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
    env: crate::env::EnvRef,
    receiver: Value,
    name: *const c_char,
    path: *const c_char,
    function: LlvmCheckedFn,
    payload: &mut u64,
) -> Status {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    checked_status(|| {
        let prepared = (|| {
            let global = crate::global_env::global_env();
            let owner = if receiver.to_bits() == global.main_obj() as u64 {
                Value::from_bits(global.class(crate::object::BuiltinClass::Object) as u64)
            } else if crate::module_object::is_module(receiver) {
                receiver
            } else {
                return crate::errors::raise(
                    env,
                    c"TypeError",
                    &[crate::errors::Part::Inspect(receiver), crate::errors::Part::Text(b" is not a class/module")],
                );
            };
            let name = unsafe { intern_c_name(name) }?;
            let path =
                unsafe { crate::string_object::string_from_bytes(path.cast(), strlen(path), crate::string_object::utf8_encoding()) }?;
            Ok((owner, name, path))
        })();
        let (owner, name, path) = match prepared {
            Ok(parts) => parts,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let loader = unsafe { llvm_block(env, receiver, function, 0, false, 0, core::ptr::null()) };
        let lock = crate::gc::GcLock::new();
        let owner_module = crate::module_object::ModuleRef::from_value(owner).unwrap_or_else(|| crate::abort());
        crate::write_value_outcome(
            crate::constant::register_autoload(&lock, env, owner_module, crate::symbol_object::SymbolRef::expect(name), loader, path),
            payload,
        )
    })
}

// Loading compiled files and running class bodies.

/// Interns the file's feature name and, for a require, claims it. The
/// payload is whether the file should run.
///
/// # Safety
///
/// `path` is a NUL-terminated string and `env` is live.
unsafe fn prepare_load(
    env: crate::env::EnvRef,
    path: *const c_char,
    require_once: bool,
    filename: &mut *mut c_void,
    payload: &mut u64,
) -> Status {
    let name = match unsafe { intern_c_name(path) } {
        Ok(name) => name,
        Err(exit) => return write_value_outcome(Err(exit), payload),
    };
    *filename = name.to_bits() as *mut c_void;
    if !require_once {
        *payload = Value::from_bool(true).to_bits();
        return Status::Ok;
    }
    let _lock = crate::gc::GcLock::new();
    crate::write_value_outcome(crate::global_env::loaded_files::begin_require(env, name.to_bits() as *mut c_void), payload)
}

/// Runs a loaded file's body at the top level of the main object.
///
/// # Safety
///
/// `path` is a NUL-terminated string that stays valid for the rest of the
/// program, and `body` is the compiled body of that file.
unsafe fn execute_loaded_file(env: crate::env::EnvRef, path: *const c_char, body: LoadedFile, payload: &mut u64) -> Status {
    let global = crate::global_env::global_env();
    let Some(main_env) = global.main_env() else { crate::abort() };
    let scope = crate::env::env_lexical_scope(main_env);
    let mut loaded = crate::env::StackEnv::body_frame(Some(env), scope, null_mut(), path);
    let mut args = crate::args::NativeArgs::empty();
    let frame = loaded.as_env();
    crate::env::with_return_target(frame, payload, |payload| unsafe {
        body(frame, Value::from_bits(global.main_obj() as u64), core::ptr::addr_of_mut!(args).cast(), None, payload)
    })
}

// Releases a require claimed by a file that failed to load.
fn cancel_loaded_file(env: crate::env::EnvRef, filename: *mut c_void) -> RubyResult<u64> {
    let _lock = crate::gc::GcLock::new();
    crate::global_env::loaded_files::cancel_require(env, filename)
}

/// `require`/`load` of a file the compiler built in.
///
/// # Safety
///
/// `path` is NUL-terminated, `body` is the compiled file, and `payload` is
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_load_checked(
    env: crate::env::EnvRef,
    path: *const c_char,
    body: LoadedFile,
    require_once: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    checked_status(|| unsafe { nat_rust_load_file(env, path, body, require_once != 0, payload) })
}

/// Runs a class or module body with the module as self, in a scope nested in
/// the caller's.
///
/// # Safety
///
/// `body` is a compiled class or module body.
unsafe fn eval_type(env: crate::env::EnvRef, module: Value, body: LlvmCheckedFn, payload: &mut u64) -> Status {
    let module_cell = module.to_bits() as *mut c_void;
    let scope = crate::lexical_scope::allocate_lexical_scope(crate::env::env_lexical_scope(env), module_cell);
    let mut frame = crate::env::StackEnv::body_frame(Some(env), Some(scope), module_cell, core::ptr::null());
    let mut args = crate::args::NativeArgs::empty();
    // A class or module body establishes its own method definition target.
    let slot = crate::fiber_object::instance_eval_slot();
    let previous = unsafe { slot.replace(core::ptr::null_mut()) };
    let _guard = crate::EvalScopeGuard { slot, previous };
    let status = unsafe { body(frame.as_env(), module, core::ptr::addr_of_mut!(args).cast(), None, payload) };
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
    env: crate::env::EnvRef,
    namespace: Value,
    receiver: Value,
    name: *const c_char,
    superclass: Value,
    body: LlvmCheckedFn,
    is_private: core::ffi::c_int,
    is_module: core::ffi::c_int,
    explicit_superclass: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    const STRICT: core::ffi::c_int = 1;
    const STRICT_PRIVATE: core::ffi::c_int = 2;
    let status = checked_status(|| {
        let name = match unsafe { intern_c_name(name) } {
            Ok(name) => name,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        // An unqualified class declaration in eval uses the binding's lexical
        // namespace even when self is an instance of that class.
        let namespace = if is_private != 0 && namespace.to_bits() == receiver.to_bits() {
            crate::env::env_lexical_scope(env)
                .map(|scope| Value::from_bits(crate::lexical_scope::links(scope).1 as u64))
                .unwrap_or(namespace)
        } else {
            namespace
        };
        let mode = if is_private != 0 { STRICT_PRIVATE } else { STRICT };
        crate::write_value_outcome(
            crate::object::nat_rust_define_type(
                env,
                namespace,
                receiver,
                name.to_bits() as *mut c_void,
                mode,
                superclass,
                is_module != 0,
                explicit_superclass != 0,
            ),
            payload,
        )
    });
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { eval_type(env, Value::from_bits(*payload), body, payload) }
}

/// `class << object`: runs the body in the object's singleton class.
///
/// # Safety
///
/// `body` is the compiled body and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_with_singleton_checked(
    env: crate::env::EnvRef,
    object: Value,
    body: LlvmCheckedFn,
    payload: &mut u64,
) -> Status {
    let status = checked_status(|| crate::write_value_outcome(crate::object::nat_rust_singleton_class(env, object), payload));
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { eval_type(env, Value::from_bits(*payload), body, payload) }
}

/// `module_eval` with a string: constants in the string resolve in the
/// receiver when it is a module.
///
/// # Safety
///
/// `env` is the evaluated code's frame.
#[no_mangle]
unsafe extern "C" fn nat_llvm_module_eval_string_scope(env: crate::env::EnvRef, receiver: Value) {
    if crate::module_object::is_module(receiver) {
        let scope = crate::lexical_scope::allocate_lexical_scope(crate::env::env_lexical_scope(env), receiver.to_bits() as *mut c_void);
        crate::env::set_env_lexical_scope(env, Some(scope));
    }
}

/// Runs one region callback of a rescue, ensure, once, or defined? driver.
/// Compiled callbacks report every exit as a status.
///
/// # Safety
///
/// `callback` is a compiled region callback, and `env`, `args`, `block`, and
/// `frame` are the live handles of the compiled frame it belongs to.
/// `exception` is 0 or a live exception.
#[allow(clippy::too_many_arguments)]
unsafe fn nat_rust_call_region(
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    callback: Callback,
    frame: *mut u64,
    exception: u64,
    payload: &mut u64,
) -> Status {
    unsafe { callback(env, receiver, args, block, frame, exception as *mut c_void, payload) }
}

// The common loop path has no Rust callback frame. Keep the interrupt
// check on its back edge, including loops whose bodies never send.
#[no_mangle]
extern "C" fn nat_llvm_loop_checkpoint(env: crate::env::EnvRef, payload: &mut u64) -> Status {
    crate::write_value_outcome(
        crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::NonBlocking),
        payload,
    )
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
    env: crate::env::EnvRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    body: Callback,
    frame: *mut u64,
    exception: *mut c_void,
    branch: *mut LoopBranch,
    break_target: i64,
    next_point: i64,
    redo_point: i64,
    payload: &mut u64,
) -> Status {
    unsafe { branch.write(LoopBranch::Continue) };
    let status = checked_status(|| {
        let status = nat_llvm_loop_checkpoint(env, payload);
        if !matches!(status, Status::Ok) {
            return status;
        }
        unsafe { body(env, receiver, args, block, frame, exception, payload) }
    });
    if !matches!(status, Status::RubyException) {
        return status;
    }
    let taken = nat_rust_loop_branch(*payload, break_target, next_point, redo_point);
    let (continuing, breaking) = (matches!(taken, LoopBranch::Continue), matches!(taken, LoopBranch::Break));
    unsafe { branch.write(taken) };
    if continuing {
        status
    } else if breaking {
        checked_status(|| crate::method::nat_rust_method_exit_value(env, *payload, payload))
    } else {
        Status::Ok
    }
}

// `super`.

/// Calls the method `super` resolves to from the current method, with the
/// given arguments and block.
pub(crate) fn call_super(
    env: crate::env::EnvRef,
    receiver: Value,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    use crate::errors::{raise, Part};
    let Some(current) = crate::env::nat_rust_env_current_method(Some(env)) else {
        let outcome: RubyResult<Value> = raise(env, c"NoMethodError", &[Part::Text(b"super called outside of method")]);
        return write_value_outcome(outcome, payload);
    };
    let mut lookup = crate::method::SuperLookup { env, class: crate::object::dispatch_class(receiver), name: null_mut() };
    let method = match crate::method::resolve_super(&mut lookup, current) {
        Ok(method) => method,
        Err(exit) => return write_value_outcome(Err(exit), payload),
    };
    let Some(method) = method else {
        let name = Value::from_bits(lookup.name as u64);
        // Like MRI: "class X", "an instance of Y", or, for an object with
        // its own singleton methods, its inspect.
        let has_singleton =
            !crate::module_object::is_module(receiver) && crate::object::dispatch_class(receiver) != crate::object::value_class(receiver);
        let outcome: RubyResult<Value> = (|| {
            let label = if has_singleton {
                crate::send_with_arguments(env, receiver, c"inspect", &[])?
            } else {
                crate::value::missing_method_receiver_label(env, receiver)?
            };
            raise(
                env,
                c"NoMethodError",
                &[Part::Text(b"super: no superclass method '"), Part::Display(name), Part::Text(b"' for "), Part::Display(label)],
            )
        })();
        return write_value_outcome(outcome, payload);
    };
    args.drop_empty_keywords();
    crate::method::nat_rust_invoke_bound_method(env, receiver, method, args, block, payload)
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
    env: crate::env::EnvRef,
    receiver: Value,
    array: Value,
    forwarded: *const crate::args::NativeArgs,
    block: Value,
    default_block: Option<crate::block::BlockRef>,
    with_block: core::ffi::c_int,
    keywords: core::ffi::c_int,
    catches_break: core::ffi::c_int,
    payload: &mut u64,
) -> Status {
    checked_status(|| {
        let prepared = (|| {
            let block = if with_block != 0 { block_from_value(env, block)? } else { default_block };
            let frame = if !forwarded.is_null() {
                let forwarded = unsafe { &*forwarded };
                let has_keywords = forwarded.cursor.window().2;
                let source = crate::args::ArgsSource::stack(forwarded.original_start, forwarded.original_size);
                crate::args::Args::push(source, has_keywords)?
            } else if array.is_nil() {
                // A zsuper outside a method has no arguments to forward.
                crate::args::Args::push_values(&[], false)?
            } else {
                push_call_arguments(env, crate::args::ArgsSource::array(array), keywords)?
            };
            Ok((block, frame))
        })();
        let (block, frame) = match prepared {
            Ok(parts) => parts,
            Err(exit) => return write_value_outcome(Err(exit), payload),
        };
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), frame.has_keywords());
        let target = if catches_break != 0 { block } else { None };
        crate::block::with_break_target(env, target, payload, |payload| call_super(env, receiver, &args, block, payload))
    })
}

// Entering compiled code: the program's top level, a REPL input, and a
// shared library's or object's initializer. Each entry returns a status.

type ProgramEntry = unsafe extern "C" fn(crate::env::EnvRef, Value, &mut u64) -> Status;

/// Runs a file's top level. A `return` at the top level ends it with the
/// returned value.
///
/// # Safety
///
/// `body` is the compiled file and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_run_entry(env: crate::env::EnvRef, receiver: Value, body: ProgramEntry, payload: &mut u64) -> Status {
    checked_status(|| crate::env::with_return_target(env, payload, |payload| unsafe { body(env, receiver, payload) }))
}

/// Runs a shared library's or object's top level in a frame of its own under
/// the loader's environment.
///
/// # Safety
///
/// `entry` is the library's compiled entry and `payload` writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_run_library_initializer(
    env: crate::env::EnvRef,
    receiver: Value,
    entry: ProgramEntry,
    payload: &mut u64,
) -> Status {
    let file_env = crate::env::nat_rust_copy_env(env);
    crate::env::set_env_caller(file_env, crate::env::caller_environment(env));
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
    initializer: ProgramEntry,
    env: crate::env::EnvRef,
    receiver: Value,
    payload: &mut u64,
) -> Status {
    unsafe { initializer(env, receiver, payload) }
}

// Finishes a program or REPL input: on success, runs the `at_exit`
// handlers and writes the value; otherwise reports the exception.
// Returns the process status (0 or 1).
fn finish_program(env: crate::env::EnvRef, status: Status, payload: u64, result: &mut Value, program: bool) -> core::ffi::c_int {
    match read_value_outcome(status, payload) {
        Ok(value) => match crate::top_level::run_at_exit_handlers(env, None) {
            Ok(()) => {
                {
                    *result = value
                };
                0
            }
            Err(exit) => {
                let exception = crate::fiber_object::root_exit_exception(env, exit);
                let _ = crate::top_level::handle_top_level_exception(env, Value::from_bits(exception), false);
                1
            }
        },
        Err(exit) => {
            let exception = crate::fiber_object::root_exit_exception(env, exit);
            let _ = crate::top_level::handle_top_level_exception(env, Value::from_bits(exception), program);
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
pub(crate) unsafe extern "C" fn nat_rust_eval_program(
    env: crate::env::EnvRef,
    result: &mut Value,
    entry: ProgramEntry,
) -> core::ffi::c_int {
    let main = Value::from_bits(crate::global_env::global_env().main_obj() as u64);
    let mut payload = 0;
    let status = unsafe { entry(env, main, &mut payload) };
    finish_program(env, status, payload, result, true)
}

/// Runs one REPL input: 0 with its value in `result`, or 1 after reporting
/// an uncaught exception.
///
/// # Safety
///
/// `env` is the REPL's frame, `entry` the compiled input, and `result`
/// writable.
#[no_mangle]
unsafe extern "C" fn nat_llvm_repl_eval(env: crate::env::EnvRef, result: &mut Value, entry: ProgramEntry) -> core::ffi::c_int {
    let main = Value::from_bits(crate::global_env::global_env().main_obj() as u64);
    let mut payload = 0;
    let status = unsafe { entry(env, main, &mut payload) };
    finish_program(env, status, payload, result, false)
}

/// Checks a built-in Ruby file's initializer at startup. A failure means
/// the runtime is broken, so it is reported and the process aborts.
///
/// # Safety
///
/// `name` is NUL-terminated and `payload` is the initializer's outcome.
pub(crate) unsafe fn nat_rust_init_builtin_file(name: *const c_char, status: Status, payload: u64) {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
        fn write(fd: core::ffi::c_int, buffer: *const c_void, count: usize) -> isize;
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
    crate::abort()
}
