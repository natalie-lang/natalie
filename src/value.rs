use crate::{
    args::{Args, ArgsSource},
    env::raise_prepared,
    hash_object::nat_rust_hash_ref,
    kernel_module::respond_to_method,
    method::{forward_checked_exit, nat_rust_method_access, CheckedExit, MethodAccess},
    object::{dispatch_class, nat_rust_value_type, uses_immediate_dispatch, ARRAY, FILE, FLOAT, HASH, INTEGER, IO, STRING},
    responds_to, send_without_arguments,
    read_outcome, read_value_outcome, write_value_outcome, EvalScopeGuard, RubyExit, RubyResult, Status,
};
use core::ffi::{c_char, c_int, c_void, CStr};
use core::ptr;

pub(crate) fn identity_hash(bits: u64) -> usize {
    let mixed = (bits ^ (bits >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d049bb133111eb);
    (mixed ^ (mixed >> 31)) as usize
}

// The word layout matches nat_llvm_pack and nat_llvm_unpack. Heap values
// carry an address whose lifetime is managed by Natalie's collector.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Value(u64);

impl Value {
    const FALSE: Self = Self(0);
    const TRUE: Self = Self(20);
    pub const NIL: Self = Self(4);
    pub(crate) const NEGATIVE_ONE: Self = Self(u64::MAX);

    pub fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    pub fn from_bool(value: bool) -> Self {
        if value { Self::TRUE } else { Self::FALSE }
    }

    // The caller must supply a number within the positive fixnum range.
    pub(crate) fn from_nonnegative_fixnum(number: usize) -> Self {
        Self::from_fixnum(number as i64)
    }

    // The caller must supply a number within the signed fixnum range.
    pub fn from_fixnum(number: i64) -> Self {
        Self(((number as u64) << 1) | 1)
    }

    pub fn to_bits(self) -> u64 {
        self.0
    }

    pub fn is_truthy(self) -> bool {
        self.0 != Self::FALSE.0 && !self.is_nil()
    }

    pub fn is_nil(self) -> bool {
        self.0 == Self::NIL.0
    }

    pub(crate) fn is_true(self) -> bool {
        self.0 == Self::TRUE.0
    }

    pub(crate) fn is_boolean(self) -> bool {
        self.0 == Self::FALSE.0 || self.is_true()
    }

    pub fn as_fixnum(self) -> Option<i64> {
        (self.0 & 1 != 0).then_some((self.0 as i64) >> 1)
    }
}

extern "C" {
}

#[repr(C)]
pub(crate) struct MissingDispatch {
    reason: MethodAccess,
}

fn current_missing_reason() -> MethodAccess {
    let slot = crate::fiber_object::missing_dispatch_slot();
    if !slot.is_null() {
        if let Some(scope) = unsafe { slot.read().as_ref() } {
            return scope.reason;
        }
    }
    MethodAccess::Undefined
}

unsafe fn call_missing_hook(
    env: *mut c_void, receiver: Value, name: *mut c_void, hook: Value,
    args: *const c_void, block: *mut c_void, reason: MethodAccess, ) -> RubyResult<Value> {
    let frame = unsafe { Args::copy_window(args, Some(Value::from_bits(name as u64))) }?;
    unsafe { send_missing_from_frame(env, receiver, hook, &frame, block, reason) }
}

unsafe fn send_missing_from_frame(
    env: *mut c_void, receiver: Value, hook: Value, frame: &Args, block: *mut c_void,
    reason: MethodAccess, ) -> RubyResult<Value> {
    let mut scope = MissingDispatch { reason };
    let slot = crate::fiber_object::missing_dispatch_slot();
    let _scope = if slot.is_null() {
        None
    } else {
        let previous = unsafe { slot.read() };
        unsafe { slot.write(&mut scope) };
        Some(EvalScopeGuard { slot, previous })
    };
    let mut result = 0;
    let status = unsafe {
        nat_rust_send_from_frame(
            env, receiver, hook.to_bits() as *mut c_void, frame.start(), frame.len(), frame.has_keywords(),
            block, &mut result,
        )
    };
    read_value_outcome(status, result)
}

/// # Safety
///
/// The receiver, argument frame, name, environment and optional block must
/// stay live across dispatch. The supplied outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_send_missing(
    env: *mut c_void, receiver: Value, name: *mut c_void, args: *const c_void, block: *mut c_void,
    exit: *mut CheckedExit, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let hook = intern_method_name(c"method_missing")?;
        unsafe { call_missing_hook(env, receiver, name, hook, args, block, MethodAccess::Undefined) }
    })();
    let status = unsafe { write_value_outcome(outcome, payload) };
    unsafe { forward_checked_exit(status, payload, exit) }
}

