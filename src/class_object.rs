use crate::{module_object, read_value_outcome, write_value_outcome, RubyResult, Status, Value};
use core::{
    ffi::{c_int, c_void},
    ptr,
};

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
    fn nat_rust_subclass_parent(parent: *mut c_void, object_type: *mut c_int) -> *mut c_void;
    fn nat_rust_create_singleton_subclass(
        parent_singleton: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_finish_subclass(
        subclass: *mut c_void,
        parent: *mut c_void,
        singleton: *mut c_void,
        name: *const c_void,
        singleton_depth: usize,
        object_type: c_int,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

unsafe fn initialize_subclass(
    subclass: *mut c_void,
    parent: *mut c_void,
    name: *const c_void,
    singleton_depth: usize,
    object_type: Option<c_int>,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut parent_type = 0;
    let parent_singleton = unsafe { nat_rust_subclass_parent(parent, &mut parent_type) };
    let mut payload = 0;
    let singleton = if parent_singleton.is_null() {
        ptr::null_mut()
    } else {
        let status = unsafe {
            nat_rust_create_singleton_subclass(parent_singleton, native_exception, &mut payload)
        };
        let singleton = read_value_outcome(status, payload)?.to_bits() as *mut c_void;
        unsafe {
            initialize_subclass(
                singleton,
                parent_singleton,
                name,
                singleton_depth.wrapping_add(1),
                None,
                native_exception,
            )
        }?;
        singleton
    };
    let status = unsafe {
        nat_rust_finish_subclass(
            subclass,
            parent,
            singleton,
            name,
            singleton_depth,
            object_type.unwrap_or(parent_type),
            native_exception,
            &mut payload,
        )
    };
    read_value_outcome(status, payload)
}

/// # Safety
///
/// Both class cells, the native name (if supplied), and the output slots must
/// stay live across allocation. The parent must have been validated or come
/// from the trusted bootstrap or singleton-class setup.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_initialize_subclass(
    subclass: *mut c_void,
    parent: *mut c_void,
    name: *const c_void,
    object_type: c_int,
    has_type: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = unsafe {
        initialize_subclass(
            subclass,
            parent,
            name,
            0,
            has_type.then_some(object_type),
            native_exception,
        )
    };
    unsafe { write_value_outcome(outcome, payload) }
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
        unsafe {
            initialize_subclass(
                receiver.to_bits() as *mut c_void,
                superclass.to_bits() as *mut c_void,
                ptr::null(),
                0,
                None,
                native_exception,
            )
        }?;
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
