use crate::{
    class_object::{create_singleton_cell, initialize_subclass},
    lexical_scope,
    module_object::{make_method_alias, nat_rust_find_in_constant_hierarchy, probe_constant},
    nat_rust_run_block_with_args, read_outcome, read_value_outcome, write_value_outcome,
    Block, EvalScopeGuard, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::mem::MaybeUninit;
use core::ptr::null_mut;

#[repr(C)]
struct AllocationTraits {
    singleton: bool,
    requires_initialize: bool,
}

// Keep these tags in sync with MethodDefinitionTarget in src/object.cpp.
#[repr(u32)]
pub(crate) enum MethodDefinitionTarget {
    Module,
    Singleton,
    TopLevel,
    Class,
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_method_definition_target(
    is_module: bool,
    instance_evaluation: bool,
    top_level: bool,
) -> MethodDefinitionTarget {
    if is_module {
        MethodDefinitionTarget::Module
    } else if instance_evaluation {
        MethodDefinitionTarget::Singleton
    } else if top_level {
        MethodDefinitionTarget::TopLevel
    } else {
        MethodDefinitionTarget::Class
    }
}

#[repr(C)]
pub(crate) struct InstanceEvalScope {
    original_self: Value,
}

/// # Safety
///
/// The scope must be live on the current fiber.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_instance_eval_original_self(
    scope: *const InstanceEvalScope,
) -> Value {
    unsafe { (*scope).original_self }
}

/// # Safety
///
/// The environment, Ruby values, block, and optional argument frame must stay
/// live during evaluation. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_instance_evaluate(
    env: *mut c_void,
    receiver: Value,
    original_self: Value,
    args: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let slot = unsafe { nat_rust_instance_eval_slot() };
    let previous = unsafe { slot.read() };
    let mut scope = InstanceEvalScope { original_self };
    let _guard = EvalScopeGuard { slot, previous };
    unsafe { slot.write(&raw mut scope) };

    let outcome = if args.is_null() {
        let mut block = unsafe { Block::new(env, block, native_exception) };
        block.run_with_receiver(&[receiver], Some(receiver))
    } else {
        let mut result = 0;
        let status = unsafe {
            nat_rust_run_block_with_args(env, receiver, args, block, native_exception, &mut result)
        };
        read_value_outcome(status, result)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

enum AllocationMode {
    New,
    Allocate,
}

#[repr(u32)]
enum AllocationError {
    Undefined,
    Singleton,
}

type ResolveScope = unsafe extern "C" fn(
    *mut c_void,
    Value,
    c_int,
    *mut *mut c_void,
    *mut c_void,
    *mut u64,
) -> Status;

extern "C" {
    fn abort() -> !;
    fn nat_rust_alias_unsupported(
        env: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_instance_eval_slot() -> *mut *mut InstanceEvalScope;
    fn nat_rust_read_allocation_traits(klass: Value, traits: *mut AllocationTraits);
    fn nat_rust_allocate_object_cell(
        env: *mut c_void,
        klass: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_allocation_error(
        env: *mut c_void,
        klass: Value,
        error: AllocationError,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_invoke_initialize(
        env: *mut c_void,
        object: Value,
        args: *mut c_void,
        block: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_lookup_type_definition(
        env: *mut c_void,
        namespace: Value,
        receiver: Value,
        name: *mut c_void,
        mode: c_int,
        found: *mut bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_type_definition_kind(value: Value) -> DefinitionKind;
    fn nat_rust_type_definition_superclass(
        env: *mut c_void,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_type_definition_error(
        env: *mut c_void,
        name: *mut c_void,
        value: Value,
        error: DefinitionError,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_create_type_definition(
        env: *mut c_void,
        namespace: Value,
        name: *mut c_void,
        superclass: Value,
        is_module: bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_lookup_singleton(receiver: Value, result: *mut Value) -> SingletonLookup;
    fn nat_rust_singleton_unsupported(
        env: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_prepare_singleton_name(
        env: *mut c_void,
        receiver: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_drop_singleton_name(name: *mut c_void);
    fn nat_rust_freeze_singleton_if_needed(receiver: Value, singleton: Value);
    fn nat_rust_install_singleton(
        env: *mut c_void,
        receiver: Value,
        singleton: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The environment, receiver, optional main class, and interned names must
/// remain live. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_alias(
    env: *mut c_void,
    receiver: Value,
    main_class: Value,
    supported: bool,
    module_body: bool,
    new_name: *mut c_void,
    old_name: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if !supported {
        return unsafe { nat_rust_alias_unsupported(env, native_exception, payload) };
    }
    let outcome = (|| {
        let owner = if !main_class.is_nil() {
            main_class
        } else if module_body {
            receiver
        } else {
            unsafe { singleton_class(env, receiver, native_exception) }?
        };
        unsafe { make_method_alias(env, owner, new_name, old_name, native_exception) }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Keep these tags in sync with src/object.cpp.
#[allow(dead_code)] // The native bridge produces these tags.
#[repr(u32)]
enum SingletonLookup {
    Unsupported,
    Existing,
    Class,
    Object,
}

struct SingletonName(*mut c_void);

impl Drop for SingletonName {
    fn drop(&mut self) {
        unsafe { nat_rust_drop_singleton_name(self.0) };
    }
}

pub(crate) unsafe fn singleton_class(
    env: *mut c_void,
    receiver: Value,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut candidate = Value::NIL;
    let lookup = unsafe { nat_rust_lookup_singleton(receiver, &mut candidate) };
    let mut result = 0;
    match lookup {
        SingletonLookup::Unsupported => {
            let status = unsafe { nat_rust_singleton_unsupported(env, native_exception, &mut result) };
            return read_value_outcome(status, result);
        }
        SingletonLookup::Existing => return Ok(candidate),
        SingletonLookup::Class | SingletonLookup::Object => {}
    }

    let status = unsafe {
        nat_rust_prepare_singleton_name(env, receiver, native_exception, &mut result)
    };
    let name = SingletonName(read_outcome(status, result)? as *mut c_void);
    let parent = match lookup {
        SingletonLookup::Class => {
            let status = unsafe {
                nat_rust_type_definition_superclass(env, receiver, native_exception, &mut result)
            };
            let superclass = read_value_outcome(status, result)?;
            unsafe { singleton_class(env, superclass, native_exception) }?
        }
        _ => candidate,
    };
    let singleton = unsafe { create_singleton_cell(parent, native_exception) }?;
    unsafe {
        nat_rust_freeze_singleton_if_needed(receiver, singleton);
        initialize_subclass(
            singleton.to_bits() as *mut c_void,
            parent.to_bits() as *mut c_void,
            name.0,
            0,
            None,
            native_exception,
        )?;
    }
    let status = unsafe {
        nat_rust_install_singleton(env, receiver, singleton, native_exception, &mut result)
    };
    read_value_outcome(status, result)
}

/// # Safety
///
/// The environment and receiver must remain live across callbacks. Both
/// outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_singleton_class(
    env: *mut c_void,
    receiver: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe { singleton_class(env, receiver, native_exception) };
    unsafe { write_value_outcome(outcome, payload) }
}

// Keep the discriminants in sync with the native type-definition bridge.
#[allow(dead_code)] // The native bridge also returns Other.
#[derive(PartialEq)]
#[repr(u32)]
enum DefinitionKind {
    Other,
    Class,
    Module,
}

#[repr(u32)]
enum DefinitionError {
    ExpectedClass,
    ExpectedModule,
    SuperclassMismatch,
}

/// # Safety
///
/// The environment, Ruby values, and interned name must remain live across
/// callbacks. The native exception and payload slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_define_type(
    env: *mut c_void,
    namespace: Value,
    receiver: Value,
    name: *mut c_void,
    mode: c_int,
    superclass: Value,
    is_module: bool,
    explicit_superclass: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let mut found = false;
        let status = unsafe {
            nat_rust_lookup_type_definition(
                env, namespace, receiver, name, mode, &mut found, native_exception, &mut result,
            )
        };
        let value = read_value_outcome(status, result)?;
        if !found {
            let status = unsafe {
                nat_rust_create_type_definition(
                    env, namespace, name, superclass, is_module, native_exception, &mut result,
                )
            };
            return read_value_outcome(status, result);
        }

        let kind = unsafe { nat_rust_type_definition_kind(value) };
        let error = if is_module && kind != DefinitionKind::Module {
            DefinitionError::ExpectedModule
        } else if !is_module && kind != DefinitionKind::Class {
            DefinitionError::ExpectedClass
        } else if !is_module && explicit_superclass {
            let status = unsafe {
                nat_rust_type_definition_superclass(env, value, native_exception, &mut result)
            };
            if read_outcome(status, result)? == superclass.to_bits() {
                return Ok(value);
            }
            DefinitionError::SuperclassMismatch
        } else {
            return Ok(value);
        };
        let status = unsafe {
            nat_rust_type_definition_error(env, name, value, error, native_exception, &mut result)
        };
        read_value_outcome(status, result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn allocate_instance(
    env: *mut c_void,
    klass: Value,
    mode: AllocationMode,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut traits = MaybeUninit::uninit();
    unsafe { nat_rust_read_allocation_traits(klass, traits.as_mut_ptr()) };
    let traits = unsafe { traits.assume_init() };

    let mut result = 0;
    let error = if matches!(mode, AllocationMode::Allocate) && traits.requires_initialize {
        AllocationError::Undefined
    } else if traits.singleton {
        AllocationError::Singleton
    } else {
        let status = unsafe { nat_rust_allocate_object_cell(env, klass, native_exception, &mut result) };
        let object = read_value_outcome(status, result)?;
        if !object.is_nil() {
            return Ok(object);
        }
        // The default `new` requires a native constructor.
        if matches!(mode, AllocationMode::New) {
            unsafe { abort() };
        }
        AllocationError::Undefined
    };
    let status = unsafe { nat_rust_allocation_error(env, klass, error, native_exception, &mut result) };
    read_value_outcome(status, result)
}

/// # Safety
///
/// The environment and class must be live across callbacks, and both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_object_allocate(
    env: *mut c_void,
    klass: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe { allocate_instance(env, klass, AllocationMode::Allocate, native_exception) };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, class, argument frame, and optional block must be
/// live across callbacks. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_object_new(
    env: *mut c_void,
    klass: Value,
    args: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let object = unsafe { allocate_instance(env, klass, AllocationMode::New, native_exception) }?;
        let mut result = 0;
        let status = unsafe {
            nat_rust_invoke_initialize(env, object, args, block, native_exception, &mut result)
        };
        read_outcome(status, result)?;
        Ok(object)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies live environment,
/// lexical scope, class and symbol handles, and writable outcome slots.
/// The scope resolver captures native exceptions.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_constant(
    env: *mut c_void,
    namespace: Value,
    mut lexical: *mut c_void,
    name: *mut c_void,
    mode: c_int,
    resolve_scope: ResolveScope,
    object: *mut c_void,
    basic_object: *mut c_void,
    owner: *mut *mut c_void,
    constant: *mut *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    const NOT_STRICT: c_int = 0;
    const STRICT: c_int = 1;
    const STRICT_PRIVATE: c_int = 2;

    if mode == NOT_STRICT {
        while !lexical.is_null() {
            let (parent, module) = unsafe { lexical_scope::links(lexical) };
            let found = unsafe { probe_constant(module, name, owner) };
            if !found.is_null() {
                unsafe { constant.write(found) };
                return Status::Ok;
            }
            lexical = parent;
        }
    }

    let mut scope = null_mut();
    let status =
        unsafe { resolve_scope(env, namespace, mode, &mut scope, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let mut found = if scope.is_null() {
        null_mut()
    } else if mode == STRICT_PRIVATE {
        unsafe { probe_constant(scope, name, owner) }
    } else {
        let include_object = mode == STRICT && (scope == object || scope == basic_object);
        let (object_boundary, basic_boundary) =
            if include_object { (null_mut(), null_mut()) } else { (object, basic_object) };
        unsafe {
            nat_rust_find_in_constant_hierarchy(scope, name, object_boundary, basic_boundary, owner)
        }
    };
    if found.is_null() && mode == NOT_STRICT {
        found = unsafe {
            nat_rust_find_in_constant_hierarchy(object, name, null_mut(), null_mut(), owner)
        };
    }
    unsafe { constant.write(found) };
    Status::Ok
}