enum SendResolution {
    Found(*mut c_void),
    Missing(MethodAccess),
}

pub(crate) struct MethodProbe {
    pub(crate) method: *mut c_void,
    pub(crate) visibility: c_int,
}

/// # Safety
///
/// The environment, class, and interned method name must be live.
pub(crate) unsafe fn probe_method(
    env: *mut c_void, scope: *mut c_void, name: *mut c_void, ) -> RubyResult<MethodProbe> {
    let mut detail = 0;
    let mut visibility = 0;
    let status = unsafe {
        nat_rust_lookup_send_method(env, scope, name, &mut visibility, &mut detail)
    };
    let method = read_outcome(status, detail)? as *mut c_void;
    Ok(MethodProbe { method, visibility })
}

/// # Safety
///
/// The environment, receiver, symbols and flag must remain live across the hook.
pub(crate) unsafe fn call_respond_hook(
    env: *mut c_void, receiver: Value, hook: Value, name: Value, include_all: bool,
    ) -> RubyResult<bool> {
    let values = [name, Value::from_bool(include_all)];
    Ok(unsafe { send_tagged_arguments(env, receiver, hook, &values) }?.is_truthy())
}

unsafe fn send_tagged_arguments(
    env: *mut c_void, receiver: Value, name: Value, arguments: &[Value], ) -> RubyResult<Value> {
    let frame = unsafe { Args::push(&ArgsSource::tagged(arguments), arguments.len(), false) }?;
    let mut result = 0;
    let status = unsafe {
        nat_rust_send_from_frame(
            env, receiver, name.to_bits() as *mut c_void, frame.start(), frame.len(), false,
            core::ptr::null_mut(), &mut result,
        )
    };
    read_value_outcome(status, result)
}

#[derive(Clone, Copy)]
enum CoercionHook {
    RespondTo,
    RespondToMissing,
    MethodMissing,
}

impl CoercionHook {
    fn slot(self) -> *mut usize {
        let hooks = core::ptr::addr_of_mut!(DEFAULT_HOOKS);
        match self {
            CoercionHook::RespondTo => unsafe { core::ptr::addr_of_mut!((*hooks)[0]) },
            CoercionHook::RespondToMissing => unsafe { core::ptr::addr_of_mut!((*hooks)[1]) },
            CoercionHook::MethodMissing => unsafe { core::ptr::addr_of_mut!((*hooks)[2]) },
        }
    }
}

// The entries of the built-in respond_to?, respond_to_missing?, and
// method_missing, so conversions can skip calling hooks nobody overrode.
// Startup writes them before any other thread exists.
static mut DEFAULT_HOOKS: [usize; 3] = [0; 3];

/// Records the built-in coercion hooks. Startup calls this after the
/// built-in Ruby files run.
pub(crate) fn record_default_coercion_hooks(env: *mut c_void) -> RubyResult<()> {
    let kernel = crate::top_level_constant(env, c"Kernel")?;
    let basic_object = crate::top_level_constant(env, c"BasicObject")?;
    let hooks = [
        (kernel, c"respond_to?", CoercionHook::RespondTo),
        (kernel, c"respond_to_missing?", CoercionHook::RespondToMissing),
        (basic_object, c"method_missing", CoercionHook::MethodMissing),
    ];
    let mut index = 0;
    while let Some(&(owner, name, hook)) = hooks.get(index) {
        let name = intern_method_name(name)?;
        if let Some((method, _)) = crate::module_object::find_method(owner.to_bits() as *mut c_void, name.to_bits() as *mut c_void) {
            unsafe { hook.slot().write(crate::method::method_entry(method) as usize) };
        }
        index = index.wrapping_add(1);
    }
    Ok(())
}

// How many arguments a coercion hook takes, or 0 when it is the built-in one
// (or missing) and can be skipped.
unsafe fn coercion_hook_arguments(method: *mut c_void, hook: CoercionHook) -> c_int {
    if method.is_null() {
        return 0;
    }
    let entry = unsafe { crate::method::method_entry(method) } as usize;
    if entry == unsafe { hook.slot().read() } {
        return 0;
    }
    match hook {
        CoercionHook::RespondTo if unsafe { crate::method::method_arity(method) } == 1 => 1,
        CoercionHook::RespondTo | CoercionHook::RespondToMissing => 2,
        CoercionHook::MethodMissing => 1,
    }
}

