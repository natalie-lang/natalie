// Registers the builtin methods listed in lib/natalie/compiler/binding_gen.rb.
// That script generates build/generated/bindings.rs: one `Binding` per
// method and a small wrapper that checks the arity and gathers declared
// keywords before calling the Rust implementation.

use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::rust_method::Keyword;
use crate::{write_value_outcome, RubyResult, Status, Value};
use core::ffi::{c_int, c_void, CStr};

pub(crate) type MethodFn =
    unsafe extern "C" fn(crate::env::EnvRef, Value, *const c_void, *const Keyword, Option<crate::block::BlockRef>, &mut u64) -> Status;

pub(crate) type WrapperFn =
    unsafe extern "C" fn(crate::env::EnvRef, Value, *mut c_void, Option<crate::block::BlockRef>, &mut u64) -> Status;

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

// The wrapper installed at boot identifies the original implementation,
// including aliases such as Integer#== for Integer#===.
pub(crate) fn is_public_integer_operator(method: crate::method::MethodRef, visibility: u32, name: &[u8]) -> bool {
    if visibility != Visibility::Public.code() {
        return false;
    }
    let Some(entry) = crate::method::unbound_native_entry(method) else { return false };
    crate::bindings::BINDINGS.iter().any(|binding| {
        entry == binding.wrapper as *const c_void
            && binding.kind == Kind::Instance
            && binding.owner == c"Integer"
            && (binding.name.to_bytes() == name || binding.aliases.iter().any(|alias| alias.to_bytes() == name))
    })
}

fn intern(name: &CStr) -> RubyResult<Value> {
    crate::value::intern_method_name(name)
}

/// Removes the declared keywords from the call's keyword Hash into `slots`,
/// rejecting any others.
fn gather_keywords(env: crate::env::EnvRef, binding: &Binding, args: &crate::args::NativeArgs, slots: &mut [Keyword]) -> RubyResult<()> {
    let Some(names) = binding.keywords else {
        return Ok(());
    };
    let cursor = &args.cursor;
    let hash = cursor.keyword_hash();
    if hash.is_some() {
        cursor.remove_keyword();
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
        let key = intern(name)?;
        if let Some(value) = crate::hash_object::lookup_entry(env, hash, key, true)? {
            *slot = Keyword::new(value, true);
        }
        index = index.wrapping_add(1);
    }
    if crate::hash_object::hash_len(hash) == 0 {
        return Ok(());
    }
    let keys = crate::send_with_arguments(env, hash, c"keys", &[])?;
    let count = crate::hash_object::hash_len(hash);
    let message = crate::format_start(if count == 1 { c"unknown keyword: " } else { c"unknown keywords: " })?;
    let mut position = 0;
    while let Some(key) = Gc::<ArrayObject>::from_value(keys).and_then(|keys| keys.get(position)) {
        if position > 0 {
            crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c", ")?])?;
        }
        let inspected = crate::send_with_arguments(env, key, c"inspect", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[inspected])?;
        position = position.wrapping_add(1);
    }
    crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Display(message)])
}

/// Runs one generated wrapper: gathers keywords, checks the arity, and calls
/// the method with its keywords and (if it takes one) its block.
#[allow(clippy::too_many_arguments)]
pub(crate) fn call_binding(
    binding: &Binding,
    function: MethodFn,
    slots: &mut [Keyword],
    env: crate::env::EnvRef,
    receiver: Value,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let prepared = (|| {
        gather_keywords(env, binding, args, slots)?;
        let count = args.cursor.size(true);
        crate::args::check_positional_argc(env, count, binding.min, binding.max)
    })();
    if let Err(exit) = prepared {
        return write_value_outcome(Err(exit), payload);
    }
    let keywords = if binding.keywords.is_some() { slots.as_ptr() } else { core::ptr::null() };
    let block = if binding.pass_block { block } else { None };
    // SAFETY: `function` is a `rust_method!` export; the frame is borrowed
    // for the call and `keywords` is null or `slots`, which outlives it.
    unsafe { function(env, receiver, args.as_ptr(), keywords, block, payload) }
}

