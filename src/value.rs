use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    args::Args,
    env::raise_prepared,
    hash_object::hash_ref,
    kernel_module::respond_to_method,
    method::{forward_checked_exit, CheckedExit, MethodAccess},
    object::{dispatch_class, type_of, uses_immediate_dispatch, ARRAY, FILE, FLOAT, HASH, INTEGER, IO, STRING},
    read_outcome, read_value_outcome, responds_to, send_without_arguments, write_value_outcome, EvalScopeGuard, RubyExit, RubyResult,
    Status,
};
use core::ffi::{c_int, c_void, CStr};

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

    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    pub fn from_bool(value: bool) -> Self {
        if value {
            Self::TRUE
        } else {
            Self::FALSE
        }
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

fn call_missing_hook(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    hook: Value,
    args: crate::rust_method::MethodArgs,
    block: Option<crate::block::BlockRef>,
    reason: MethodAccess,
) -> RubyResult<Value> {
    let frame = args.with_native(|args| Args::copy_window(args, Some(name.value())))?;
    send_missing_from_frame(env, receiver, hook, &frame, block, reason)
}

fn send_missing_from_frame(
    env: crate::env::EnvRef,
    receiver: Value,
    hook: Value,
    frame: &Args,
    block: Option<crate::block::BlockRef>,
    reason: MethodAccess,
) -> RubyResult<Value> {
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
    let status = {
        nat_rust_send_from_frame(
            env,
            receiver,
            crate::symbol_object::SymbolRef::expect(hook),
            frame.start(),
            frame.len(),
            frame.has_keywords(),
            block,
            &mut result,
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
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    args: *const c_void,
    block: Option<crate::block::BlockRef>,
    exit: *mut CheckedExit,
    payload: &mut u64,
) -> Status {
    let name = crate::symbol_object::SymbolRef::expect_ptr(name);
    send_missing(env, receiver, name, unsafe { crate::args::frame(args) }, block, unsafe { exit.as_mut() }, payload)
}

/// Calls `receiver`'s method_missing for `name` with `args`.
pub(crate) fn send_missing(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    exit: Option<&mut CheckedExit>,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        let hook = intern_method_name(c"method_missing")?;
        call_missing_hook(env, receiver, name, hook, crate::rust_method::MethodArgs::new(args), block, MethodAccess::Undefined)
    })();
    let status = write_value_outcome(outcome, payload);
    forward_checked_exit(status, payload, exit)
}

enum SendResolution {
    Found(crate::method::MethodRef),
    Missing(MethodAccess),
}

pub(crate) struct MethodProbe {
    pub(crate) method: Option<crate::method::MethodRef>,
    pub(crate) visibility: c_int,
}

pub(crate) fn probe_method(_env: crate::env::EnvRef, scope: *mut c_void, name: *mut c_void) -> RubyResult<MethodProbe> {
    let found = crate::symbol_object::SymbolRef::from_value(Value::from_bits(name as u64))
        .and_then(|name| crate::thread_object::find_dispatch_method(scope, name));
    Ok(MethodProbe { method: found.and_then(|entry| entry.method), visibility: found.map_or(0, |entry| entry.visibility as c_int) })
}

pub(crate) fn call_respond_hook(env: crate::env::EnvRef, receiver: Value, hook: Value, name: Value, include_all: bool) -> RubyResult<bool> {
    let values = [name, Value::from_bool(include_all)];
    Ok(send_tagged_arguments(env, receiver, hook, &values)?.is_truthy())
}

fn send_tagged_arguments(env: crate::env::EnvRef, receiver: Value, name: Value, arguments: &[Value]) -> RubyResult<Value> {
    let frame = Args::push_values(arguments, false)?;
    let mut result = 0;
    let status = {
        nat_rust_send_from_frame(
            env,
            receiver,
            crate::symbol_object::SymbolRef::expect(name),
            frame.start(),
            frame.len(),
            false,
            None,
            &mut result,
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
    fn slot(self) -> &'static core::sync::atomic::AtomicUsize {
        &DEFAULT_HOOKS[self as usize]
    }
}

// The entries of the built-in respond_to?, respond_to_missing?, and
// method_missing, so conversions can skip calling hooks nobody overrode.
// Startup writes them before any other thread exists.
static DEFAULT_HOOKS: [core::sync::atomic::AtomicUsize; 3] = [const { core::sync::atomic::AtomicUsize::new(0) }; 3];

/// Records the built-in coercion hooks. Startup calls this after the
/// built-in Ruby files run.
pub(crate) fn record_default_coercion_hooks(env: crate::env::EnvRef) -> RubyResult<()> {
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
        if let Some((Some(method), _)) = crate::module_object::find_method(owner.to_bits() as *mut c_void, name.to_bits() as *mut c_void) {
            hook.slot().store(crate::method::method_entry(method) as usize, core::sync::atomic::Ordering::Release);
        }
        index = index.wrapping_add(1);
    }
    Ok(())
}

pub(crate) fn custom_respond_to_missing(method: Option<crate::method::MethodRef>) -> bool {
    coercion_hook_arguments(method, CoercionHook::RespondToMissing) != 0
}

// How many arguments a coercion hook takes, or 0 when it is the built-in one
// (or missing) and can be skipped.
fn coercion_hook_arguments(method: Option<crate::method::MethodRef>, hook: CoercionHook) -> c_int {
    let Some(method) = method else { return 0 };
    let entry = crate::method::method_entry(method) as usize;
    if entry == hook.slot().load(core::sync::atomic::Ordering::Acquire) {
        return 0;
    }
    match hook {
        CoercionHook::RespondTo if crate::method::method_arity(method) == 1 => 1,
        CoercionHook::RespondTo | CoercionHook::RespondToMissing => 2,
        CoercionHook::MethodMissing => 1,
    }
}

pub(crate) fn intern_method_name(name: &CStr) -> RubyResult<Value> {
    crate::symbol_object::intern_method_name(name.to_bytes())
}

fn probe_value_method(env: crate::env::EnvRef, receiver: Value, name: Value) -> RubyResult<Option<crate::method::MethodRef>> {
    let class = dispatch_class(receiver);
    Ok(probe_method(env, class, name.to_bits() as *mut c_void)?.method)
}

/// Call a conversion method if available, including private definitions and
/// conversions supplied by a custom missing-method hook.
///
/// The caller keeps the receiver and environment live across callbacks.
pub(crate) fn call_optional_conversion(env: crate::env::EnvRef, receiver: Value, name: &CStr) -> RubyResult<Option<Value>> {
    call_optional_method(env, receiver, intern_method_name(name)?, &[])
}

pub(crate) fn call_optional_method(env: crate::env::EnvRef, receiver: Value, name: Value, values: &[Value]) -> RubyResult<Option<Value>> {
    let respond_to = intern_method_name(c"respond_to?")?;
    let method = probe_value_method(env, receiver, respond_to)?;
    let arguments = coercion_hook_arguments(method, CoercionHook::RespondTo);
    if arguments != 0 {
        let responds = if arguments == 1 {
            send_tagged_arguments(env, receiver, respond_to, &[name])?.is_truthy()
        } else {
            call_respond_hook(env, receiver, respond_to, name, true)?
        };
        if !responds {
            return Ok(None);
        }
    }

    if probe_value_method(env, receiver, name)?.is_some() {
        return send_tagged_arguments(env, receiver, name, values).map(Some);
    }

    let respond_to_missing = intern_method_name(c"respond_to_missing?")?;
    let method = probe_value_method(env, receiver, respond_to_missing)?;
    let custom = custom_respond_to_missing(method);
    if custom && !call_respond_hook(env, receiver, respond_to_missing, name, true)? {
        return Ok(None);
    }

    let method_missing = intern_method_name(c"method_missing")?;
    let method = probe_value_method(env, receiver, method_missing)?;
    if coercion_hook_arguments(method, CoercionHook::MethodMissing) == 0 {
        return Ok(None);
    }
    let mut missing_arguments = alloc::vec::Vec::with_capacity(values.len().saturating_add(1));
    missing_arguments.push(name);
    missing_arguments.extend_from_slice(values);
    let frame = crate::args::Args::push_values(&missing_arguments, false)?;
    let result = { send_missing_from_frame(env, receiver, method_missing, &frame, None, MethodAccess::Undefined) };
    // A speculative method_missing can signal that the conversion is absent.
    if let Err(RubyExit::Exception(exception)) = result {
        if arguments == 0 && !custom {
            if nat_rust_coercion_missing_error(env, exception)? != 0 {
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

pub(crate) fn conversion_error(env: crate::env::EnvRef, input: Value, target: &CStr, error: ConversionError<'_>) -> RubyResult<Value> {
    let (kind, method, output) = match error {
        ConversionError::Missing => (ConversionErrorKind::Missing, c"", Value::NIL),
        ConversionError::BadResult(method, output) => (ConversionErrorKind::BadResult, method, output),
        ConversionError::Implicit => (ConversionErrorKind::Implicit, c"", Value::NIL),
        ConversionError::ImplicitLiteral => (ConversionErrorKind::ImplicitLiteral, c"", Value::NIL),
        ConversionError::Stringify => (ConversionErrorKind::Stringify, c"", Value::NIL),
        ConversionError::WrongType => (ConversionErrorKind::WrongType, c"", Value::NIL),
    };
    nat_rust_conversion_error(env, kind, input, target, method, output).map(Value::from_bits)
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

pub(crate) fn coerce_value(env: crate::env::EnvRef, input: Value, conversion: ValueConversion) -> RubyResult<Value> {
    let (expected, target, method) = conversion.signature();
    let matches_type = |value| {
        let object_type = type_of(value);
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

pub(crate) fn forward_send(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    frame: &Args,
    block: Option<crate::block::BlockRef>,
    public_only: bool,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status =
        { nat_rust_forward_send(env, receiver, name, frame.start(), frame.len(), frame.has_keywords(), block, public_only, &mut detail) };
    read_value_outcome(status, detail)
}

fn resolve_send_method(receiver: Value, name: crate::symbol_object::SymbolRef, minimum: c_int, caller: Option<Value>) -> SendResolution {
    const PROTECTED: c_int = 1;
    let scope = dispatch_class(receiver);
    let Some(entry) = crate::thread_object::find_dispatch_method(scope, name) else {
        return SendResolution::Missing(MethodAccess::Undefined);
    };
    let Some(method) = entry.method else { return SendResolution::Missing(MethodAccess::Undefined) };
    if entry.visibility as c_int >= minimum {
        return SendResolution::Found(method);
    }
    if entry.visibility as c_int != PROTECTED {
        return SendResolution::Missing(MethodAccess::Private);
    }
    if caller.is_some_and(|value| crate::object::value_is_a(value, Value::from_bits(scope as u64))) {
        SendResolution::Found(method)
    } else {
        SendResolution::Missing(MethodAccess::Protected)
    }
}

/// # Safety
///
/// `name` is a Symbol, `args` a live argument frame, `caller` null or a
/// readable Value, and `exit` null or writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_send(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    minimum: c_int,
    caller: *const Value,
    exit: *mut CheckedExit,
    payload: &mut u64,
) -> Status {
    let name = crate::symbol_object::SymbolRef::expect_ptr(name);
    let args = unsafe { crate::args::frame(args) };
    let caller = unsafe { caller.as_ref() }.copied();
    send(env, receiver, name, args, block, minimum, caller, unsafe { exit.as_mut() }, payload)
}

/// Sends `name` to `receiver` with `args`, checking visibility against
/// `minimum` and `caller`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn send(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    minimum: c_int,
    caller: Option<Value>,
    exit: Option<&mut CheckedExit>,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        let resolution = resolve_send_method(receiver, name, minimum, caller);
        let immediate = matches!(resolution, SendResolution::Missing(_)) && uses_immediate_dispatch(receiver);
        let mut detail = 0;
        if !immediate {
            let status = nat_rust_normalize_send_args(args, &mut detail);
            read_outcome(status, detail)?;
        }
        match resolution {
            SendResolution::Found(method) => {
                let status = nat_rust_invoke_send_method(env, method, receiver, args, block, &mut detail);
                read_value_outcome(status, detail)
            }
            SendResolution::Missing(reason) => {
                let hook = intern_method_name(c"method_missing")?;
                dispatch_missing(env, receiver, name, hook, args, block, immediate, reason)
            }
        }
    })();
    let status = write_value_outcome(outcome, payload);
    forward_checked_exit(status, payload, exit)
}

fn raise_missing_method(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    args: crate::rust_method::MethodArgs,
    reason: MethodAccess,
) -> RubyResult<Value> {
    let (prefix, preposition) = match reason {
        MethodAccess::Private => (c"private method", c"called for"),
        MethodAccess::Protected => (c"protected method", c"called for"),
        MethodAccess::Undefined => (c"undefined method", c"for"),
    };
    let exception = nat_rust_new_missing_method_exception(env, receiver, name.as_void(), args, prefix, preposition)?;
    raise_prepared(env, exception)
}

pub(crate) fn nat_rust_raise_missing_method(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    args: crate::rust_method::MethodArgs,
) -> RubyResult<Value> {
    let outcome = raise_missing_method(env, receiver, name, args, current_missing_reason());
    outcome
}

fn dispatch_missing(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    hook: Value,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    immediate: bool,
    reason: MethodAccess,
) -> RubyResult<Value> {
    let mut result = 0;
    let has_hook = if immediate {
        let status = { nat_rust_value_responds_to(env, receiver, hook.to_bits() as *mut c_void, true, &mut result) };
        read_value_outcome(status, result)?.is_truthy()
    } else {
        respond_to_method(env, receiver, hook, true)?
    };
    if !has_hook {
        return raise_missing_method(env, receiver, name, crate::rust_method::MethodArgs::new(args), reason);
    }
    call_missing_hook(env, receiver, name, hook, crate::rust_method::MethodArgs::new(args), block, reason)
}

pub(crate) fn nat_rust_value_respond_to(
    env: crate::env::EnvRef,
    receiver: Value,
    name: Value,
    hook: Value,
    include_all: bool,
) -> RubyResult<Value> {
    let result = (|| {
        if !respond_to_method(env, receiver, hook, true)? {
            // BasicObject can lack the Ruby-level respond_to? method.
            return respond_to_method(env, receiver, name, include_all);
        }
        call_respond_hook(env, receiver, hook, name, include_all)
    })();
    result.map(Value::from_bool)
}

pub(crate) fn nat_rust_dig(
    env: crate::env::EnvRef,
    receiver: Value,
    is_array: bool,
    name: crate::symbol_object::SymbolRef,
    args: &crate::args::NativeArgs,
    payload: &mut u64,
) -> Status {
    let result = (|| {
        let mut payload = 0;
        let mut has_more = false;
        let key = nat_rust_dig_take_key(env, args, &mut has_more);
        let value =
            if is_array { crate::array_object::slice_array(env, receiver, key, None, false)? } else { hash_ref(env, receiver, key)? };
        if !has_more || value.is_nil() {
            return Ok(value);
        }

        let status = { nat_rust_value_responds_to(env, value, name.as_void(), true, &mut payload) };
        let responds = read_value_outcome(status, payload)?.is_truthy();
        if !responds {
            return dig_missing(env, value);
        }
        let status = nat_rust_value_send(env, value, name, args, &mut payload);
        read_value_outcome(status, payload)
    })();
    write_value_outcome(result, payload)
}

crate::rust_method::rust_method!(nat_rust_dig_method, |env, receiver, args, _, _| {
    let name = crate::value::intern_method_name(c"dig")?;
    let is_array = crate::object::type_of(receiver) == crate::object::ARRAY;
    let mut detail = 0;
    let status =
        args.with_native(|frame| nat_rust_dig(env, receiver, is_array, crate::symbol_object::SymbolRef::expect(name), frame, &mut detail));
    crate::read_value_outcome(status, detail)
});

crate::rust_method::rust_method!(nat_rust_kernel_respond_to_p, |env, receiver, args, _, _| {
    let include_all = args.len() > 1 && args.get(1).is_truthy();
    crate::kernel_module::nat_rust_respond_to(env, receiver, args.get(0), include_all)
});
crate::rust_method::rust_method!(nat_rust_kernel_respond_to_missing_p, |_, _, _, _, _| Ok(Value::from_bool(false)));
crate::rust_method::rust_method!(nat_rust_basic_object_method_missing, |env, receiver, args, _, _| {
    if args.len() == 0 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"no method name given");
    }
    let name = args.get(0);
    if crate::object::type_of(name) != crate::object::SYMBOL {
        let message = crate::format_start(c"method name must be a Symbol but ")?;
        let class = crate::send_with_arguments(env, name, c"class", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[])?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" is given")?])?;
        let error = crate::top_level_constant(env, c"ArgumentError")?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
        return crate::env::raise_exception(env, exception);
    }
    let caller = crate::env::caller_or_self(env);
    args.with_native(|frame| {
        frame.shift();
        nat_rust_raise_missing_method(
            caller,
            receiver,
            crate::symbol_object::SymbolRef::expect(name),
            crate::rust_method::MethodArgs::new(frame),
        )
    })
});

