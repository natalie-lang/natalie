// Registers the builtin methods listed in lib/natalie/compiler/binding_gen.rb.
// That script generates build/generated/bindings.rs: one `Binding` per
// method and a small wrapper that checks the arity and gathers declared
// keywords before calling the Rust implementation.

use crate::rust_method::Keyword;
use crate::{read_outcome, read_value_outcome, write_value_outcome, RubyResult, Status, Value};
use core::ffi::{c_int, c_void, CStr};

pub(crate) type MethodFn =
    unsafe extern "C" fn(*mut c_void, Value, *const c_void, *const Keyword, *mut c_void, *mut c_void, *mut u64) -> Status;

pub(crate) type WrapperFn = unsafe extern "C" fn(*mut c_void, Value, *mut c_void, *mut c_void, *mut c_void, *mut u64) -> Status;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Instance,
    Singleton,
    // A private instance method plus a public singleton method.
    ModuleFunction,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Visibility {
    Private,
    Public,
}

impl Visibility {
    // MethodVisibility's values.
    fn code(self) -> u32 {
        match self {
            Visibility::Private => 0,
            Visibility::Public => 2,
        }
    }
}

pub(crate) struct Binding {
    /// The class or module's constant path, or "main_obj" for the main
    /// object.
    pub(crate) owner: &'static CStr,
    pub(crate) name: &'static CStr,
    pub(crate) arity: c_int,
    pub(crate) min: usize,
    /// usize::MAX for no upper bound.
    pub(crate) max: usize,
    /// Declared keyword names, or None to pass the keyword Hash as one
    /// keyword (`kwargs: true`). Empty when the method takes no keywords.
    pub(crate) keywords: Option<&'static [&'static CStr]>,
    pub(crate) pass_block: bool,
    pub(crate) kind: Kind,
    pub(crate) visibility: Visibility,
    pub(crate) aliases: &'static [&'static CStr],
    pub(crate) wrapper: WrapperFn,
}

fn intern(name: &CStr, ne: *mut c_void) -> RubyResult<Value> {
    crate::value::intern_method_name(name, ne)
}

// Removes the declared keywords from the call's keyword Hash into `slots`,
// rejecting any others.
unsafe fn gather_keywords(
    env: *mut c_void, binding: &Binding, args: *mut crate::args::NativeArgs, slots: &mut [Keyword], ne: *mut c_void,
) -> RubyResult<()> {
    let Some(names) = binding.keywords else {
        return Ok(());
    };
    let cursor = unsafe { &mut (*args).cursor };
    let hash = cursor.keyword_hash();
    if hash.is_some() {
        unsafe { crate::args::nat_rust_remove_keyword_arg(cursor) };
    }
    if names.is_empty() {
        if let Some(slot) = slots.get_mut(0) {
            *slot = Keyword::new(hash.unwrap_or(Value::NIL), hash.is_some());
        }
        return Ok(());
    }
    let Some(hash) = hash else { return Ok(()) };
    let mut index = 0;
    while let (Some(name), Some(slot)) = (names.get(index), slots.get_mut(index)) {
        let key = intern(name, ne)?;
        if let Some(value) = crate::hash_object::lookup_entry(env, hash, key, true, ne)? {
            *slot = Keyword::new(value, true);
        }
        index = index.wrapping_add(1);
    }
    if crate::hash_object::hash_len(hash) == 0 {
        return Ok(());
    }
    let keys = crate::send_with_arguments(env, hash, c"keys", &[], ne)?;
    let count = crate::hash_object::hash_len(hash);
    let message = crate::format_start(if count == 1 { c"unknown keyword: " } else { c"unknown keywords: " }, ne)?;
    let mut position = 0;
    while let Some(key) = crate::array_object::ArrayHandle::from_value(keys).and_then(|keys| keys.get(position)) {
        if position > 0 {
            crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c", ", ne)?], ne)?;
        }
        let inspected = crate::send_with_arguments(env, key, c"inspect", &[], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[inspected], ne)?;
        position = position.wrapping_add(1);
    }
    crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Display(message)], ne)
}

/// Runs one generated wrapper: gathers keywords, checks the arity, and calls
/// the method with its keywords and (if it takes one) its block.
///
/// # Safety
///
/// `args` is the call's argument frame and the outcome slots are writable.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn call_binding(
    binding: &Binding, function: MethodFn, slots: &mut [Keyword], env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void,
    ne: *mut c_void, payload: *mut u64,
) -> Status {
    let args = args.cast::<crate::args::NativeArgs>();
    let prepared = (|| {
        unsafe { gather_keywords(env, binding, args, slots, ne) }?;
        let count = unsafe { (*args).cursor.size(true) };
        crate::args::check_argc(env, count, binding.min, binding.max, 0, &|_| Ok(Value::NIL), ne)
    })();
    if let Err(exit) = prepared {
        return unsafe { write_value_outcome(Err(exit), payload) };
    }
    let keywords = if binding.keywords.is_some() { slots.as_ptr() } else { core::ptr::null() };
    let block = if binding.pass_block { block } else { core::ptr::null_mut() };
    unsafe { function(env, receiver, args.cast(), keywords, block, ne, payload) }
}