pub(crate) fn intern_method_name(name: &CStr) -> RubyResult<Value> {
    let mut result = 0;
    let status = unsafe { nat_rust_intern_method_name(name.as_ptr(), &mut result) };
    read_value_outcome(status, result)
}

unsafe fn probe_value_method(
    env: *mut c_void, receiver: Value, name: Value, ) -> RubyResult<*mut c_void> {
    let class = unsafe { dispatch_class(receiver) };
    Ok(unsafe { probe_method(env, class, name.to_bits() as *mut c_void) }?.method)
}

/// Call a conversion method if available, including private definitions and
/// conversions supplied by a custom missing-method hook.
///
/// The caller keeps the receiver and environment live across callbacks.
pub(crate) unsafe fn call_optional_conversion(
    env: *mut c_void, receiver: Value, name: &CStr, ) -> RubyResult<Option<Value>> {
    let name = intern_method_name(name)?;
    let respond_to = intern_method_name(c"respond_to?")?;
    let method = unsafe { probe_value_method(env, receiver, respond_to) }?;
    let arguments = unsafe { coercion_hook_arguments(method, CoercionHook::RespondTo) };
    if arguments != 0 {
        let responds = if arguments == 1 {
            unsafe { send_tagged_arguments(env, receiver, respond_to, &[name]) }?.is_truthy()
        } else {
            unsafe { call_respond_hook(env, receiver, respond_to, name, true) }?
        };
        if !responds {
            return Ok(None);
        }
    }

    if !unsafe { probe_value_method(env, receiver, name) }?.is_null() {
        return unsafe { send_tagged_arguments(env, receiver, name, &[]) }.map(Some);
    }

    let respond_to_missing = intern_method_name(c"respond_to_missing?")?;
    let method = unsafe { probe_value_method(env, receiver, respond_to_missing) }?;
    let custom = unsafe { coercion_hook_arguments(method, CoercionHook::RespondToMissing) } != 0;
    if custom && !unsafe { call_respond_hook(env, receiver, respond_to_missing, name, true) }? {
        return Ok(None);
    }

    let method_missing = intern_method_name(c"method_missing")?;
    let method = unsafe { probe_value_method(env, receiver, method_missing) }?;
    if unsafe { coercion_hook_arguments(method, CoercionHook::MethodMissing) } == 0 {
        return Ok(None);
    }
    let frame = unsafe { Args::push(&ArgsSource::tagged(&[name]), 1, false) }?;
    let result = unsafe {
        send_missing_from_frame(
            env, receiver, method_missing, &frame, core::ptr::null_mut(), MethodAccess::Undefined,
        )
    };
    // A speculative method_missing can signal that the conversion is absent.
    if let Err(RubyExit::Exception(exception)) = result {
        if arguments == 0 && !custom {
            let mut detail = 0;
            let status = unsafe { nat_rust_coercion_missing_error(env, exception, &mut detail) };
            if read_outcome(status, detail)? != 0 {
                return Ok(None);
            }
        }
    }
    result.map(Some)
}

pub(crate) enum ConversionError<'a> {
    Missing,
    BadResult(&'a CStr, Value),
    Implicit,
    ImplicitLiteral,
    Stringify,
    WrongType,
}

// Keep these tags in sync with value.cpp.
#[repr(u8)]
enum ConversionErrorKind {
    Missing,
    BadResult,
    Implicit,
    ImplicitLiteral,
    Stringify,
    WrongType,
}

extern "C" {
}

pub(crate) fn conversion_error(
    env: *mut c_void, input: Value, target: &CStr, error: ConversionError<'_>, ) -> RubyResult<Value> {
    let (kind, method, output) = match error {
        ConversionError::Missing => (ConversionErrorKind::Missing, ptr::null(), Value::NIL),
        ConversionError::BadResult(method, output) => (ConversionErrorKind::BadResult, method.as_ptr(), output),
        ConversionError::Implicit => (ConversionErrorKind::Implicit, ptr::null(), Value::NIL),
        ConversionError::ImplicitLiteral => (ConversionErrorKind::ImplicitLiteral, ptr::null(), Value::NIL),
        ConversionError::Stringify => (ConversionErrorKind::Stringify, ptr::null(), Value::NIL),
        ConversionError::WrongType => (ConversionErrorKind::WrongType, ptr::null(), Value::NIL),
    };
    let mut detail = 0;
    let status = unsafe {
        nat_rust_conversion_error(env, kind, input, target.as_ptr(), method, output, &mut detail)
    };
    read_value_outcome(status, detail)
}

