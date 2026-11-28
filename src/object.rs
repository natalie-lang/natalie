use crate::{
    class_object::{allocation_metadata, create_singleton_cell, initialize_subclass},
    instance_variables::{nat_rust_ivar_table_copy, nat_rust_ivar_table_drop, nat_rust_trace_ivars, InstanceVariables},
    module_object::make_method_alias,
    nat_rust_run_block_with_args, nat_rust_visit_cell, read_outcome, read_value_outcome, write_value_outcome,
    Block, EvalScopeGuard, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;

// Shared with object.hpp while the C++ accessors still read this payload.
#[repr(C)]
pub(crate) struct ObjectData {
    klass: *mut c_void,
    object_type: c_int,
    singleton_class: *mut c_void,
    frozen: bool,
    ivars: *mut InstanceVariables,
}

const _: () = assert!(core::mem::size_of::<ObjectData>() == 40);
const _: () = assert!(core::mem::align_of::<ObjectData>() == 8);
const _: () = assert!(core::mem::offset_of!(ObjectData, klass) == 0);
const _: () = assert!(core::mem::offset_of!(ObjectData, object_type) == 8);
const _: () = assert!(core::mem::offset_of!(ObjectData, singleton_class) == 16);
const _: () = assert!(core::mem::offset_of!(ObjectData, frozen) == 24);
const _: () = assert!(core::mem::offset_of!(ObjectData, ivars) == 32);

const COLLECTED: c_int = 0;
// Object type discriminants checked in object.cpp.
pub(crate) const ARRAY: c_int = 1;
const BIGINT: c_int = 2;
pub(crate) const CLASS: c_int = 4;
pub(crate) const EXCEPTION: c_int = 12;
pub(crate) const ARITHMETIC_SEQUENCE: c_int = 10;
pub(crate) const FLOAT: c_int = 17;
pub(crate) const HASH: c_int = 18;
pub(crate) const MODULE: c_int = 24;
pub(crate) const OBJECT: c_int = 26;
pub(crate) const INTEGER: c_int = 19;
const NIL: c_int = 25;
const FALSE: c_int = 13;
pub(crate) const FILE: c_int = 15;
pub(crate) const IO: c_int = 20;
const TRUE: c_int = 39;
pub(crate) const RATIONAL: c_int = 30;
pub(crate) const PROC: c_int = 27;
pub(crate) const RANGE: c_int = 28;
pub(crate) const REGEXP: c_int = 31;
pub(crate) const THREAD: c_int = 34;
pub(crate) const STRING: c_int = 32;
pub(crate) const SYMBOL: c_int = 33;
pub(crate) const TIME: c_int = 38;
pub(crate) const COMPLEX: c_int = 5;
pub(crate) const ENCODING: c_int = 7;
const MATCH_DATA: c_int = 22;
const THREAD_BACKTRACE_LOCATION: c_int = 35;
pub(crate) const IO_BUFFER: c_int = 21;
const RANDOM: c_int = 29;
const BINDING: c_int = 3;
const DIR: c_int = 6;
const THREAD_GROUP: c_int = 36;
const THREAD_MUTEX: c_int = 37;
pub(crate) const METHOD: c_int = 23;
pub(crate) const UNBOUND_METHOD: c_int = 40;
pub(crate) const ENCODING_CONVERTER: c_int = 8;

impl ObjectData {
    fn new(klass: *mut c_void, object_type: c_int) -> Self {
        Self { klass, object_type, singleton_class: null_mut(), frozen: false, ivars: null_mut() }
    }
}

/// # Safety
///
/// The destination must be writable storage for the object payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_object_data(
    data: *mut ObjectData, klass: *mut c_void, object_type: c_int,
) {
    unsafe { data.write(ObjectData::new(klass, object_type)) };
}

/// # Safety
///
/// The source must be live, protected by the GC lock, and distinct from the
/// uninitialized destination.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_copy_object_data(data: *mut ObjectData, source: *const ObjectData) {
    let source = unsafe { &*source };
    let mut copy = ObjectData::new(source.klass, source.object_type);
    copy.ivars = unsafe { nat_rust_ivar_table_copy(source.ivars) };
    unsafe { data.write(copy) };
}

/// # Safety
///
/// Both payloads must be distinct, live, and protected by the GC lock.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_move_object_data(data: *mut ObjectData, source: *mut ObjectData) {
    let (data, source) = unsafe { (&mut *data, &mut *source) };
    unsafe { nat_rust_ivar_table_drop(data.ivars) };
    data.object_type = source.object_type;
    data.singleton_class = source.singleton_class;
    data.frozen = source.frozen;
    data.ivars = source.ivars;
    *source = ObjectData::new(source.klass, COLLECTED);
}

/// # Safety
///
/// The destination is live and the source is null or live. The caller holds
/// the GC lock. Both pointers may refer to the same object.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_copy_object_ivars(data: *mut ObjectData, source: *const ObjectData) {
    let source = unsafe { source.as_ref() }.map_or(null_mut(), |source| source.ivars);
    let copy = unsafe { nat_rust_ivar_table_copy(source) };
    let data = unsafe { &mut *data };
    unsafe { nat_rust_ivar_table_drop(data.ivars) };
    data.ivars = copy;
}

/// # Safety
///
/// The payload must be live and exclusively available to the destructor.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_dispose_object_data(data: *mut ObjectData) {
    let data = unsafe { &mut *data };
    data.object_type = COLLECTED;
    unsafe { nat_rust_ivar_table_drop(data.ivars) };
    data.ivars = null_mut();
}

/// # Safety
///
/// The object data and its singleton-class chain must be live and writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_freeze_object_data(mut data: *mut ObjectData) {
    loop {
        let current = unsafe { &mut *data };
        current.frozen = true;
        if current.singleton_class.is_null() {
            break;
        }
        data = object_data(current.singleton_class).cast_mut();
    }
}