fn dig_missing(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::ClassOf(receiver), Part::Text(b" does not have #dig method")]);
    outcome
}

fn nat_rust_coercion_missing_error(env: crate::env::EnvRef, exception: u64) -> RubyResult<u64> {
    let outcome = crate::top_level_constant(env, c"NoMethodError")
        .map(|class| u64::from(crate::object::value_is_a(Value::from_bits(exception), class)));
    outcome
}

/// `receiver.respond_to?(name, include_all)`, honoring overridden hooks.
pub(crate) fn nat_rust_value_responds_to(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    include_all: bool,
    payload: &mut u64,
) -> Status {
    let hook = match intern_method_name(c"respond_to?") {
        Ok(hook) => hook,
        Err(error) => return crate::write_outcome(Err(error), payload),
    };
    crate::write_value_outcome(nat_rust_value_respond_to(env, receiver, Value::from_bits(name as u64), hook, include_all), payload)
}

// The class name used in conversion errors; MRI names NilClass here.
fn class_part(value: Value) -> crate::errors::Part<'static> {
    crate::errors::Part::Inspect(crate::object::real_class(value))
}

// MRI's TypeErrors for failed conversions, by kind.
fn nat_rust_conversion_error(
    env: crate::env::EnvRef,
    kind: ConversionErrorKind,
    input: Value,
    target: &CStr,
    method: &CStr,
    output: Value,
) -> RubyResult<u64> {
    use crate::errors::{raise, Part};
    let outcome: RubyResult<u64> = match kind {
        ConversionErrorKind::Missing => {
            raise(env, c"TypeError", &[Part::Text(b"can't convert "), class_part(input), Part::Text(b" into "), Part::CText(target)])
        }
        ConversionErrorKind::BadResult => raise(
            env,
            c"TypeError",
            &[
                Part::Text(b"can't convert "),
                class_part(input),
                Part::Text(if target == c"Integer" { b" into " } else { b" to " }),
                Part::CText(target),
                Part::Text(b" ("),
                class_part(input),
                Part::Text(b"#"),
                Part::CText(method),
                Part::Text(b" gives "),
                class_part(output),
                Part::Text(b")"),
            ],
        ),
        ConversionErrorKind::Implicit if input.is_nil() => {
            let mut lowered = [0u8; 32];
            let name = target.to_bytes();
            let length = name.len().min(lowered.len());
            for (slot, byte) in lowered.iter_mut().zip(name) {
                *slot = byte.to_ascii_lowercase();
            }
            raise(env, c"TypeError", &[Part::Text(b"no implicit conversion from nil to "), Part::Text(&lowered[..length])])
        }
        ConversionErrorKind::Implicit => raise(
            env,
            c"TypeError",
            &[Part::Text(b"no implicit conversion of "), class_part(input), Part::Text(b" into "), Part::CText(target)],
        ),
        ConversionErrorKind::ImplicitLiteral => raise(
            env,
            c"TypeError",
            &[Part::Text(b"no implicit conversion of "), Part::Describe(input), Part::Text(b" into "), Part::CText(target)],
        ),
        ConversionErrorKind::Stringify => {
            raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), class_part(input), Part::Text(b" into String")])
        }
        ConversionErrorKind::WrongType => raise(
            env,
            c"TypeError",
            &[Part::Text(b"wrong argument type "), class_part(input), Part::Text(b" (expected "), Part::CText(target), Part::Text(b")")],
        ),
    };
    outcome
}

