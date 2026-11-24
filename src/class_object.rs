use crate::{module_object, read_value_outcome, write_value_outcome, RubyResult, Status, Value};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_uninitialized_class(
        env: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_read_superclass_traits(superclass: Value, singleton: *mut bool) -> bool;
    fn nat_rust_class_initialization_error(
        env: *mut c_void,
        superclass: Value,
        error: ClassInitializationError,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_apply_class_superclass(
        env: *mut c_void,
        receiver: Value,
        superclass: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

// Keep the tags in sync with src/class_object.cpp.
#[repr(u32)]
enum ClassInitializationError {
    AlreadyInitialized,
    NonClassSuperclass,
    ClassSuperclass,
    SingletonSuperclass,
}

unsafe fn validate_superclass(
    env: *mut c_void,
    superclass: Value,
    class_class: Value,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut singleton = false;
    let is_class = unsafe { nat_rust_read_superclass_traits(superclass, &mut singleton) };
    let error = if !is_class {
        ClassInitializationError::NonClassSuperclass
    } else if superclass.to_bits() == class_class.to_bits() {
        ClassInitializationError::ClassSuperclass
    } else if singleton {
        ClassInitializationError::SingletonSuperclass
    } else {
        return Ok(superclass);
    };
    let mut payload = 0;
    let status = unsafe {
        nat_rust_class_initialization_error(env, superclass, error, native_exception, &mut payload)
    };
    read_value_outcome(status, payload)
}

/// # Safety
///
/// The environment and Ruby values must be live. Both outcome slots must be
/// writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_validate_superclass(
    env: *mut c_void,
    superclass: Value,
    class_class: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe { validate_superclass(env, superclass, class_class, native_exception) };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, Ruby values, and optional block must remain live across
/// callbacks. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_class_initialize(
    env: *mut c_void,
    receiver: Value,
    initialized: bool,
    superclass: Value,
    class_class: Value,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if initialized {
        return unsafe {
            nat_rust_class_initialization_error(
                env, superclass, ClassInitializationError::AlreadyInitialized, native_exception,
                payload,
            )
        };
    }

    let outcome = (|| {
        let superclass =
            unsafe { validate_superclass(env, superclass, class_class, native_exception) }?;
        let mut result = 0;
        let status = unsafe {
            nat_rust_apply_class_superclass(env, receiver, superclass, native_exception, &mut result)
        };
        read_value_outcome(status, result)?;
        unsafe { module_object::initialize(env, receiver, block, native_exception) }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the native lookup lock and supplies a live ancestor chain,
/// environment, and writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_class_superclass(
    env: *mut c_void,
    mut parent: *mut c_void,
    initialized: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if !initialized {
        return unsafe { nat_rust_uninitialized_class(env, native_exception, payload) };
    }

    let mut is_iclass = false;
    let mut is_hollow = false;
    while !parent.is_null() {
        let next = unsafe {
            module_object::nat_rust_read_ancestor_links(parent, &mut is_iclass, &mut is_hollow)
        };
        if !is_iclass {
            return unsafe { write_value_outcome(Ok(Value::from_bits(parent as u64)), payload) };
        }
        parent = next;
    }
    unsafe { write_value_outcome(Ok(Value::NIL), payload) }
}