// The class or module a binding goes on: a constant path from Object
// (`Encoding::Converter`), or the main object.
fn owner_of(env: crate::env::EnvRef, path: &'static CStr) -> RubyResult<Value> {
    let global = crate::global_env::global_env();
    if path == c"main_obj" {
        return Ok(Value::from_bits(global.main_obj() as u64));
    }
    let mut owner = Value::from_bits(global.class(crate::object::BuiltinClass::Object) as u64);
    for component in path.to_bytes().split(|&byte| byte == b':').filter(|name| !name.is_empty()) {
        let Some(value) = crate::constant::own_constant_value(owner, component) else {
            return crate::errors::raise(
                env,
                c"NameError",
                &[crate::errors::Part::Text(b"binding owner not found: "), crate::errors::Part::CText(path)],
            );
        };
        owner = value;
    }
    Ok(owner)
}

fn singleton(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    crate::object::nat_rust_singleton_class(env, value)
}

fn register(env: crate::env::EnvRef, binding: &Binding) -> RubyResult<()> {
    let owner = owner_of(env, binding.owner)?;
    let target = if binding.kind == Kind::Singleton { singleton(env, owner)? } else { owner };
    let name = intern(binding.name)?;
    let scope = crate::env::env_lexical_scope(env);
    unsafe {
        crate::module_object::nat_rust_define_native_method(
            env,
            target,
            name.to_bits() as *mut c_void,
            scope,
            core::ptr::null(),
            binding.arity,
            Visibility::Public.code(),
            core::ptr::null(),
            Some(binding.wrapper),
        )
    }?;
    if binding.kind == Kind::ModuleFunction {
        let frame = crate::args::Args::push_values(core::slice::from_ref(&name), false)?;
        let args = crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false);
        unsafe {
            crate::module_object::nat_rust_module_function(
                env,
                owner,
                crate::rust_method::MethodArgs::from_frame(core::ptr::addr_of!(args).cast()),
                1,
            )
        }?;
    }
    let default_visibility = if binding.kind == Kind::ModuleFunction { Visibility::Private } else { Visibility::Public };
    if binding.visibility != default_visibility {
        crate::module_object::nat_rust_update_named_method_visibility(
            env,
            target,
            name.to_bits() as *mut c_void,
            binding.visibility.code(),
        )?;
    }
    let mut index = 0;
    while let Some(alias) = binding.aliases.get(index) {
        let alias = intern(alias)?;
        crate::module_object::nat_rust_make_method_alias(env, target, alias.to_bits() as *mut c_void, name.to_bits() as *mut c_void)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn undefine(env: crate::env::EnvRef, owner: &'static CStr, name: &'static CStr, singleton_method: bool) -> RubyResult<()> {
    let owner = owner_of(env, owner)?;
    let target = if singleton_method { singleton(env, owner)? } else { owner };
    let name = intern(name)?;
    crate::module_object::nat_rust_mutate_method_under_lock(env, target, name.to_bits() as *mut c_void, false, false).map(|_| ())
}

/// Defines every builtin method. Startup calls this once the core classes
/// exist.
pub(crate) fn nat_rust_init_bindings(env: crate::env::EnvRef) -> RubyResult<Value> {
    let outcome = (|| {
        let mut index = 0;
        while let Some(binding) = crate::bindings::BINDINGS.get(index) {
            register(env, binding)?;
            index = index.wrapping_add(1);
        }
        let mut index = 0;
        while let Some(&(owner, name, singleton_method)) = crate::bindings::UNDEFINED.get(index) {
            undefine(env, owner, name, singleton_method)?;
            index = index.wrapping_add(1);
        }
        Ok(Value::NIL)
    })();
    outcome
}