// Keep these tags in sync with value.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native value adapters select the conversion.
pub(crate) enum ValueConversion {
    Array,
    Float,
    Hash,
    Io,
    Integer,
    String,
    StringLiteralError,
    Stringify,
}

impl ValueConversion {
    fn signature(&self) -> (c_int, &'static CStr, &'static CStr) {
        match self {
            Self::Array => (ARRAY, c"Array", c"to_ary"),
            Self::Float => (FLOAT, c"Float", c"to_f"),
            Self::Hash => (HASH, c"Hash", c"to_hash"),
            Self::Io => (IO, c"IO", c"to_io"),
            Self::Integer => (INTEGER, c"Integer", c"to_int"),
            Self::String | Self::StringLiteralError => (STRING, c"String", c"to_str"),
            Self::Stringify => (STRING, c"String", c"to_s"),
        }
    }

    fn missing_error(&self, input: Value) -> ConversionError<'static> {
        match self {
            Self::StringLiteralError => ConversionError::ImplicitLiteral,
            Self::Array | Self::Hash if input.is_nil() => ConversionError::ImplicitLiteral,
            _ => ConversionError::Implicit,
        }
    }
}

pub(crate) fn coerce_value(
    env: *mut c_void, input: Value, conversion: ValueConversion, ) -> RubyResult<Value> {
    let (expected, target, method) = conversion.signature();
    let matches_type = |value| {
        let object_type = unsafe { nat_rust_value_type(value) };
        object_type == expected || (expected == IO && object_type == FILE)
    };
    let stringify = matches!(conversion, ValueConversion::Stringify);
    if !stringify {
        if matches_type(input) {
            return Ok(input);
        }
        if !responds_to(env, input, method)? {
            return conversion_error(env, input, target, conversion.missing_error(input));
        }
    }

    let output = send_without_arguments(env, input, method)?;
    if matches_type(output) {
        return Ok(output);
    }
    match conversion {
        ValueConversion::Float => conversion_error(env, output, target, ConversionError::Implicit),
        ValueConversion::Stringify => conversion_error(env, input, target, ConversionError::Stringify),
        _ => conversion_error(env, input, target, ConversionError::BadResult(method, output)),
    }
}

/// # Safety
///
/// The environment and input must stay live through the Ruby callbacks, and
/// both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_coerce_value(
    env: *mut c_void, input: Value, conversion: ValueConversion, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(coerce_value(env, input, conversion), payload) }
}

/// # Safety
///
/// The caller keeps the environment, receiver, name, frame and block live
/// across dispatch.
pub(crate) unsafe fn forward_send(
    env: *mut c_void, receiver: Value, name: *mut c_void, frame: &Args, block: *mut c_void,
    public_only: bool, ) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_forward_send(
            env, receiver, name, frame.start(), frame.len(), frame.has_keywords(),
            block, public_only, &mut detail,
        )
    };
    read_value_outcome(status, detail)
}

unsafe fn resolve_send_method(
    env: *mut c_void, receiver: Value, name: *mut c_void, minimum: c_int, caller: *const Value,
    ) -> RubyResult<SendResolution> {
    let scope = unsafe { dispatch_class(receiver) };
    let MethodProbe { method, visibility } = unsafe { probe_method(env, scope, name) }?;
    let mut detail = 0;
    let mut access = MethodAccess::Undefined;
    let status = unsafe {
        nat_rust_method_access(
            env, scope, !method.is_null(), visibility, minimum, caller, &mut access, &mut detail,
        )
    };
    read_outcome(status, detail)?;
    if matches!(access, MethodAccess::Allowed) {
        return Ok(SendResolution::Found(method));
    }
    Ok(SendResolution::Missing(access))
}

/// # Safety
///
/// The environment, values, method name, optional caller, and outcome slots must be live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_resolve_send_method(
    env: *mut c_void, receiver: Value, name: *mut c_void, minimum: c_int, caller: *const Value,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe { resolve_send_method(env, receiver, name, minimum, caller) };
    let outcome = outcome.map(|resolution| match resolution {
        SendResolution::Found(method) => method as u64,
        SendResolution::Missing(_) => 0,
    });
    unsafe { crate::write_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, receiver, symbols, args, and optional caller and block must
/// remain live across dispatch. The supplied outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_send(
    env: *mut c_void, receiver: Value, name: *mut c_void,
    args: *mut c_void, block: *mut c_void, minimum: c_int, caller: *const Value,
    exit: *mut CheckedExit, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let resolution = unsafe { resolve_send_method(env, receiver, name, minimum, caller) }?;
        let immediate = matches!(resolution, SendResolution::Missing(_)) && unsafe { uses_immediate_dispatch(receiver) };
        let mut detail = 0;
        if !immediate {
            let status = unsafe { nat_rust_normalize_send_args(args, &mut detail) };
            read_outcome(status, detail)?;
        }
        match resolution {
            SendResolution::Found(method) => {
                let status = unsafe { nat_rust_invoke_send_method(env, method, receiver, args, block, &mut detail) };
                read_value_outcome(status, detail)
            }
            SendResolution::Missing(reason) => {
                let hook = intern_method_name(c"method_missing")?;
                unsafe { dispatch_missing(env, receiver, name, hook, args, block, immediate, reason) }
            }
        }
    })();
    let status = unsafe { write_value_outcome(outcome, payload) };
    unsafe { forward_checked_exit(status, payload, exit) }
}