fn nat_rust_normalize_send_args(args: &crate::args::NativeArgs, _payload: &mut u64) -> Status {
    args.drop_empty_keywords();
    Status::Ok
}

/// Shifts dig's next key, and says whether more keys follow.
fn nat_rust_dig_take_key(_env: crate::env::EnvRef, args: &crate::args::NativeArgs, has_more: &mut bool) -> Value {
    let key = args.shift();
    let remaining = args.count();
    *has_more = remaining != 0;
    key
}

fn nat_rust_invoke_send_method(
    env: crate::env::EnvRef,
    method: crate::method::MethodRef,
    receiver: Value,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    crate::method::nat_rust_invoke_bound_method(env, receiver, method, args, block, payload)
}

const PRIVATE_SEND: c_int = 0;
const PUBLIC_SEND: c_int = 2;

/// Sends `name` with a native argument frame and reports an escaping
/// `return`/`break` exit as the status. A public send passes the calling
/// `self` so protected methods resolve.
pub(crate) fn send_from_compiled_code(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    public_only: bool,
    caller: Value,
    payload: &mut u64,
) -> Status {
    let mut exit = crate::method::CheckedExit { status: Status::Ok, payload: 0 };
    let (minimum, caller) = if public_only { (PUBLIC_SEND, Some(caller)) } else { (PRIVATE_SEND, None) };
    let status = send(env, receiver, name, args, block, minimum, caller, Some(&mut exit), payload);
    if !matches!(status, Status::Ok) || matches!(exit.status, Status::Ok) {
        return status;
    }
    *payload = exit.payload;
    core::mem::replace(&mut exit.status, Status::Ok)
}

