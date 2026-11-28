use crate::{
    module_object, nat_rust_visit_cell, read_value_outcome, write_value_outcome,
    RubyResult, Status, Value,
};
use core::{
    ffi::{c_int, c_void},
    ptr,
};

// Shared with class_object.hpp while native accessors still read these fields.
#[repr(C)]
pub(crate) struct ClassData {
    attached_object: *mut c_void,
    pub(crate) object_type: c_int,
    singleton: bool,
    initialized: bool,
    iclass: bool,
    allocation_hook: *mut c_void,
}

const _: () = assert!(core::mem::size_of::<ClassData>() == 24);
const _: () = assert!(core::mem::align_of::<ClassData>() == 8);
const _: () = assert!(core::mem::offset_of!(ClassData, attached_object) == 0);
const _: () = assert!(core::mem::offset_of!(ClassData, object_type) == 8);
const _: () = assert!(core::mem::offset_of!(ClassData, singleton) == 12);
const _: () = assert!(core::mem::offset_of!(ClassData, initialized) == 13);
const _: () = assert!(core::mem::offset_of!(ClassData, iclass) == 14);
const _: () = assert!(core::mem::offset_of!(ClassData, allocation_hook) == 16);

/// # Safety
///
/// The supplied value must be a live class.
pub(crate) unsafe fn allocation_metadata(klass: Value) -> (usize, bool) {
    let data = unsafe { &*nat_rust_read_superclass_data(klass) };
    (data.object_type as usize, data.singleton)
}

/// # Safety
///
/// The destination must be writable storage for the class payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_class_data(
    data: *mut ClassData,
    object_type: c_int,
) {
    unsafe {
        data.write(ClassData {
            attached_object: ptr::null_mut(),
            object_type,
            singleton: false,
            initialized: false,
            iclass: false,
            allocation_hook: ptr::null_mut(),
        })
    };
}

/// # Safety
///
/// The source must be live and the destination must be distinct writable
/// storage.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_copy_class_data(
    data: *mut ClassData,
    source: *const ClassData,
) {
    let source = unsafe { &*source };
    // The original singleton class keeps its attachment. A clone acquires
    // an attachment when it is installed on its new owner.
    unsafe {
        data.write(ClassData {
            attached_object: ptr::null_mut(),
            object_type: source.object_type,
            singleton: source.singleton,
            initialized: source.initialized,
            iclass: false,
            allocation_hook: ptr::null_mut(),
        })
    };
}

/// # Safety
///
/// The class data must be live and writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_mark_class_initialized(
    data: *mut ClassData,
    object_type: c_int,
) {
    let data = unsafe { &mut *data };
    data.object_type = object_type;
    data.initialized = true;
}

/// # Safety
///
/// The class data and visitor must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_class_data(
    data: *const ClassData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let attached_object = unsafe { (*data).attached_object };
    if attached_object.is_null() {
        return Status::Ok;
    }
    unsafe { nat_rust_visit_cell(visitor, attached_object, native_exception, payload) }
}

pub(crate) unsafe fn create_singleton_cell(
    parent: Value,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    create_class(parent.to_bits() as *mut c_void, native_exception)
}

pub(crate) unsafe fn initialize_subclass(
    subclass: *mut c_void,
    parent: *mut c_void,
    name: *const u8,
    name_length: usize,
    singleton_depth: usize,
    object_type: Option<c_int>,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let parent_data = unsafe { nat_rust_class_data(Value::from_bits(parent as u64)) };
    let parent_singleton = crate::object::existing_singleton_class(Value::from_bits(parent as u64)).map_or(ptr::null_mut(), |class| class.to_bits() as *mut c_void);
    let parent_type = unsafe { (*parent_data).object_type };
    let singleton = if parent_singleton.is_null() {
        ptr::null_mut()
    } else {
        let parent_value = Value::from_bits(parent_singleton as u64);
        let singleton = unsafe { create_singleton_cell(parent_value, native_exception) }?
            .to_bits() as *mut c_void;
        unsafe {
            initialize_subclass(
                singleton,
                parent_singleton,
                name,
                name_length,
                singleton_depth.wrapping_add(1),
                None,
                native_exception,
            )
        }?;
        singleton
    };
    let data = unsafe { finish_subclass(subclass, parent, singleton, name, name_length, singleton_depth) };
    unsafe { nat_rust_mark_class_initialized(data, object_type.unwrap_or(parent_type)) };
    Ok(Value::from_bits(subclass as u64))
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
    name: *const u8,
    name_length: usize,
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
            name_length,
            0,
            has_type.then_some(object_type),
            native_exception,
        )
    };
    unsafe { write_value_outcome(outcome, payload) }
}