unsafe fn raise_missing_method(
    env: *mut c_void,
    receiver: Value,
    name: *mut c_void,
    args: *const c_void,
    reason: MethodAccess,
    ) -> RubyResult<Value> {
    let (prefix, preposition) = match reason {
        MethodAccess::Private => (c"private method", c"called for"),
        MethodAccess::Protected => (c"protected method", c"called for"),
        MethodAccess::Undefined | MethodAccess::Allowed => (c"undefined method", c"for"),
    };
    let mut result = 0;
    let status = unsafe {
        nat_rust_new_missing_method_exception(
            env, receiver, name, args, prefix.as_ptr(), preposition.as_ptr(), &mut result,
        )
    };
    let exception = read_outcome(status, result)?;
    unsafe { raise_prepared(env, exception) }
}

/// # Safety
///
/// The environment, receiver, name and argument frame must be live across
/// callbacks, and both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_raise_missing_method(
    env: *mut c_void,
    receiver: Value,
    name: *mut c_void,
    args: *const c_void,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe { raise_missing_method(env, receiver, name, args, current_missing_reason()) };
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn dispatch_missing(
    env: *mut c_void,
    receiver: Value,
    name: *mut c_void,
    hook: Value,
    args: *mut c_void,
    block: *mut c_void,
    immediate: bool,
    reason: MethodAccess,
    ) -> RubyResult<Value> {
    let mut result = 0;
    let has_hook = if immediate {
        let status = unsafe {
            nat_rust_value_responds_to(
                env, receiver, hook.to_bits() as *mut c_void, true, &mut result,
            )
        };
        read_value_outcome(status, result)?.is_truthy()
    } else {
        unsafe { respond_to_method(env, receiver, hook, true) }?
    };
    if !has_hook {
        return unsafe { raise_missing_method(env, receiver, name, args, reason) };
    }
    unsafe { call_missing_hook(env, receiver, name, hook, args, block, reason) }
}

/// # Safety
///
/// The environment and receiver must stay live across callbacks. The hook
/// and name must be live symbols, and both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_value_respond_to(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    hook: Value,
    include_all: bool,
    payload: *mut u64,
) -> Status {
    let result = (|| {
        if !unsafe { respond_to_method(env, receiver, hook, true) }? {
            // BasicObject can lack the Ruby-level respond_to? method.
            return unsafe { respond_to_method(env, receiver, name, include_all) };
        }
        unsafe { call_respond_hook(env, receiver, hook, name, include_all) }
    })();
    unsafe { write_value_outcome(result.map(Value::from_bool), payload) }
}

/// # Safety
///
/// The receiver must be an Array or Hash matching `is_array`. The environment,
/// method symbol, and argument frame must stay live. The frame starts with
/// at least one argument and may be consumed. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_dig(
    env: *mut c_void,
    receiver: Value,
    is_array: bool,
    name: *mut c_void,
    args: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = (|| {
        let mut payload = 0;
        let mut has_more = false;
        let key = unsafe { nat_rust_dig_take_key(env, args, &mut has_more) };
        let status = if is_array {
            unsafe { crate::array_object::nat_rust_array_slice(env, receiver, key, Value::NIL, false, &mut payload) }
        } else {
            unsafe {
                nat_rust_hash_ref(
                    env, receiver.to_bits() as *mut c_void, key, &mut payload,
                )
            }
        };
        let value = read_value_outcome(status, payload)?;
        if !has_more || value.is_nil() {
            return Ok(value);
        }

        let status = unsafe {
            nat_rust_value_responds_to(env, value, name, true, &mut payload)
        };
        let responds = read_value_outcome(status, payload)?.is_truthy();
        let status = if responds {
            unsafe { nat_rust_value_send(env, value, name, args, &mut payload) }
        } else {
            unsafe { dig_missing(env, value, &mut payload) }
        };
        read_value_outcome(status, payload)
    })();
    unsafe { write_value_outcome(result, payload) }
}