/// nat_rust_send that reports an escaping `return`/`break` exit as its status.
fn send_reporting_exit(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    minimum: c_int,
    payload: &mut u64,
) -> Status {
    let mut exit = crate::method::CheckedExit { status: Status::Ok, payload: 0 };
    let status = send(env, receiver, name, args, block, minimum, None, Some(&mut exit), payload);
    if !matches!(status, Status::Ok) || matches!(exit.status, Status::Ok) {
        return status;
    }
    *payload = exit.payload;
    core::mem::replace(&mut exit.status, Status::Ok)
}

fn nat_rust_send_from_frame(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    start: usize,
    count: usize,
    has_keywords: bool,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let args = crate::args::NativeArgs::borrowed(start, count, has_keywords);
    send(env, receiver, name, &args, block, PRIVATE_SEND, None, None, payload)
}

fn nat_rust_forward_send(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    start: usize,
    count: usize,
    has_keywords: bool,
    block: Option<crate::block::BlockRef>,
    public_only: bool,
    payload: &mut u64,
) -> Status {
    let args = crate::args::NativeArgs::borrowed(start, count, has_keywords);
    let minimum = if public_only { PUBLIC_SEND } else { PRIVATE_SEND };
    send_reporting_exit(env, receiver, name, &args, block, minimum, payload)
}