// Keep the tags in sync with src/class_object.cpp.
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
    let superclass_data = unsafe { nat_rust_read_superclass_data(superclass) };
    let error = if superclass_data.is_null() {
        ClassInitializationError::NonClassSuperclass
    } else if superclass.to_bits() == class_class.to_bits() {
        ClassInitializationError::ClassSuperclass
    } else if unsafe { (*superclass_data).singleton } {
        ClassInitializationError::SingletonSuperclass
    } else {
        return Ok(superclass);
    };
    let mut payload = 0;
    let status = unsafe {
        class_initialization_error(env, superclass, error, native_exception, &mut payload)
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
/// The environment, class data, Ruby values, and optional block must remain
/// live across callbacks. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_class_initialize(
    env: *mut c_void,
    receiver: Value,
    data: *const ClassData,
    superclass: Value,
    class_class: Value,
    block: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if unsafe { (*data).initialized } {
        return unsafe {
            class_initialization_error(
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
/// The caller holds the native lookup lock and supplies live class data, a
/// live ancestor chain and environment, and writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_class_superclass(
    env: *mut c_void,
    data: *const ClassData,
    mut parent: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if !unsafe { (*data).initialized } {
        return unsafe { uninitialized_class(env, native_exception, payload) };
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

extern "C" {
}

fn class_data(class: Value) -> *const ClassData {
    unsafe { nat_rust_class_data(class) }
}

crate::rust_method::rust_method!(nat_rust_class_initialize_method, |env, class, args, _, block, ne| {
    let superclass = if args.len() > 0 { args.get(0) } else { crate::top_level_constant(env, c"Object", ne)? };
    let class_class = crate::top_level_constant(env, c"Class", ne)?;
    let mut detail = 0;
    let status = unsafe { nat_rust_class_initialize(env, class, class_data(class), superclass, class_class, block, ne, &mut detail) };
    crate::read_value_outcome(status, detail)
});
crate::rust_method::rust_method!(nat_rust_class_superclass_method, |env, class, _, _, _, ne| {
    let _lock = crate::gc::GcLock::new();
    let (mut is_iclass, mut is_hollow) = (false, false);
    let parent = unsafe {
        module_object::nat_rust_read_ancestor_links(class.to_bits() as *mut c_void, &mut is_iclass, &mut is_hollow)
    };
    let mut detail = 0;
    let status = unsafe { nat_rust_class_superclass(env, class_data(class), parent, ne, &mut detail) };
    crate::read_value_outcome(status, detail)
});
crate::rust_method::rust_method!(nat_rust_class_singleton_class_p, |_, class, _, _, _, _| {
    Ok(Value::from_bool(unsafe { (*class_data(class)).singleton }))
});

unsafe fn uninitialized_class(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"uninitialized class")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn class_initialization_error(env: *mut c_void, superclass: Value, error: ClassInitializationError, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = match error {
        ClassInitializationError::AlreadyInitialized => raise(env, c"TypeError", &[Part::Text(b"already initialized class")], native_exception),
        ClassInitializationError::NonClassSuperclass => {
            let parts = [Part::Text(b"superclass must be an instance of Class (given an instance of "), Part::ClassOf(superclass), Part::Text(b")")];
            raise(env, c"TypeError", &parts, native_exception)
        }
        ClassInitializationError::ClassSuperclass => raise(env, c"TypeError", &[Part::Text(b"can't make subclass of Class")], native_exception),
        ClassInitializationError::SingletonSuperclass => {
            raise(env, c"TypeError", &[Part::Text(b"can't make subclass of singleton class")], native_exception)
        }
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// ClassData follows the 48-byte header and 112-byte ModuleData.
const CLASS_DATA_OFFSET: usize = 160;

/// # Safety
///
/// `class` must be a live class.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_class_data(class: Value) -> *const ClassData {
    (class.to_bits() as *const u8).wrapping_add(CLASS_DATA_OFFSET).cast()
}

unsafe fn nat_rust_read_superclass_data(superclass: Value) -> *const ClassData {
    if unsafe { crate::object::nat_rust_value_type(superclass) } == crate::object::CLASS {
        unsafe { nat_rust_class_data(superclass) }
    } else {
        core::ptr::null()
    }
}

/// The instance type a class allocates, as an `ObjectType` number.
///
/// # Safety
///
/// `class` must be a live class.
pub(crate) unsafe fn object_type_slot(class: Value) -> *mut c_int {
    unsafe { core::ptr::addr_of!((*nat_rust_class_data(class)).object_type).cast_mut() }
}

/// A class's singleton and IClass flags, and the object a singleton class
/// is attached to.
///
/// # Safety
///
/// `class` must be a live class.
pub(crate) unsafe fn class_kind(class: Value) -> (bool, bool, *mut c_void) {
    let data = unsafe { &*nat_rust_class_data(class) };
    (data.singleton, data.iclass, data.attached_object)
}

/// Marks `class` as the singleton class attached to `object`.
///
/// # Safety
///
/// `class` must be a live class.
pub(crate) unsafe fn attach_singleton(class: Value, object: Value) {
    let data = unsafe { nat_rust_class_data(class) }.cast_mut();
    unsafe {
        (*data).singleton = true;
        (*data).attached_object = object.to_bits() as *mut c_void;
    }
}

// Attaches the subclass's singleton class, names it (wrapped in one
// "#<Class:...>" per singleton level), and links it below `parent`.
unsafe fn finish_subclass(
    subclass: *mut c_void, parent: *mut c_void, singleton: *mut c_void, name: *const u8, name_length: usize, singleton_depth: usize,
) -> *mut ClassData {
    extern "C" {
        fn abort() -> !;
    }
    if !singleton.is_null() {
        unsafe { crate::object::set_singleton_class(Value::from_bits(subclass as u64), Value::from_bits(singleton as u64)) };
    }
    if !name.is_null() && name_length != 0 {
        let mut full = crate::byte_buffer::Bytes::new();
        let mut level = 0;
        while level < singleton_depth {
            full.extend(b"#<Class:");
            level = level.wrapping_add(1);
        }
        let mut index = 0;
        while index < name_length {
            full.push(unsafe { name.wrapping_add(index).read() });
            index = index.wrapping_add(1);
        }
        while level > 0 {
            full.push(b'>');
            level = level.wrapping_sub(1);
        }
        if full.failed {
            unsafe { abort() };
        }
        let _lock = crate::gc::GcLock::new();
        unsafe { crate::module_object::nat_rust_set_local_module_name(crate::module_object::identity_of(subclass), full.data, full.length) };
    }
    unsafe { crate::module_object::nat_rust_set_module_chain_next(crate::module_object::ancestry_of(subclass).cast_mut(), parent) };
    unsafe { nat_rust_class_data(Value::from_bits(subclass as u64)) }.cast_mut()
}

const CLASS_SIZE: usize = CLASS_DATA_OFFSET + core::mem::size_of::<ClassData>();

fn class_data_mut(class: Value) -> *mut ClassData {
    (class.to_bits() as *mut u8).wrapping_add(CLASS_DATA_OFFSET).cast()
}

/// A new class cell of class `metaclass`, not yet a subclass of anything.
pub(crate) fn create_class(metaclass: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    create_class_cell(metaclass, CLASS_SIZE, native_exception)
}

fn create_class_cell(metaclass: *mut c_void, size: usize, native_exception: *mut c_void) -> RubyResult<Value> {
    let class = crate::module_object::allocate_module_cell(metaclass, crate::object::CLASS, size, native_exception)?;
    unsafe { nat_rust_init_class_data(class_data_mut(class), crate::object::OBJECT) };
    Ok(class)
}

pub(crate) unsafe extern "C" fn copy_class(_env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::module_object::copy_module_cell(source, CLASS_SIZE, native_exception).map(|copy| {
        unsafe { nat_rust_copy_class_data(class_data_mut(copy), nat_rust_class_data(source)) };
        copy
    });
    unsafe { write_value_outcome(outcome, payload) }
}

/// Class.allocate.
pub(crate) unsafe extern "C" fn construct_class(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(create_class(klass.to_bits() as *mut c_void, native_exception), payload) }
}

/// The class's superclass (skipping proxies), or nil.
pub(crate) fn class_superclass(env: *mut c_void, class: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let next = unsafe { (*crate::module_object::ancestry_of(class.to_bits() as *mut c_void)).next };
    let mut payload = 0;
    let status = unsafe { nat_rust_class_superclass(env, nat_rust_class_data(class), next, native_exception, &mut payload) };
    read_value_outcome(status, payload)
}

/// A proxy class (iclass) that puts `wrapped`'s methods in an ancestor chain
/// before `superclass`. `includer` is null for a prepend origin.
pub(crate) fn create_iclass(wrapped: *mut c_void, superclass: *mut c_void, includer: *mut c_void, native_exception: *mut c_void) -> RubyResult<*mut c_void> {
    const ICLASS_SIZE: usize = CLASS_SIZE + 2 * core::mem::size_of::<*mut c_void>();
    let _lock = crate::gc::GcLock::new();
    // Startup creates iclasses before Class exists.
    let metaclass = unsafe { (*crate::global_env::global_env_data()).classes[3] };
    let iclass = create_class_cell(metaclass, ICLASS_SIZE, native_exception)?;
    let cell = iclass.to_bits() as *mut c_void;
    unsafe {
        (*class_data_mut(iclass)).iclass = true;
        crate::iclass_object::nat_rust_init_iclass(cell.cast::<u8>().wrapping_add(CLASS_SIZE).cast(), wrapped, includer);
    }
    crate::module_object::set_chain_super(cell, superclass);
    Ok(cell)
}

/// Finishes one of the classes startup wires by hand (Class, BasicObject):
/// its class, instance type, and name.
pub(crate) fn bootstrap_class(class: Value, metaclass: Value, object_type: c_int, name: &core::ffi::CStr) {
    unsafe {
        crate::object::set_class_pointer(class, metaclass);
        nat_rust_mark_class_initialized(class_data_mut(class), object_type);
    }
    crate::module_object::set_module_name(class.to_bits() as *mut c_void, name);
}

/// Makes `class` a subclass of `parent` named `name`, without the checks
/// `Class.new` does.
pub(crate) fn initialize_named_subclass(class: Value, parent: Value, name: &core::ffi::CStr, native_exception: *mut c_void) -> RubyResult<Value> {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    let mut payload = 0;
    let status = unsafe {
        nat_rust_initialize_subclass(
            class.to_bits() as *mut c_void, parent.to_bits() as *mut c_void, name.as_ptr().cast(), strlen(name.as_ptr()), 0, false,
            native_exception, &mut payload,
        )
    };
    read_value_outcome(status, payload)
}

/// Marks whether the class is a singleton class. NilClass, TrueClass, and
/// FalseClass are created as ordinary classes.
pub(crate) fn set_singleton_flag(class: Value, singleton: bool) {
    unsafe { (*class_data_mut(class)).singleton = singleton };
}