/// # Safety
///
/// The data and visitor must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_object_data(
    data: *const ObjectData, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status = unsafe { nat_rust_visit_cell(visitor, data.klass, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status = unsafe { nat_rust_visit_cell(visitor, data.singleton_class, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_trace_ivars(data.ivars, visitor, native_exception, payload) }
}

extern "C" {
}

type ConstructCell = unsafe extern "C" fn(Value, *mut c_void, *mut u64) -> Status;
type CopyCell = unsafe extern "C" fn(*mut c_void, Value, *mut c_void, *mut u64) -> Status;

const ENUMERATOR: c_int = 9;
const FIBER: c_int = 14;
const FILE_STAT: c_int = 16;
const VOID_P: c_int = 41;

extern "C" {
    fn nat_rust_construct_array(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_complex(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_dir(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_converter(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_arithmetic_sequence(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_exception(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_file(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_file_stat(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_hash(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_io(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_io_buffer(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_match_data(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_proc(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_random(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_range(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_regexp(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_string(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_backtrace_location(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_thread_group(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_mutex(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_time(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_construct_void_p(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_complex_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_exception_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_float_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_match_data(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_proc_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_random_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_range_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_rational_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_regexp_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_time_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_copy_unbound_method(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

// How `allocate` builds an instance of each type, and whether the type
// needs `initialize` to be usable (so `allocate` alone is undefined).
fn allocator_for(object_type: c_int) -> Option<(ConstructCell, bool)> {
    let construct: ConstructCell = match object_type {
        ARRAY => nat_rust_construct_array,
        CLASS => crate::class_object::construct_class,
        COMPLEX => nat_rust_construct_complex,
        DIR => nat_rust_construct_dir,
        ENCODING_CONVERTER => nat_rust_construct_converter,
        ENUMERATOR | OBJECT => construct_object,
        ARITHMETIC_SEQUENCE => return Some((nat_rust_construct_arithmetic_sequence, true)),
        EXCEPTION => nat_rust_construct_exception,
        FIBER => crate::fiber_object::nat_rust_construct_fiber,
        FILE => nat_rust_construct_file,
        FILE_STAT => nat_rust_construct_file_stat,
        HASH => nat_rust_construct_hash,
        IO => nat_rust_construct_io,
        IO_BUFFER => nat_rust_construct_io_buffer,
        MATCH_DATA => nat_rust_construct_match_data,
        MODULE => crate::module_object::construct_module,
        PROC => return Some((nat_rust_construct_proc, true)),
        RANDOM => nat_rust_construct_random,
        RANGE => nat_rust_construct_range,
        REGEXP => nat_rust_construct_regexp,
        STRING => nat_rust_construct_string,
        THREAD => crate::thread_object::nat_rust_construct_thread,
        THREAD_BACKTRACE_LOCATION => nat_rust_construct_backtrace_location,
        THREAD_GROUP => nat_rust_construct_thread_group,
        THREAD_MUTEX => nat_rust_construct_mutex,
        TIME => nat_rust_construct_time,
        VOID_P => nat_rust_construct_void_p,
        _ => return None,
    };
    Some((construct, false))
}

// How dup and clone copy each type's payload.
fn copier_for(object_type: c_int) -> Option<CopyCell> {
    Some(match object_type {
        ARRAY => crate::array_storage::copy_array,
        CLASS => crate::class_object::copy_class,
        COMPLEX => nat_rust_copy_complex_object,
        EXCEPTION => nat_rust_copy_exception_object,
        FLOAT => nat_rust_copy_float_object,
        HASH => crate::hash_object::copy_hash,
        MATCH_DATA => nat_rust_copy_match_data,
        MODULE => crate::module_object::copy_module,
        OBJECT => copy_object,
        PROC => nat_rust_copy_proc_object,
        RANDOM => nat_rust_copy_random_object,
        RANGE => nat_rust_copy_range_object,
        RATIONAL => nat_rust_copy_rational_object,
        REGEXP => nat_rust_copy_regexp_object,
        STRING => crate::string_object::copy_string,
        TIME => nat_rust_copy_time_object,
        UNBOUND_METHOD => nat_rust_copy_unbound_method,
        _ => return None,
    })
}

// A plain object (or Enumerator) of `klass`'s instance type.
unsafe extern "C" fn construct_object(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let object_type = unsafe { (*crate::class_object::nat_rust_class_data(klass)).object_type };
    let outcome = allocate_object(klass.to_bits() as *mut c_void, object_type, OBJECT_HEADER_SIZE, native_exception).map(|cell| Value::from_bits(cell as u64));
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe extern "C" fn copy_object(_env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    let klass = unsafe { nat_rust_value_class(source) };
    let outcome = allocate_object(klass, unsafe { nat_rust_value_type(source) }, OBJECT_HEADER_SIZE, native_exception).map(|cell| {
        unsafe { nat_rust_copy_object_header(cell.cast(), source.to_bits() as *const c_void) };
        Value::from_bits(cell as u64)
    });
    unsafe { write_value_outcome(outcome, payload) }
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
    let slot = unsafe { crate::fiber_object::instance_eval_slot() };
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

enum AllocationError {
    Undefined,
    Singleton,
}

extern "C" {
    fn nat_rust_heap_allocate(size: usize) -> *mut u8;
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
        return unsafe { alias_unsupported(env, native_exception, payload) };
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

// Keep these tags in sync with src/value.cpp.
#[repr(u32)]
pub(crate) enum BuiltinClass {
    Integer,
    Nil,
    True,
    False,
    Complex,
    Rational,
    Binding,
    FileStat,
    BacktraceLocation,
    Range,
    Method,
    UnboundMethod,
    MatchData,
    Proc,
    ArithmeticSequence,
    Object,
    Float,
    Regexp,
    Io,
    Encoding,
    Symbol,
    Array,
    Hash,
    String,
}

// Every object's header follows the Cell fields; object.cpp checks the
// offset.
const OBJECT_DATA_OFFSET: usize = 8;

fn object_data(object: *const c_void) -> *const ObjectData {
    object.cast::<u8>().wrapping_add(OBJECT_DATA_OFFSET).cast()
}

fn heap_data(value: Value) -> *const ObjectData {
    let bits = value.to_bits();
    if bits != 0 && bits & 7 == 0 {
        object_data(bits as *const c_void)
    } else {
        core::ptr::null()
    }
}

fn value_type(value: Value, data: Option<&ObjectData>) -> c_int {
    if let Some(data) = data {
        return if data.object_type == BIGINT { INTEGER } else { data.object_type };
    }
    if value.as_fixnum().is_some() {
        INTEGER
    } else if value.is_nil() {
        NIL
    } else if value.is_true() {
        TRUE
    } else if value.is_boolean() {
        FALSE
    } else {
        COLLECTED
    }
}

/// # Safety
///
/// Heap values must refer to live objects.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_value_type(value: Value) -> c_int {
    value_type(value, unsafe { heap_data(value).as_ref() })
}

pub(crate) unsafe fn uses_immediate_dispatch(value: Value) -> bool {
    matches!(unsafe { nat_rust_value_type(value) }, INTEGER | NIL | TRUE | FALSE)
}

/// # Safety
///
/// Heap values must refer to live objects.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_value_is_frozen(value: Value) -> bool {
    let data = unsafe { heap_data(value).as_ref() };
    matches!(value_type(value, data), INTEGER | NIL | TRUE | FALSE | FLOAT)
        || data.is_some_and(|data| data.frozen)
}

/// # Safety
///
/// Heap values must refer to live objects.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_value_has_instance_variables(value: Value) -> bool {
    !matches!(unsafe { nat_rust_value_type(value) }, INTEGER | NIL | TRUE | FALSE | FLOAT | SYMBOL)
}

fn class_of(value: Value, data: Option<&ObjectData>) -> *mut c_void {
    let builtin = match value_type(value, data) {
        INTEGER => BuiltinClass::Integer,
        NIL => BuiltinClass::Nil,
        TRUE => BuiltinClass::True,
        FALSE => BuiltinClass::False,
        _ => return data.map_or(null_mut(), |data| data.klass),
    };
    unsafe { nat_rust_builtin_class(builtin) }
}

fn existing_singleton(value: Value, data: Option<&ObjectData>) -> *mut c_void {
    match value_type(value, data) {
        INTEGER | FLOAT | SYMBOL => null_mut(),
        NIL | TRUE | FALSE => class_of(value, data),
        _ => data.map_or(null_mut(), |data| data.singleton_class),
    }
}

/// # Safety
///
/// Heap values must refer to live objects.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_value_class(value: Value) -> *mut c_void {
    class_of(value, unsafe { heap_data(value).as_ref() })
}

/// # Safety
///
/// Heap values must refer to live objects.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_value_singleton_class(value: Value) -> *mut c_void {
    existing_singleton(value, unsafe { heap_data(value).as_ref() })
}

pub(crate) unsafe fn dispatch_class(value: Value) -> *mut c_void {
    let data = unsafe { heap_data(value).as_ref() };
    let singleton = existing_singleton(value, data);
    if singleton.is_null() { class_of(value, data) } else { singleton }
}

/// # Safety
///
/// Heap values must refer to live objects. The bridge locks the ancestor walk.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_value_is_a(value: Value, sought: Value) -> bool {
    let Some(target) = (unsafe { heap_data(sought).as_ref() }) else { return false };
    if !matches!(target.object_type, CLASS | MODULE) {
        return false;
    }
    let sought = sought.to_bits() as *mut c_void;
    let data = unsafe { heap_data(value).as_ref() };
    let class = class_of(value, data);
    if class == sought {
        return true;
    }
    let singleton = existing_singleton(value, data);
    if singleton == sought {
        return true;
    }
    let root = if singleton.is_null() { class } else { singleton };
    !root.is_null() && unsafe { crate::module_object::nat_rust_ancestors_include(root, sought) }
}

enum SingletonLookup {
    Unsupported,
    Existing(Value),
    Class,
    Object(Value),
}

unsafe fn lookup_singleton(value: Value) -> SingletonLookup {
    let data = unsafe { heap_data(value).as_ref() };
    if matches!(value_type(value, data), INTEGER | FLOAT | SYMBOL) {
        return SingletonLookup::Unsupported;
    }
    let existing = existing_singleton(value, data);
    if !existing.is_null() {
        return SingletonLookup::Existing(Value::from_bits(existing as u64));
    }
    if data.is_some_and(|data| data.object_type == CLASS) {
        return SingletonLookup::Class;
    }
    SingletonLookup::Object(Value::from_bits(class_of(value, data) as u64))
}

pub(crate) unsafe fn singleton_class(
    env: *mut c_void,
    receiver: Value,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut result = 0;
    let parent_hint = match unsafe { lookup_singleton(receiver) } {
        SingletonLookup::Unsupported => {
            let status = unsafe { singleton_unsupported(env, native_exception, &mut result) };
            return read_value_outcome(status, result);
        }
        SingletonLookup::Existing(existing) => return Ok(existing),
        SingletonLookup::Class => None,
        SingletonLookup::Object(candidate) => Some(candidate),
    };

    let name = singleton_name(env, receiver, native_exception)?;
    let parent = if let Some(parent) = parent_hint {
        parent
    } else {
        let superclass = crate::class_object::class_superclass(env, receiver, native_exception)?;
        unsafe { singleton_class(env, superclass, native_exception) }?
    };
    let singleton = unsafe { create_singleton_cell(parent, native_exception) }?;
    unsafe {
        nat_rust_freeze_singleton_if_needed(receiver, singleton);
        initialize_subclass(
            singleton.to_bits() as *mut c_void,
            parent.to_bits() as *mut c_void,
            name.data,
            name.length,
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

enum DefinitionError {
    ExpectedClass,
    ExpectedModule,
    SuperclassMismatch,
}

/// # Safety
///
/// The environment, Ruby values, and interned name must remain live across
/// callbacks. The native exception and payload slots must be writable.
// The constant `class`/`module` would reopen, with autoload.
unsafe fn lookup_type_definition(
    env: *mut c_void, namespace: Value, receiver: Value, name: *mut c_void, mode: c_int, native_exception: *mut c_void,
) -> RubyResult<Option<Value>> {
    let global = unsafe { &*crate::global_env::global_env_data() };
    let mode = match mode {
        1 => crate::constant::LookupMode::Qualified,
        2 => crate::constant::LookupMode::Own,
        _ => crate::constant::LookupMode::Lexical,
    };
    let mut present = false;
    let mut payload = 0;
    let status = unsafe {
        crate::constant::nat_rust_read_compiled_constant(
            env, namespace, receiver, crate::env::env_lexical_scope(env), name, mode, crate::constant::MissingConstant::Ignore, true,
            global.classes[9], global.classes[1], &mut present, native_exception, &mut payload,
        )
    };
    let value = read_value_outcome(status, payload)?;
    Ok(present.then_some(value))
}

// A new class or module `name`, assigned as a constant of `namespace`.
fn create_type_definition(
    env: *mut c_void, namespace: Value, name: *mut c_void, superclass: Value, is_module: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let global = unsafe { &*crate::global_env::global_env_data() };
    let (bytes, length) = match crate::symbol_object::name_part(Value::from_bits(name as u64)) {
        crate::errors::Part::Bytes(bytes, length) => (bytes, length),
        _ => (core::ptr::null(), 0),
    };
    let definition = if is_module {
        let module = crate::module_object::create_module(global.classes[8], MODULE, native_exception)?;
        crate::module_object::set_module_name_bytes(module.to_bits() as *mut c_void, bytes, length);
        module
    } else {
        let mut payload = 0;
        let class_class = Value::from_bits(global.classes[3] as u64);
        let status = unsafe { crate::class_object::nat_rust_validate_superclass(env, superclass, class_class, native_exception, &mut payload) };
        let parent = read_value_outcome(status, payload)?;
        let metaclass = unsafe { nat_rust_value_class(parent) };
        let class = crate::class_object::create_class(metaclass, native_exception)?;
        let parent_type = unsafe { (*crate::class_object::nat_rust_class_data(parent)).object_type };
        unsafe {
            crate::class_object::initialize_subclass(
                class.to_bits() as *mut c_void, parent.to_bits() as *mut c_void, bytes, length, 0, Some(parent_type), native_exception,
            )
        }?
    };
    let owner = if namespace.to_bits() == global.main_obj as u64 {
        Value::from_bits(global.classes[9] as u64)
    } else if crate::module_object::is_module(namespace) {
        namespace
    } else {
        return crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Inspect(namespace), crate::errors::Part::Text(b" is not a class/module")], native_exception);
    };
    let mut payload = 0;
    let status = unsafe { crate::constant::nat_rust_assign_constant_locked(env, owner, name, definition, native_exception, &mut payload) };
    read_outcome(status, payload)?;
    Ok(definition)
}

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
        let Some(value) = (unsafe { lookup_type_definition(env, namespace, receiver, name, mode, native_exception) })? else {
            return create_type_definition(env, namespace, name, superclass, is_module, native_exception);
        };

        let kind = unsafe { nat_rust_type_definition_kind(value) };
        let error = if is_module && kind != DefinitionKind::Module {
            DefinitionError::ExpectedModule
        } else if !is_module && kind != DefinitionKind::Class {
            DefinitionError::ExpectedClass
        } else if !is_module && explicit_superclass {
            if crate::class_object::class_superclass(env, value, native_exception)?.to_bits() == superclass.to_bits() {
                return Ok(value);
            }
            DefinitionError::SuperclassMismatch
        } else {
            return Ok(value);
        };
        let status = unsafe {
            type_definition_error(env, name, value, error, native_exception, &mut result)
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
    let (object_type, singleton) = unsafe { allocation_metadata(klass) };
    let allocator = c_int::try_from(object_type).ok().and_then(allocator_for);
    let mut result = 0;
    let error = if matches!(mode, AllocationMode::Allocate) && allocator.is_some_and(|(_, requires_initialize)| requires_initialize) {
        AllocationError::Undefined
    } else if singleton {
        AllocationError::Singleton
    } else if let Some((construct, _)) = allocator {
        let status = unsafe { construct(klass, native_exception, &mut result) };
        return read_value_outcome(status, result);
    } else {
        AllocationError::Undefined
    };
    let status = unsafe { allocation_error(env, klass, error, native_exception, &mut result) };
    read_value_outcome(status, result)
}

/// A copy of a heap object without calling initialize_copy, as Hash#to_h
/// needs before changing the copy's class.
pub(crate) fn copy_cell(env: *mut c_void, source: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let object_type = unsafe { (*heap_data(source)).object_type };
    unsafe { copy_object_cell(env, source, object_type, native_exception) }
}

pub(crate) fn set_class(value: Value, klass: Value) {
    unsafe { (*heap_data(value).cast_mut()).klass = klass.to_bits() as *mut c_void };
}

fn copy_source_data(source: Value) -> *const ObjectData {
    let data = heap_data(source);
    if unsafe { data.as_ref() }.is_some_and(|data| data.object_type == BIGINT) {
        core::ptr::null()
    } else {
        data
    }
}

unsafe fn copy_object_cell(
    env: *mut c_void, source: Value, object_type: c_int, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if object_type == SYMBOL {
        return Ok(source);
    }
    let copier = copier_for(object_type);
    let mut detail = 0;
    let status = if let Some(copier) = copier {
        unsafe { copier(env, source, native_exception, &mut detail) }
    } else {
        unsafe { unsupported_copy(env, source, native_exception, &mut detail) }
    };
    read_value_outcome(status, detail)
}

unsafe fn copy_singleton_classes(
    env: *mut c_void, mut source: *const ObjectData, mut copy: Value, native_exception: *mut c_void,
) -> RubyResult<()> {
    loop {
        let singleton = unsafe { (*source).singleton_class };
        if singleton.is_null() {
            return Ok(());
        }
        let original = Value::from_bits(singleton as u64);
        let singleton_copy = unsafe { copy_object_cell(env, original, CLASS, native_exception) }?;
        unsafe { attach_cloned_singleton(copy, singleton_copy) };
        source = copy_source_data(original);
        copy = singleton_copy;
    }
}

unsafe fn duplicate_object_cell(
    env: *mut c_void, source: Value, data: *const ObjectData, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let object_type = unsafe { (*data).object_type };
    let copy = unsafe { copy_object_cell(env, source, object_type, native_exception) }?;
    if object_type == CLASS {
        unsafe { copy_singleton_classes(env, data, copy, native_exception) }?;
    }
    Ok(copy)
}

/// # Safety
///
/// The environment and source must remain live through copying. Both outcome
/// slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_duplicate_object_cell(
    env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = unsafe { duplicate_value(env, source, native_exception) };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, source and native exception slot must remain live through copying.
pub(crate) unsafe fn duplicate_value(env: *mut c_void, source: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let data = copy_source_data(source);
    if data.is_null() {
        Ok(source)
    } else {
        unsafe { duplicate_object_cell(env, source, data, native_exception) }
    }
}

/// # Safety
///
/// The environment and source must remain live through the private copy
/// hook. The caller supplies writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_object_dup(
    env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let data = copy_source_data(source);
        let Some(info) = (unsafe { data.as_ref() }) else { return Ok(source) };
        let mut detail = 0;
        let copy = if matches!(info.object_type, ARRAY | HASH | STRING) {
            let klass = Value::from_bits(info.klass as u64);
            unsafe { allocate_instance(env, klass, AllocationMode::Allocate, native_exception) }?
        } else {
            unsafe { duplicate_object_cell(env, source, data, native_exception) }?
        };
        let status = unsafe { nat_rust_copy_instance_variables(source, copy, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        if info.object_type == STRING {
            crate::string_object::copy_associated(source, copy);
        }
        let status = unsafe { nat_rust_invoke_initialize_dup(env, source, copy, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        Ok(copy)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn clone_object(
    env: *mut c_void, source: Value, freeze: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    if !freeze.is_nil() && !freeze.is_boolean() {
        let status = unsafe {
            clone_argument_error(env, freeze, false, native_exception, &mut detail)
        };
        return read_value_outcome(status, detail);
    }

    let data = copy_source_data(source);
    if data.is_null() || matches!(unsafe { (*data).object_type }, FLOAT | SYMBOL) {
        if freeze.is_nil() || freeze.is_true() {
            return Ok(source);
        }
        let status = unsafe {
            clone_argument_error(env, source, true, native_exception, &mut detail)
        };
        return read_value_outcome(status, detail);
    }

    let copy = unsafe { copy_object_cell(env, source, (*data).object_type, native_exception) }?;
    unsafe { copy_singleton_classes(env, data, copy, native_exception) }?;

    invoke_initialize_clone(env, source, copy, freeze, native_exception)?;
    if freeze.is_true() || (freeze.is_nil() && unsafe { (*data).frozen }) {
        unsafe { nat_rust_freeze_value(copy) };
    } else if unsafe { (*data).object_type == STRING } {
        unsafe { copy_chilled_string_state(source, copy) };
    }
    Ok(copy)
}

/// # Safety
///
/// The environment and values must remain live through the private copy
/// hook. The caller supplies writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_object_clone(
    env: *mut c_void, source: Value, freeze: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = unsafe { clone_object(env, source, freeze, native_exception) };
    unsafe { write_value_outcome(outcome, payload) }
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
        let frame = unsafe { crate::args::Args::copy_window(args, None, native_exception) }?;
        crate::send_frame_with_block(env, object, c"initialize", &frame, block, native_exception)?;
        Ok(object)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

crate::rust_method::rust_method!(nat_rust_object_nil_p, |_, object, _, _, _, _| Ok(Value::from_bool(object.is_nil())));
crate::rust_method::rust_method!(nat_rust_object_itself, |_, object, _, _, _, _| Ok(object));
crate::rust_method::rust_method!(nat_rust_class_new_instance, |env, class, args, _, block, ne| {
    let mut detail = 0;
    let status = unsafe { nat_rust_object_new(env, class, args.frame().cast_mut(), block, ne, &mut detail) };
    crate::read_value_outcome(status, detail)
});

pub(crate) fn real_class(value: Value) -> Value {
    Value::from_bits(class_of(value, unsafe { heap_data(value).as_ref() }) as u64)
}

pub(crate) fn singleton_or_class(value: Value) -> Value {
    let data = unsafe { heap_data(value).as_ref() };
    let singleton = existing_singleton(value, data);
    Value::from_bits(if singleton.is_null() { class_of(value, data) } else { singleton } as u64)
}

extern "C" {
}

fn argument_count_error(env: *mut c_void, given: usize, expected: &core::ffi::CStr, ne: *mut c_void) -> RubyResult<Value> {
    let message = crate::format_start(c"wrong number of arguments (given ", ne)?;
    let count = crate::send_with_arguments(env, Value::from_fixnum(given as i64), c"to_s", &[], ne)?;
    crate::send_with_arguments(env, message, c"<<", &[count], ne)?;
    crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c", expected ", ne)?], ne)?;
    crate::send_with_arguments(env, message, c"<<", &[crate::format_start(expected, ne)?], ne)?;
    crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c")", ne)?], ne)?;
    let class = crate::top_level_constant(env, c"ArgumentError", ne)?;
    let exception = crate::send_with_arguments(env, class, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
}

fn outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

crate::rust_method::rust_method!(nat_rust_basic_object_instance_eval, |env, object, args, _, block, ne| {
    if block.is_null() {
        if args.len() >= 1 && args.len() <= 3 {
            return crate::integer_methods::integer_error(env, c"ArgumentError", c"Natalie only supports instance_eval with a block", ne);
        }
        return argument_count_error(env, args.len(), c"1..3", ne);
    }
    if args.len() != 0 {
        return argument_count_error(env, args.len(), c"0", ne);
    }
    let original = unsafe { nat_rust_block_self(block) };
    outcome(|p| unsafe { nat_rust_instance_evaluate(env, object, original, core::ptr::null_mut(), block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_basic_object_instance_exec, |env, object, args, _, block, ne| {
    if block.is_null() {
        return crate::integer_methods::integer_error(env, c"LocalJumpError", c"no block given", ne);
    }
    let original = unsafe { nat_rust_block_self(block) };
    outcome(|p| unsafe { nat_rust_instance_evaluate(env, object, original, args.frame().cast_mut(), block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_kernel_singleton_class, |env, object, _, _, _, ne| {
    outcome(|p| unsafe { nat_rust_singleton_class(env, object, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_kernel_clone, |env, object, _, keywords, _, ne| {
    let freeze = keywords.get(0).unwrap_or(Value::NIL);
    outcome(|p| unsafe { nat_rust_object_clone(env, object, freeze, ne, p) })
});

pub(crate) fn existing_singleton_class(value: Value) -> Option<Value> {
    let data = unsafe { heap_data(value).as_ref() };
    if matches!(value_type(value, data), NIL | TRUE | FALSE) {
        return None;
    }
    let singleton = existing_singleton(value, data);
    if singleton.is_null() { None } else { Some(Value::from_bits(singleton as u64)) }
}

unsafe fn allocation_error(env: *mut c_void, klass: Value, error: AllocationError, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = match error {
        AllocationError::Singleton => raise(env, c"TypeError", &[Part::Text(b"can't create instance of singleton class")], native_exception),
        AllocationError::Undefined => raise(env, c"TypeError", &[Part::Text(b"allocator undefined for "), Part::Display(klass)], native_exception),
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn singleton_unsupported(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"can't define singleton")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn type_definition_error(env: *mut c_void, name: *mut c_void, value: Value, error: DefinitionError, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = {
        let name = Value::from_bits(name as u64);
        match error {
            DefinitionError::ExpectedClass => raise(env, c"TypeError", &[Part::Display(name), Part::Text(b" is not a class")], native_exception),
            DefinitionError::ExpectedModule => raise(env, c"TypeError", &[Part::Display(name), Part::Text(b" is not a module")], native_exception),
            DefinitionError::SuperclassMismatch => {
                raise(env, c"TypeError", &[Part::Text(b"superclass mismatch for class "), Part::Display(value)], native_exception)
            }
        }
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn alias_unsupported(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"no klass to make alias")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn unsupported_copy(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"can't copy "), Part::ClassOf(source)], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn clone_argument_error(env: *mut c_void, value: Value, unfreeze: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = if unfreeze {
        raise(env, c"ArgumentError", &[Part::Text(b"can't unfreeze "), Part::ClassOf(value)], native_exception)
    } else {
        raise(env, c"ArgumentError", &[Part::Text(b"unexpected value for freeze: "), Part::ClassOf(value)], native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

macro_rules! type_predicates {
    ($($name:ident => $($kind:ident)|+;)*) => {
        $(
            /// # Safety
            ///
            /// Heap values must refer to live objects.
            pub(crate) unsafe fn $name(value: Value) -> bool {
                matches!(unsafe { nat_rust_value_type(value) }, $($kind)|+)
            }
        )*
    };
}

type_predicates! {
    is_array => ARRAY;
    is_backtrace_location => THREAD_BACKTRACE_LOCATION;
    is_complex => COMPLEX;
    is_encoding => ENCODING;
    is_integer => INTEGER;
    is_io => IO | FILE;
    is_match_data => MATCH_DATA;
    is_regexp => REGEXP;
    is_string => STRING;
    is_symbol => SYMBOL;
    is_thread => THREAD;
}

/// Allocates a heap object of `size` bytes whose header has the given class
/// and type, for object families Rust lays out itself. The rest of the cell
/// is zeroed; the caller writes its payload before any Ruby code runs.
pub(crate) fn allocate_object(klass: *mut c_void, object_type: c_int, size: usize, native_exception: *mut c_void) -> RubyResult<*mut u8> {
    let _lock = crate::gc::GcLock::new();
    let cell = unsafe { nat_rust_heap_allocate(size) };
    if cell.is_null() {
        return crate::errors::raise(core::ptr::null_mut(), c"NoMemoryError", &[crate::errors::Part::Text(b"failed to allocate memory")], native_exception);
    }
    unsafe { nat_rust_init_object_data(object_data(cell.cast()).cast_mut(), klass, object_type) };
    Ok(cell)
}

/// The header of a heap object.
pub(crate) fn object_header(object: *const c_void) -> *mut ObjectData {
    object_data(object).cast_mut()
}

/// Allocates an object of `size` bytes whose payload after the header is
/// zeroed, for families that C++ still initializes (modules and classes).
///
/// # Safety
///
/// `klass` must be null or a live class, and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_allocate_zeroed_object(
    klass: Value, kind: c_int, size: usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    extern "C" {
        fn memset(destination: *mut c_void, value: c_int, len: usize) -> *mut c_void;
    }
    let outcome = allocate_object(klass.to_bits() as *mut c_void, kind, size, native_exception).map(|cell| {
        unsafe { memset(cell.cast::<u8>().wrapping_add(OBJECT_HEADER_SIZE).cast(), 0, size.wrapping_sub(OBJECT_HEADER_SIZE)) };
        Value::from_bits(cell as u64)
    });
    unsafe { crate::write_value_outcome(outcome, payload) }
}

const OBJECT_HEADER_SIZE: usize = 48;

/// Copies the object header (class, ivars, and frozen state) of `source`
/// into a freshly allocated `destination`, for copies made in C++.
///
/// # Safety
///
/// Both objects must be live, and `destination` new.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_copy_object_header(destination: *mut c_void, source: *const c_void) {
    unsafe { nat_rust_copy_object_data(object_header(destination), object_header(source)) };
}

/// Gives `object` the class of `source`, as IO#reopen does.
///
/// # Safety
///
/// Both objects must be live.
pub(crate) unsafe fn adopt_class(object: Value, source: Value) {
    unsafe { (*object_header(object.to_bits() as *const c_void)).klass = (*object_header(source.to_bits() as *const c_void)).klass };
}

// Objects whose layout Rust owns: an object header followed by a payload.
// cell_dispatch.cpp traces and destroys the header and calls these for the
// payload of the types it lists in has_rust_payload().

/// # Safety
///
/// `object` must be a live object of a type with a Rust payload, and the
/// visitor and outcome slots valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_trace_object_payload(
    object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let value = Value::from_bits(object as u64);
    match unsafe { nat_rust_value_type(value) } {
        COMPLEX => unsafe { crate::complex_object::trace_payload(object, visitor, native_exception, payload) },
        RATIONAL => unsafe { crate::rational_object::trace_payload(object, visitor, native_exception, payload) },
        IO_BUFFER => unsafe { crate::io_buffer_object::trace_payload(object, visitor, native_exception, payload) },
        ENCODING_CONVERTER => unsafe { crate::encoding::converter::trace_payload(object, visitor, native_exception, payload) },
        TIME => unsafe { crate::time_object::trace_payload(object, visitor, native_exception, payload) },
        DIR => unsafe { crate::dir_object::trace_payload(object, visitor, native_exception, payload) },
        THREAD_GROUP => unsafe { crate::thread_group_object::trace_payload(object, visitor, native_exception, payload) },
        THREAD_MUTEX => unsafe { crate::thread_object::trace_mutex_payload(object, visitor, native_exception, payload) },
        THREAD_BACKTRACE_LOCATION => unsafe { crate::backtrace_location::trace_payload(object, visitor, native_exception, payload) },
        RANGE => unsafe { crate::range_object::trace_payload(object, visitor, native_exception, payload) },
        METHOD | UNBOUND_METHOD => unsafe { crate::method_object::trace_payload(object, visitor, native_exception, payload) },
        MATCH_DATA => unsafe { crate::match_data_object::trace_payload(object, visitor, native_exception, payload) },
        PROC => unsafe { crate::proc_object::trace_payload(object, visitor, native_exception, payload) },
        REGEXP => unsafe { crate::regexp_object::trace_payload(object, visitor, native_exception, payload) },
        IO | FILE => unsafe { crate::io_object::trace_payload(object, visitor, native_exception, payload) },
        EXCEPTION => unsafe { crate::exception_object::trace_payload(object, visitor, native_exception, payload) },
        SYMBOL => unsafe { crate::symbol_object::trace_payload(object, visitor, native_exception, payload) },
        HASH => unsafe { crate::hash_object::trace_payload(object, visitor, native_exception, payload) },
        ARRAY => unsafe { crate::array_storage::trace_payload(object, visitor, native_exception, payload) },
        STRING => unsafe { crate::string_object::trace_payload(object, visitor, native_exception, payload) },
        ARITHMETIC_SEQUENCE => unsafe { crate::arithmetic_sequence_object::trace_payload(object, visitor, native_exception, payload) },
        BINDING => unsafe { crate::env::trace_binding_payload(object, visitor, native_exception, payload) },
        _ => Status::Ok,
    }
}

/// # Safety
///
/// `object` must be an object being destroyed by the collector.
#[no_mangle]
unsafe extern "C" fn nat_rust_drop_object_payload(object: *mut c_void) {
    match unsafe { nat_rust_value_type(Value::from_bits(object as u64)) } {
        IO_BUFFER => unsafe { crate::io_buffer_object::drop_payload(object) },
        RANDOM => unsafe { crate::random_object::drop_payload(object) },
        TIME => unsafe { crate::time_object::drop_payload(object) },
        DIR => unsafe { crate::dir_object::drop_payload(object) },
        MATCH_DATA => unsafe { crate::match_data_object::drop_payload(object) },
        REGEXP => unsafe { crate::regexp_object::drop_payload(object) },
        IO | FILE => unsafe { crate::io_object::drop_payload(object) },
        HASH => unsafe { crate::hash_object::drop_payload(object) },
        ARRAY => unsafe { crate::array_storage::drop_payload(object) },
        STRING => unsafe { crate::string_object::drop_payload(object) },
        BIGINT => unsafe { crate::bignum::drop_payload(object) },
        crate::void_p_object::VOID_P => unsafe { crate::void_p_object::drop_payload(object) },
        _ => {}
    }
}

unsafe fn nat_rust_type_definition_kind(value: Value) -> DefinitionKind {
    match unsafe { nat_rust_value_type(value) } {
        CLASS => DefinitionKind::Class,
        MODULE => DefinitionKind::Module,
        _ => DefinitionKind::Other,
    }
}

unsafe fn nat_rust_invoke_initialize_dup(env: *mut c_void, source: Value, copy: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::send_with_arguments(env, copy, c"initialize_dup", &[source], native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

/// A frozen object's singleton class is frozen too.
///
/// # Safety
///
/// Both values must be live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_freeze_singleton_if_needed(receiver: Value, singleton: Value) {
    if unsafe { nat_rust_value_is_frozen(receiver) } {
        unsafe { nat_rust_freeze_value(singleton) };
    }
}

// A block's self; BlockReferences comes first in the block's payload.
unsafe fn nat_rust_block_self(block: *mut c_void) -> Value {
    unsafe { crate::block::nat_rust_block_receiver(block.cast::<u8>().add(8).cast()) }
}

/// Freezes a heap object.
///
/// # Safety
///
/// `value` must be a live heap object.
pub(crate) unsafe fn nat_rust_freeze_value(value: Value) {
    unsafe { nat_rust_freeze_object_data(object_data(value.to_bits() as *const c_void).cast_mut()) };
}

unsafe fn attach_cloned_singleton(copy: Value, singleton: Value) {
    unsafe { set_singleton_class(copy, singleton) };
}

unsafe fn copy_chilled_string_state(source: Value, copy: Value) {
    crate::string_object::copy_chilled(source, copy);
}

pub(crate) unsafe fn set_singleton_class(object: Value, singleton: Value) {
    unsafe {
        crate::class_object::attach_singleton(singleton, object);
        (*object_data(object.to_bits() as *const c_void).cast_mut()).singleton_class = singleton.to_bits() as *mut c_void;
    }
}

unsafe fn nat_rust_copy_instance_variables(source: Value, copy: Value, _native_exception: *mut c_void, _payload: *mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    unsafe { nat_rust_copy_object_ivars(object_data(copy.to_bits() as *const c_void).cast_mut(), heap_data(source)) };
    Status::Ok
}

unsafe fn nat_rust_install_singleton(env: *mut c_void, receiver: Value, singleton: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe {
        set_singleton_class(receiver, singleton);
        nat_rust_freeze_singleton_if_needed(receiver, singleton);
    }
    let chilled = unsafe { is_string(receiver) && crate::string_object::string_is_chilled(receiver.to_bits() as *const c_void) };
    let outcome = if chilled { crate::warn_chilled(env, receiver, native_exception).map(|()| singleton) } else { Ok(singleton) };
    unsafe { write_value_outcome(outcome, payload) }
}

/// The class whose constants a value's `::` lookups search.
pub(crate) fn constant_namespace_class(value: Value) -> *mut c_void {
    real_class(value).to_bits() as *mut c_void
}

// "#<Class:X>" for a new singleton class of `receiver`, or empty (no name)
// when the receiver has no inspect method.
fn singleton_name(env: *mut c_void, receiver: Value, native_exception: *mut c_void) -> RubyResult<crate::byte_buffer::Bytes> {
    let mut name = crate::byte_buffer::Bytes::new();
    let object_type = unsafe { nat_rust_value_type(receiver) };
    let inspected = if object_type == MODULE || object_type == CLASS {
        crate::module_object::module_name(receiver.to_bits() as *mut c_void, true, native_exception)?.unwrap_or(Value::NIL)
    } else if crate::responds_to(env, receiver, c"inspect", native_exception)? {
        crate::send_with_arguments(env, receiver, c"inspect", &[], native_exception)?
    } else {
        return Ok(name);
    };
    name.extend(b"#<Class:");
    if unsafe { is_string(inspected) } {
        let string = inspected.to_bits() as *mut c_void;
        let (bytes, length) = unsafe { (crate::string_object::string_bytes_address(string), crate::string_object::string_length_at(string)) };
        let mut index = 0;
        while index < length {
            name.push(unsafe { bytes.wrapping_add(index).read() });
            index = index.wrapping_add(1);
        }
    }
    name.push(b'>');
    Ok(name)
}

// copy.initialize_clone(source), passing freeze: when clone was given one.
fn invoke_initialize_clone(env: *mut c_void, source: Value, copy: Value, freeze: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if freeze.is_nil() {
        return crate::send_with_arguments(env, copy, c"initialize_clone", &[source], native_exception);
    }
    let keywords = crate::hash_object::create_hash(native_exception)?;
    let key = crate::value::intern_method_name(c"freeze", native_exception)?;
    crate::hash_object::store_entry(env, keywords, key, freeze, native_exception)?;
    let arguments = [source, keywords];
    let source_args = crate::args::ArgsSource::tagged(&arguments);
    let frame = unsafe { crate::args::Args::push(&source_args, arguments.len(), true, native_exception) }?;
    crate::send_frame(env, copy, c"initialize_clone", &frame, native_exception)
}

/// Traces an object cell, or returns None for the types C++ still traces
/// (fibers and threads, which scan their stacks, and native data objects,
/// which can carry a C++ visit callback).
///
/// # Safety
///
/// `object` must be a live object cell and the outcome slots writable.
pub(crate) unsafe fn trace_object_cell(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let object_type = unsafe { nat_rust_value_type(Value::from_bits(object as u64)) };
    if object_type == COLLECTED {
        return Status::Ok;
    }
    let outcome = (|| {
        let mut detail = 0;
        read_outcome(unsafe { nat_rust_trace_object_data(object_data(object), visitor, native_exception, &mut detail) }, detail)?;
        if object_type == MODULE || object_type == CLASS {
            read_outcome(unsafe { crate::module_object::trace_module_cell(object.cast_mut(), visitor, native_exception, &mut detail) }, detail)?;
        }
        if object_type == FIBER {
            read_outcome(unsafe { crate::fiber_object::trace_fiber(object.cast_mut(), visitor, native_exception, &mut detail) }, detail)?;
        }
        if object_type == THREAD {
            read_outcome(unsafe { crate::thread_object::trace_thread(Value::from_bits(object as u64), visitor, native_exception, &mut detail) }, detail)?;
        }
        read_outcome(unsafe { nat_rust_trace_object_payload(object, visitor, native_exception, &mut detail) }, detail)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

/// Releases an object cell, or returns false for fibers and threads, whose
/// C++ destructors release native resources.
///
/// # Safety
///
/// `object` must be an object cell being destroyed.
pub(crate) unsafe fn drop_object_cell(object: *mut c_void) {
    let object_type = unsafe { nat_rust_value_type(Value::from_bits(object as u64)) };
    if object_type == COLLECTED {
        return;
    }
    unsafe {
        if object_type == FIBER {
            crate::fiber_object::drop_fiber(object);
        }
        if object_type == THREAD {
            crate::thread_object::drop_thread(Value::from_bits(object as u64));
        }
        nat_rust_drop_object_payload(object);
        if object_type == MODULE || object_type == CLASS {
            crate::module_object::drop_module_cell(object);
        }
        nat_rust_dispose_object_data(object_data(object).cast_mut());
    }
}

/// The C++-era class name of an object type, for heap dumps.
pub(crate) fn type_name(object_type: c_int) -> &'static core::ffi::CStr {
    match object_type {
        ARRAY => c"ArrayObject",
        CLASS => c"ClassObject",
        COMPLEX => c"ComplexObject",
        ENCODING => c"Encoding",
        EXCEPTION => c"ExceptionObject",
        FLOAT => c"Float",
        HASH => c"HashObject",
        INTEGER => c"IntegerObject",
        IO | FILE => c"IoObject",
        MATCH_DATA => c"MatchDataObject",
        METHOD => c"MethodObject",
        MODULE => c"ModuleObject",
        PROC => c"Proc",
        RANGE => c"RangeObject",
        RATIONAL => c"RationalObject",
        REGEXP => c"RegexpObject",
        THREAD => c"ThreadObject",
        TIME => c"TimeObject",
        UNBOUND_METHOD => c"UnboundMethodObject",
        COLLECTED => c"Cell",
        _ => c"Object",
    }
}

/// A core class, read from the global environment or Object's constants.
///
/// # Safety
///
/// The global environment must be set up.
pub(crate) unsafe fn nat_rust_builtin_class(builtin: BuiltinClass) -> *mut c_void {
    use crate::constant::own_constant_value as constant;
    let _lock = crate::gc::GcLock::new();
    let classes = unsafe { &(*crate::global_env::global_env_data()).classes };
    let object = classes[9];
    unsafe {
        match builtin {
            BuiltinClass::Array => classes[0],
            BuiltinClass::Binding => classes[2],
            BuiltinClass::Float => classes[5],
            BuiltinClass::Hash => classes[6],
            BuiltinClass::Integer => classes[7],
            BuiltinClass::Object => object,
            BuiltinClass::Regexp => classes[12],
            BuiltinClass::String => classes[13],
            BuiltinClass::Symbol => classes[14],
            BuiltinClass::Nil => constant(object, c"NilClass"),
            BuiltinClass::True => constant(object, c"TrueClass"),
            BuiltinClass::False => constant(object, c"FalseClass"),
            BuiltinClass::Complex => constant(object, c"Complex"),
            BuiltinClass::Rational => constant(object, c"Rational"),
            BuiltinClass::Encoding => constant(object, c"Encoding"),
            BuiltinClass::Io => constant(object, c"IO"),
            BuiltinClass::Proc => constant(object, c"Proc"),
            BuiltinClass::MatchData => constant(object, c"MatchData"),
            BuiltinClass::Method => constant(object, c"Method"),
            BuiltinClass::UnboundMethod => constant(object, c"UnboundMethod"),
            BuiltinClass::Range => constant(object, c"Range"),
            BuiltinClass::FileStat => constant(constant(object, c"File"), c"Stat"),
            BuiltinClass::ArithmeticSequence => constant(constant(object, c"Enumerator"), c"ArithmeticSequence"),
            BuiltinClass::BacktraceLocation => constant(constant(constant(object, c"Thread"), c"Backtrace"), c"Location"),
        }
    }
}

/// The instance variable table slot of a heap object.
///
/// # Safety
///
/// `object` must be a live heap object.
pub(crate) unsafe fn ivars_slot(object: *mut c_void) -> *mut *mut InstanceVariables {
    unsafe { core::ptr::addr_of_mut!((*object_data(object).cast_mut()).ivars) }
}

/// Sets an object's class pointer, for the classes startup wires by hand.
pub(crate) unsafe fn set_class_pointer(object: Value, class: Value) {
    unsafe { (*object_header(object.to_bits() as *const c_void)).klass = class.to_bits() as *mut c_void };
}

/// A new instance of `class` with no payload, like `Object.new` before
/// `initialize`.
pub(crate) fn allocate_plain_object(class: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    allocate_object(class.to_bits() as *mut c_void, OBJECT, OBJECT_HEADER_SIZE, native_exception).map(|cell| Value::from_bits(cell as u64))
}