fn nat_rust_value_send(
    env: crate::env::EnvRef,
    receiver: Value,
    name: crate::symbol_object::SymbolRef,
    args: &crate::args::NativeArgs,
    payload: &mut u64,
) -> Status {
    send_reporting_exit(env, receiver, name, args, None, PRIVATE_SEND, payload)
}

// How a NoMethodError names its receiver: "nil", "main", "class Foo",
// "module Bar", or "an instance of Baz".
pub(crate) fn missing_method_receiver_label(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    use crate::errors::Part;
    use crate::object::{type_of, CLASS, MODULE};
    if receiver.is_nil() || receiver.is_boolean() {
        return crate::send_with_arguments(env, receiver, c"inspect", &[]);
    }
    let main = crate::global_env::global_env().main_obj();
    if receiver.to_bits() == main as u64 && !main.is_null() {
        return crate::format_start(c"main");
    }
    let object_type = type_of(receiver);
    if object_type == CLASS || object_type == MODULE {
        let kind: &[u8] = if object_type == CLASS { b"class " } else { b"module " };
        return crate::errors::message(env, &[Part::Text(kind), Part::Inspect(receiver)]);
    }
    let class_name =
        crate::module_object::module_name(crate::object::real_class(receiver).to_bits() as *mut c_void, true)?.unwrap_or(Value::NIL);
    crate::errors::message(env, &[Part::Text(b"an instance of "), Part::Display(class_name)])
}