crate::rust_method::rust_method!(nat_rust_dig_method, |env, receiver, args, _, _| {
    let name = crate::value::intern_method_name(c"dig")?;
    let is_array = unsafe { crate::object::nat_rust_value_type(receiver) } == crate::object::ARRAY;
    let mut detail = 0;
    let status = unsafe { nat_rust_dig(env, receiver, is_array, name.to_bits() as *mut c_void, args.frame().cast_mut(), &mut detail) };
    crate::read_value_outcome(status, detail)
});

crate::rust_method::rust_method!(nat_rust_kernel_respond_to_p, |env, receiver, args, _, _| {
    let include_all = args.len() > 1 && args.get(1).is_truthy();
    let mut detail = 0;
    let status = unsafe { crate::kernel_module::nat_rust_respond_to(env, receiver, args.get(0), include_all, &mut detail) };
    crate::read_value_outcome(status, detail)
});
crate::rust_method::rust_method!(nat_rust_kernel_respond_to_missing_p, |_, _, _, _, _| Ok(Value::from_bool(false)));
crate::rust_method::rust_method!(nat_rust_basic_object_method_missing, |env, receiver, args, _, _| {
    if args.len() == 0 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"no method name given");
    }
    let name = args.get(0);
    if unsafe { crate::object::nat_rust_value_type(name) } != crate::object::SYMBOL {
        let message = crate::format_start(c"method name must be a Symbol but ")?;
        let class = crate::send_with_arguments(env, name, c"class", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[])?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" is given")?])?;
        let error = crate::top_level_constant(env, c"ArgumentError")?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits()) };
    }
    let frame = args.frame().cast_mut();
    unsafe { crate::args::shift_native_argument(frame) };
    let caller = unsafe { crate::env::caller_environment(env) };
    let mut detail = 0;
    let status = unsafe { nat_rust_raise_missing_method(caller, receiver, name.to_bits() as *mut c_void, frame, &mut detail) };
    crate::read_value_outcome(status, detail)
});

unsafe fn dig_missing(env: *mut c_void, receiver: Value, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::ClassOf(receiver), Part::Text(b" does not have #dig method")]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_coercion_missing_error(env: *mut c_void, exception: u64, payload: *mut u64) -> Status {
    let outcome = crate::top_level_constant(env, c"NoMethodError")
        .map(|class| u64::from(unsafe { crate::object::nat_rust_value_is_a(Value::from_bits(exception), class) }));
    unsafe { crate::write_outcome(outcome, payload) }
}

/// `receiver.respond_to?(name, include_all)`, honoring overridden hooks.
///
/// # Safety
///
/// The receiver and name must be live and the outcome slots writable.
pub(crate) unsafe fn nat_rust_value_responds_to(
    env: *mut c_void, receiver: Value, name: *mut c_void, include_all: bool, payload: *mut u64,
) -> Status {
    let hook = match intern_method_name(c"respond_to?") {
        Ok(hook) => hook,
        Err(error) => return unsafe { crate::write_outcome(Err(error), payload) },
    };
    unsafe { nat_rust_value_respond_to(env, receiver, Value::from_bits(name as u64), hook, include_all, payload) }
}

// The class name used in conversion errors; MRI names NilClass here.
fn class_part(value: Value) -> crate::errors::Part<'static> {
    crate::errors::Part::Inspect(crate::object::real_class(value))
}