// The class or module a binding goes on: a constant path from Object
// (`Encoding::Converter`), or the main object.
fn owner_of(env: *mut c_void, path: &'static CStr, ne: *mut c_void) -> RubyResult<Value> {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    let global = unsafe { &*crate::global_env::global_env_data() };
    if path == c"main_obj" {
        return Ok(Value::from_bits(global.main_obj as u64));
    }
    let bytes = path.as_ptr().cast::<u8>();
    let length = unsafe { strlen(path.as_ptr()) };
    let mut owner = global.classes[9];
    let mut start = 0;
    while start < length {
        let mut end = start;
        while end < length && unsafe { bytes.add(end).read() } != b':' {
            end = end.wrapping_add(1);
        }
        owner = unsafe { crate::constant::own_constant_value_bytes(owner, bytes.wrapping_add(start), end.wrapping_sub(start)) };
        if owner.is_null() {
            return crate::errors::raise(env, c"NameError", &[crate::errors::Part::Text(b"binding owner not found: "), crate::errors::Part::CText(path)], ne);
        }
        start = end.wrapping_add(2);
    }
    Ok(Value::from_bits(owner as u64))
}

fn singleton(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { crate::object::nat_rust_singleton_class(env, value, ne, &mut detail) };
    read_value_outcome(status, detail)
}

fn register(env: *mut c_void, binding: &Binding, ne: *mut c_void) -> RubyResult<()> {
    let owner = owner_of(env, binding.owner, ne)?;
    let target = if binding.kind == Kind::Singleton { singleton(env, owner, ne)? } else { owner };
    let name = intern(binding.name, ne)?;
    let scope = unsafe { crate::env::env_lexical_scope(env) };
    let mut detail = 0;
    let status = unsafe {
        crate::module_object::nat_rust_define_native_method(
            env, target, name.to_bits() as *mut c_void, scope, core::ptr::null(), binding.arity, 0, Visibility::Public.code(),
            core::ptr::null(), binding.wrapper as *const c_void, ne, &mut detail,
        )
    };
    read_outcome(status, detail)?;
    if binding.kind == Kind::ModuleFunction {
        let frame = unsafe { crate::args::Args::push(&crate::args::ArgsSource::values(&name), 1, false, ne) }?;
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        let status = unsafe { crate::module_object::nat_rust_module_function(env, owner, core::ptr::addr_of!(args).cast(), 1, ne, &mut detail) };
        read_outcome(status, detail)?;
    }
    let default_visibility = if binding.kind == Kind::ModuleFunction { Visibility::Private } else { Visibility::Public };
    if binding.visibility != default_visibility {
        let status = unsafe {
            crate::module_object::nat_rust_update_named_method_visibility(env, owner, name.to_bits() as *mut c_void, binding.visibility.code(), ne, &mut detail)
        };
        read_outcome(status, detail)?;
    }
    let mut index = 0;
    while let Some(alias) = binding.aliases.get(index) {
        let alias = intern(alias, ne)?;
        let status = unsafe {
            crate::module_object::nat_rust_make_method_alias(env, target, alias.to_bits() as *mut c_void, name.to_bits() as *mut c_void, ne, &mut detail)
        };
        read_outcome(status, detail)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn undefine(env: *mut c_void, owner: &'static CStr, name: &'static CStr, singleton_method: bool, ne: *mut c_void) -> RubyResult<()> {
    let owner = owner_of(env, owner, ne)?;
    let target = if singleton_method { singleton(env, owner, ne)? } else { owner };
    let name = intern(name, ne)?;
    let mut detail = 0;
    let status = unsafe { crate::module_object::nat_rust_mutate_method_under_lock(env, target, name.to_bits() as *mut c_void, false, false, ne, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

/// Defines every builtin method. Startup calls this once the core classes
/// exist.
///
/// # Safety
///
/// `env` is the top frame and the outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_bindings(env: *mut c_void, ne: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let mut index = 0;
        while let Some(binding) = crate::bindings::BINDINGS.get(index) {
            register(env, binding, ne)?;
            index = index.wrapping_add(1);
        }
        let mut index = 0;
        while let Some(&(owner, name, singleton_method)) = crate::bindings::UNDEFINED.get(index) {
            undefine(env, owner, name, singleton_method, ne)?;
            index = index.wrapping_add(1);
        }
        Ok(Value::NIL)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}