// NoMethodError.new(message, name, args, receiver: receiver) for a failed
// call.
fn nat_rust_new_missing_method_exception(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    args: crate::rust_method::MethodArgs,
    prefix: &CStr,
    preposition: &CStr,
) -> RubyResult<u64> {
    use crate::errors::Part;
    let outcome = (|| {
        let symbol = Value::from_bits(name as u64);
        let label = missing_method_receiver_label(env, receiver)?;
        let message = crate::errors::message(
            env,
            &[
                Part::CText(prefix),
                Part::Text(b" '"),
                crate::symbol_object::name_part(symbol),
                Part::Text(b"' "),
                Part::CText(preposition),
                Part::Text(b" "),
                Part::Display(label),
            ],
        )?;
        let count = args.len();
        let (handle, arguments) = Gc::<ArrayObject>::create(count)?;
        {
            let _lock = crate::gc::GcLock::new();
            let mut index = 0;
            while index < count {
                handle.push(args.get(index));
                index = index.wrapping_add(1);
            }
        }
        let keywords = crate::hash_object::create_hash()?;
        let key = intern_method_name(c"receiver")?;
        crate::hash_object::store_entry(env, keywords, key, receiver)?;
        let values = [message, symbol, arguments, keywords];
        let frame = crate::args::Args::push_values(&values, true)?;
        let class = crate::top_level_constant(env, c"NoMethodError")?;
        let error = crate::send_frame(env, class, c"new", &frame)?;
        Ok(error.to_bits())
    })();
    outcome
}