// MRI's TypeErrors for failed conversions, by kind.
unsafe fn nat_rust_conversion_error(
    env: *mut c_void, kind: ConversionErrorKind, input: Value, target: *const c_char, method: *const c_char, output: Value,
    payload: *mut u64,
) -> Status {
    use crate::errors::{raise, Part};
    let outcome: RubyResult<u64> = match kind {
        ConversionErrorKind::Missing => raise(env, c"TypeError", &[Part::Text(b"can't convert "), class_part(input), Part::Text(b" into "), Part::CPointer(target)]),
        ConversionErrorKind::BadResult => raise(
            env, c"TypeError",
            &[
                Part::Text(b"can't convert "), class_part(input), Part::Text(b" to "), Part::CPointer(target), Part::Text(b" ("), class_part(input),
                Part::Text(b"#"), Part::CPointer(method), Part::Text(b" gives "), class_part(output), Part::Text(b")"),
            ],
        ),
        ConversionErrorKind::Implicit if input.is_nil() => {
            extern "C" {
                fn strlen(text: *const c_char) -> usize;
            }
            let mut lowered = [0u8; 32];
            let length = unsafe { strlen(target) }.min(lowered.len());
            let mut index = 0;
            while index < length {
                if let Some(slot) = lowered.get_mut(index) {
                    *slot = unsafe { target.cast::<u8>().add(index).read() }.to_ascii_lowercase();
                }
                index = index.wrapping_add(1);
            }
            raise(env, c"TypeError", &[Part::Text(b"no implicit conversion from nil to "), Part::Bytes(lowered.as_ptr(), length)])
        }
        ConversionErrorKind::Implicit => raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), class_part(input), Part::Text(b" into "), Part::CPointer(target)]),
        ConversionErrorKind::ImplicitLiteral => raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), Part::Describe(input), Part::Text(b" into "), Part::CPointer(target)]),
        ConversionErrorKind::Stringify => raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), class_part(input), Part::Text(b" into String")]),
        ConversionErrorKind::WrongType => {
            raise(env, c"TypeError", &[Part::Text(b"wrong argument type "), class_part(input), Part::Text(b" (expected "), Part::CPointer(target), Part::Text(b")")])
        }
    };
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_normalize_send_args(args: *mut c_void, _payload: *mut u64) -> Status {
    unsafe { crate::args::drop_empty_native_keywords(args) };
    Status::Ok
}

// Shifts dig's next key, and says whether more keys follow.
unsafe fn nat_rust_dig_take_key(_env: *mut c_void, args: *mut c_void, has_more: *mut bool) -> Value {
    let key = unsafe { crate::args::shift_native_argument(args) };
    let mut start = 0;
    let mut has_keywords = false;
    let remaining = unsafe { crate::args::nat_rust_argument_window(args, &mut start, &mut has_keywords) };
    unsafe { has_more.write(remaining != 0) };
    key
}

// The method `name` resolves to from `scope` (null when undefined), and its
// visibility.
unsafe fn nat_rust_lookup_send_method(
    _env: *mut c_void, scope: *mut c_void, name: *mut c_void, visibility: *mut c_int, payload: *mut u64,
) -> Status {
    let (method, found_visibility) = crate::module_object::find_method(scope, name).unwrap_or((core::ptr::null_mut(), 0));
    unsafe {
        visibility.write(found_visibility as c_int);
        payload.write(method as u64);
    }
    Status::Ok
}

unsafe fn nat_rust_invoke_send_method(
    env: *mut c_void, method: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { crate::method::nat_rust_invoke_bound_method(env, receiver, method, args, block, payload) }
}

const PRIVATE_SEND: c_int = 0;
const PUBLIC_SEND: c_int = 2;

/// Sends `name` with a native argument frame and reports an escaping
/// `return`/`break` exit as the status. A public send passes the calling
/// `self` so protected methods resolve.
pub(crate) unsafe fn send_from_compiled_code(
    env: *mut c_void, receiver: Value, name: *mut c_void, args: *mut c_void, block: *mut c_void, public_only: bool, caller: Value,
    payload: *mut u64,
) -> Status {
    let mut exit = crate::method::CheckedExit { status: Status::Ok, payload: 0 };
    let (minimum, caller) = if public_only { (PUBLIC_SEND, &caller as *const Value) } else { (PRIVATE_SEND, core::ptr::null()) };
    let status = unsafe { nat_rust_send(env, receiver, name, args, block, minimum, caller, &mut exit, payload) };
    if !matches!(status, Status::Ok) || matches!(exit.status, Status::Ok) {
        return status;
    }
    unsafe { payload.write(exit.payload) };
    core::mem::replace(&mut exit.status, Status::Ok)
}

// nat_rust_send that reports an escaping `return`/`break` exit as its status.
unsafe fn send_reporting_exit(
    env: *mut c_void, receiver: Value, name: *mut c_void, args: *mut c_void, block: *mut c_void, minimum: c_int, payload: *mut u64,
) -> Status {
    let mut exit = crate::method::CheckedExit { status: Status::Ok, payload: 0 };
    let status = unsafe { nat_rust_send(env, receiver, name, args, block, minimum, core::ptr::null(), &mut exit, payload) };
    if !matches!(status, Status::Ok) || matches!(exit.status, Status::Ok) {
        return status;
    }
    unsafe { payload.write(exit.payload) };
    core::mem::replace(&mut exit.status, Status::Ok)
}

unsafe fn nat_rust_send_from_frame(
    env: *mut c_void, receiver: Value, name: *mut c_void, start: usize, count: usize, has_keywords: bool, block: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut args = crate::args::NativeArgs::borrowed(start, count, has_keywords);
    unsafe {
        nat_rust_send(env, receiver, name, core::ptr::addr_of_mut!(args).cast(), block, PRIVATE_SEND, core::ptr::null(), core::ptr::null_mut(), payload)
    }
}

unsafe fn nat_rust_forward_send(
    env: *mut c_void, receiver: Value, name: *mut c_void, start: usize, count: usize, has_keywords: bool, block: *mut c_void, public_only: bool,
    payload: *mut u64,
) -> Status {
    let mut args = crate::args::NativeArgs::borrowed(start, count, has_keywords);
    let minimum = if public_only { PUBLIC_SEND } else { PRIVATE_SEND };
    unsafe { send_reporting_exit(env, receiver, name, core::ptr::addr_of_mut!(args).cast(), block, minimum, payload) }
}

unsafe fn nat_rust_value_send(env: *mut c_void, receiver: Value, name: *mut c_void, args: *mut c_void, payload: *mut u64) -> Status {
    unsafe { send_reporting_exit(env, receiver, name, args, core::ptr::null_mut(), PRIVATE_SEND, payload) }
}

// Interns a NUL-terminated method name as a Symbol.
pub(crate) unsafe fn nat_rust_intern_method_name(name: *const core::ffi::c_char, payload: *mut u64) -> Status {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    let _lock = crate::gc::GcLock::new();
    unsafe { crate::symbol_object::nat_rust_intern_symbol(name.cast(), strlen(name), core::ptr::null_mut(), payload) }
}

// How a NoMethodError names its receiver: "nil", "main", "class Foo",
// "module Bar", or "an instance of Baz".
pub(crate) fn missing_method_receiver_label(env: *mut c_void, receiver: Value) -> RubyResult<Value> {
    use crate::errors::Part;
    use crate::object::{nat_rust_value_type, CLASS, MODULE};
    if receiver.is_nil() || receiver.is_boolean() {
        return crate::send_with_arguments(env, receiver, c"inspect", &[]);
    }
    let main = unsafe { (*crate::global_env::global_env_data()).main_obj };
    if receiver.to_bits() == main as u64 && !main.is_null() {
        return crate::format_start(c"main");
    }
    let object_type = unsafe { nat_rust_value_type(receiver) };
    if object_type == CLASS || object_type == MODULE {
        let kind: &[u8] = if object_type == CLASS { b"class " } else { b"module " };
        return crate::errors::message(env, &[Part::Text(kind), Part::Inspect(receiver)]);
    }
    let class_name = crate::module_object::module_name(crate::object::real_class(receiver).to_bits() as *mut c_void, true)?.unwrap_or(Value::NIL);
    crate::errors::message(env, &[Part::Text(b"an instance of "), Part::Display(class_name)])
}

// NoMethodError.new(message, name, args, receiver: receiver) for a failed
// call.
unsafe fn nat_rust_new_missing_method_exception(
    env: *mut c_void, receiver: Value, name: *mut c_void, args: *const c_void, prefix: *const c_char, preposition: *const c_char,
    payload: *mut u64,
) -> Status {
    use crate::errors::Part;
    let outcome = (|| {
        let symbol = Value::from_bits(name as u64);
        let label = missing_method_receiver_label(env, receiver)?;
        let message = crate::errors::message(
            env,
            &[Part::CPointer(prefix), Part::Text(b" '"), crate::symbol_object::name_part(symbol), Part::Text(b"' "), Part::CPointer(preposition), Part::Text(b" "), Part::Display(label)],
        )?;
        let count = unsafe { crate::args::Args::count(args) };
        let (handle, arguments) = crate::array_object::ArrayHandle::create(count)?;
        {
            let _lock = crate::gc::GcLock::new();
            let mut index = 0;
            while index < count {
                unsafe { handle.push_locked(crate::args::nat_rust_argument_value(args, index)) };
                index = index.wrapping_add(1);
            }
        }
        let keywords = crate::hash_object::create_hash()?;
        let key = intern_method_name(c"receiver")?;
        crate::hash_object::store_entry(env, keywords, key, receiver)?;
        let values = [message, symbol, arguments, keywords];
        let source = crate::args::ArgsSource::tagged(&values);
        let frame = unsafe { crate::args::Args::push(&source, values.len(), true) }?;
        let class = crate::top_level_constant(env, c"NoMethodError")?;
        let error = crate::send_frame(env, class, c"new", &frame)?;
        Ok(error.to_bits())
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}
