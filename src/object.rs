use crate::{
    class_object::{allocation_metadata, create_singleton_cell, initialize_subclass},
    instance_variables::{copy_ivar_storage, nat_rust_ivar_table_drop, trace_ivar_storage, InstanceVariables, EMBEDDED_IVARS},
    module_object::make_method_alias,
    nat_rust_run_block_with_args, nat_rust_visit_cell, read_outcome, read_value_outcome, write_value_outcome, EvalScopeGuard, RubyResult,
    Status, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;
use core::ptr::NonNull;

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

#[repr(C)]
pub(crate) struct RObject {
    cell: crate::gc::CellHeader,
    data: ObjectData,
}

const _: () = assert!(core::mem::size_of::<RObject>() == 48);
const _: () = assert!(core::mem::offset_of!(RObject, data) == 8);

/// # Safety
///
/// Implementors must be object-cell layouts with `RObject` at their start,
/// and `TYPE` must be their actual object type tag.
pub(crate) unsafe trait ObjectType {
    const TYPE: c_int;
}

/// A typed pointer to the start of a live object cell.
///
/// Handles come from `Value`s, so they rely on the same invariant: a heap
/// value refers to a live object cell. A handle on the stack keeps its object
/// alive, because the collector scans stacks conservatively. A handle stored
/// in memory the collector doesn't trace is not a root.
pub(crate) struct Gc<T>(NonNull<T>);

impl<T> Gc<T> {
    pub(crate) fn value(&self) -> Value {
        Value::from_bits(self.0.as_ptr() as u64)
    }

    pub(crate) fn as_ptr(&self) -> *mut T {
        self.0.as_ptr()
    }
}

impl<T> Copy for Gc<T> {}

impl<T> Clone for Gc<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl From<Gc<crate::class_object::ClassObject>> for Gc<crate::module_object::ModuleObject> {
    fn from(class: Gc<crate::class_object::ClassObject>) -> Self {
        Self(class.0.cast())
    }
}

impl<T: ObjectType> Gc<T> {
    /// A new object of class `klass`. Its payload is zeroed; the caller
    /// initializes it before any Ruby code runs.
    pub(crate) fn allocate_cell(klass: *mut c_void) -> RubyResult<Self> {
        let cell = allocate_object(klass, T::TYPE, core::mem::size_of::<T>())?;
        // `allocate_object` raises instead of returning null.
        let Some(cell) = NonNull::new(cell.cast()) else { crate::abort() };
        Ok(Self(cell))
    }

    /// The value as a `T` when its type tag is one of `types`, for layouts
    /// that other types extend (a Class is a Module).
    pub(crate) fn from_value_of_types(value: Value, types: &[c_int]) -> Option<Self> {
        if !has_object_type(value, types) {
            return None;
        }
        Gc::<RObject>::from_object_value(value).map(|object| Self(object.0.cast()))
    }

    /// The value as a `T`, if it is one.
    pub(crate) fn from_value(value: Value) -> Option<Self> {
        let object = Gc::<RObject>::from_object_value(value)?;
        if object.raw_object_type() != T::TYPE {
            return None;
        }
        Some(Self(object.0.cast()))
    }
}

/// Whether a value is an object whose type tag is one of `types`.
pub(crate) fn has_object_type(value: Value, types: &[c_int]) -> bool {
    let Some(object) = Gc::<RObject>::from_object_value(value) else { return false };
    let object_type = object.raw_object_type();
    let mut index = 0;
    while let Some(&candidate) = types.get(index) {
        if candidate == object_type {
            return true;
        }
        index = index.wrapping_add(1);
    }
    false
}

impl Gc<RObject> {
    /// The value as an object, if it is a heap value.
    pub(crate) fn from_object_value(value: Value) -> Option<Self> {
        let bits = value.to_bits();
        if bits == 0 || bits & 7 != 0 {
            return None;
        }
        NonNull::new(bits as *mut RObject).map(Self)
    }

    fn data(&self) -> *mut ObjectData {
        unsafe { core::ptr::addr_of_mut!((*self.as_ptr()).data) }
    }

    /// The type tag, with Bignums reported as Integers.
    pub(crate) fn object_type(&self) -> c_int {
        let object_type = unsafe { (*self.data()).object_type };
        if object_type == BIGINT {
            INTEGER
        } else {
            object_type
        }
    }

    fn raw_object_type(&self) -> c_int {
        unsafe { (*self.data()).object_type }
    }

    pub(crate) fn klass(&self) -> *mut c_void {
        unsafe { (*self.data()).klass }
    }

    pub(crate) fn singleton_class(&self) -> *mut c_void {
        unsafe { (*self.data()).singleton_class }
    }

    pub(crate) fn is_frozen(&self) -> bool {
        unsafe { (*self.data()).frozen }
    }
}

const COLLECTED: c_int = 0;
pub(crate) const ARRAY: c_int = 1;
pub(crate) const BIGINT: c_int = 2;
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
pub(crate) unsafe fn nat_rust_init_object_data(data: *mut ObjectData, klass: *mut c_void, object_type: c_int) {
    unsafe { data.write(ObjectData::new(klass, object_type)) };
}

/// # Safety
///
/// The source must be live, protected by the GC lock, and distinct from the
/// uninitialized destination.
pub(crate) unsafe fn nat_rust_copy_object_data(data: *mut ObjectData, source: *const ObjectData) {
    let original = unsafe { &*source };
    let mut copy = ObjectData::new(original.klass, original.object_type);
    copy.ivars = unsafe { copy_ivar_storage(original.ivars, source.wrapping_add(1).cast(), data.wrapping_add(1).cast()) };
    unsafe { data.write(copy) };
}

/// # Safety
///
/// The destination is live and the source is null or live. The caller holds
/// the GC lock. Both pointers may refer to the same object.
pub(crate) unsafe fn nat_rust_copy_object_ivars(data: *mut ObjectData, source: *const ObjectData) {
    let table = unsafe { source.as_ref() }.map_or(null_mut(), |source| source.ivars);
    let copy = unsafe { copy_ivar_storage(table, source.wrapping_add(1).cast(), data.wrapping_add(1).cast()) };
    let data = unsafe { &mut *data };
    unsafe { nat_rust_ivar_table_drop(data.ivars) };
    data.ivars = copy;
}

/// # Safety
///
/// The payload must be live and exclusively available to the destructor.
pub(crate) unsafe fn nat_rust_dispose_object_data(data: *mut ObjectData) {
    let data = unsafe { &mut *data };
    data.object_type = COLLECTED;
    unsafe { nat_rust_ivar_table_drop(data.ivars) };
    data.ivars = null_mut();
}

/// # Safety
///
/// The object data and its singleton-class chain must be live and writable.
pub(crate) unsafe fn nat_rust_freeze_object_data(mut data: *mut ObjectData) {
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
pub(crate) unsafe fn nat_rust_trace_object_data(data: *const ObjectData, visitor: *mut c_void) {
    let object = unsafe { &*data };
    unsafe { nat_rust_visit_cell(visitor, object.klass) };
    unsafe { nat_rust_visit_cell(visitor, object.singleton_class) };
    unsafe { trace_ivar_storage(object.ivars, data.wrapping_add(1).cast(), visitor) }
}

#[derive(Clone, Copy)]
enum ConstructCell {
    Abi(unsafe extern "C" fn(Value, &mut u64) -> Status),
    Rust(fn(Value) -> RubyResult<Value>),
}
enum CopyCell {
    Abi(unsafe extern "C" fn(crate::env::EnvRef, Value, &mut u64) -> Status),
    Rust(unsafe fn(crate::env::EnvRef, Value) -> RubyResult<Value>),
}

const ENUMERATOR: c_int = 9;
const FIBER: c_int = 14;
const FILE_STAT: c_int = 16;
const VOID_P: c_int = 41;

// How `allocate` builds an instance of each type, and whether the type
// needs `initialize` to be usable (so `allocate` alone is undefined).
fn allocator_for(object_type: c_int) -> Option<(ConstructCell, bool)> {
    let construct: unsafe extern "C" fn(Value, &mut u64) -> Status = match object_type {
        ARRAY => return Some((ConstructCell::Rust(crate::array_object::construct_array), false)),
        CLASS => crate::class_object::construct_class,
        COMPLEX => return Some((ConstructCell::Rust(crate::complex_object::construct_complex), false)),
        DIR => return Some((ConstructCell::Rust(crate::dir_object::construct_dir), false)),
        ENCODING_CONVERTER => crate::encoding::converter::nat_rust_construct_converter,
        ENUMERATOR | OBJECT => construct_object,
        ARITHMETIC_SEQUENCE => {
            return Some((ConstructCell::Abi(crate::arithmetic_sequence_object::nat_rust_construct_arithmetic_sequence), true))
        }
        EXCEPTION => return Some((ConstructCell::Rust(crate::exception_object::construct_exception), false)),
        FIBER => crate::fiber_object::nat_rust_construct_fiber,
        FILE => crate::io_object::nat_rust_construct_file,
        FILE_STAT => crate::file_object::nat_rust_construct_file_stat,
        HASH => return Some((ConstructCell::Rust(crate::hash_object::construct_hash), false)),
        IO => crate::io_object::nat_rust_construct_io,
        IO_BUFFER => crate::io_buffer_object::nat_rust_construct_io_buffer,
        MATCH_DATA => return Some((ConstructCell::Rust(crate::match_data_object::construct_match_data), false)),
        MODULE => crate::module_object::construct_module,
        PROC => return Some((ConstructCell::Abi(crate::proc_object::nat_rust_construct_proc), true)),
        RANDOM => return Some((ConstructCell::Rust(crate::random_object::construct_random), false)),
        RANGE => return Some((ConstructCell::Rust(crate::range_object::construct_range), false)),
        REGEXP => return Some((ConstructCell::Rust(crate::regexp_object::construct_regexp), false)),
        STRING => return Some((ConstructCell::Rust(crate::string_object::construct_string), false)),
        THREAD => crate::thread_object::nat_rust_construct_thread,
        THREAD_BACKTRACE_LOCATION => crate::backtrace_location::nat_rust_construct_backtrace_location,
        THREAD_GROUP => crate::thread_group_object::nat_rust_construct_thread_group,
        THREAD_MUTEX => crate::thread_object::nat_rust_construct_mutex,
        TIME => return Some((ConstructCell::Rust(crate::time_object::construct_time), false)),
        VOID_P => crate::void_p_object::nat_rust_construct_void_p,
        _ => return None,
    };
    Some((ConstructCell::Abi(construct), false))
}

// How dup and clone copy each type's payload.
fn copier_for(object_type: c_int) -> Option<CopyCell> {
    let copy: unsafe extern "C" fn(crate::env::EnvRef, Value, &mut u64) -> Status = match object_type {
        ARRAY => return Some(CopyCell::Rust(crate::array_object::copy_array)),
        CLASS => crate::class_object::copy_class,
        COMPLEX => return Some(CopyCell::Rust(crate::complex_object::copy_complex)),
        EXCEPTION => return Some(CopyCell::Rust(crate::exception_object::copy_exception)),
        FLOAT => return Some(CopyCell::Rust(crate::float_object::copy_float)),
        HASH => return Some(CopyCell::Rust(crate::hash_object::copy_hash)),
        MATCH_DATA => return Some(CopyCell::Rust(crate::match_data_object::copy_match_data)),
        MODULE => crate::module_object::copy_module,
        OBJECT => copy_object,
        PROC => crate::proc_object::nat_rust_copy_proc_object,
        RANDOM => return Some(CopyCell::Rust(crate::random_object::copy_random)),
        RANGE => return Some(CopyCell::Rust(crate::range_object::copy_range)),
        RATIONAL => return Some(CopyCell::Rust(crate::rational_object::copy_rational)),
        REGEXP => return Some(CopyCell::Rust(crate::regexp_object::copy_regexp)),
        STRING => return Some(CopyCell::Rust(crate::string_object::copy_string)),
        TIME => return Some(CopyCell::Rust(crate::time_object::copy_time)),
        UNBOUND_METHOD => crate::method_object::nat_rust_copy_unbound_method,
        _ => return None,
    };
    Some(CopyCell::Abi(copy))
}

/// A plain object (or Enumerator) of `klass`'s instance type.
///
/// # Safety
///
/// `klass` is a live Class.
unsafe extern "C" fn construct_object(klass: Value, payload: &mut u64) -> Status {
    let object_type = unsafe { (*crate::class_object::nat_rust_class_data(klass)).object_type };
    let outcome =
        allocate_object(klass.to_bits() as *mut c_void, object_type, OBJECT_HEADER_SIZE).map(|cell| Value::from_bits(cell as u64));
    write_value_outcome(outcome, payload)
}

/// # Safety
///
/// `source` is a live heap object.
unsafe extern "C" fn copy_object(_env: crate::env::EnvRef, source: Value, payload: &mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    let klass = value_class(source);
    let outcome = allocate_object(klass, type_of(source), OBJECT_HEADER_SIZE).map(|cell| {
        crate::object::copy_object_header(Value::from_bits(cell as u64), source);
        Value::from_bits(cell as u64)
    });
    write_value_outcome(outcome, payload)
}

// Keep these tags in sync with MethodDefinitionTarget in src/object.cpp.
#[repr(u32)]
pub(crate) enum MethodDefinitionTarget {
    Module,
    Singleton,
    TopLevel,
    Class,
}

pub(crate) fn nat_rust_method_definition_target(is_module: bool, instance_evaluation: bool, top_level: bool) -> MethodDefinitionTarget {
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

pub(crate) fn nat_rust_instance_evaluate(
    env: crate::env::EnvRef,
    receiver: Value,
    original_self: Value,
    args: Option<&crate::args::NativeArgs>,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let slot = crate::fiber_object::instance_eval_slot();
    let previous = unsafe { slot.read() };
    let mut scope = InstanceEvalScope { original_self };
    let _guard = EvalScopeGuard { slot, previous };
    unsafe { slot.write(&raw mut scope) };

    let outcome = match args {
        None => block.run_with_receiver(&[receiver], Some(receiver)),
        Some(args) => {
            let mut result = 0;
            let status = nat_rust_run_block_with_args(env, receiver, args, block.cell(), &mut result);
            read_value_outcome(status, result)
        }
    };
    outcome
}

enum AllocationMode {
    New,
    Allocate,
}

enum AllocationError {
    Undefined,
    Singleton,
}

pub(crate) fn nat_rust_method_alias(
    env: crate::env::EnvRef,
    receiver: Value,
    main_class: Value,
    supported: bool,
    module_body: bool,
    new_name: *mut c_void,
    old_name: *mut c_void,
    payload: &mut u64,
) -> Status {
    if !supported {
        return crate::write_value_outcome(alias_unsupported(env), payload);
    }
    let outcome = (|| {
        let owner = if !main_class.is_nil() {
            main_class
        } else if module_body {
            receiver
        } else {
            singleton_class(env, receiver)?
        };
        make_method_alias(env, owner, new_name, old_name)
    })();
    write_value_outcome(outcome, payload)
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

// The header of a heap object; aborts for an immediate value.
fn object_data(object: *const c_void) -> *const ObjectData {
    match Gc::<RObject>::from_object_value(Value::from_bits(object as u64)) {
        Some(object) => object.data(),
        None => crate::abort(),
    }
}

fn heap_data(value: Value) -> *const ObjectData {
    Gc::<RObject>::from_object_value(value).map_or(core::ptr::null(), |object| object.data().cast_const())
}

fn immediate_or_object_type(value: Value, object: Option<Gc<RObject>>) -> c_int {
    if let Some(object) = object {
        return object.object_type();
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

/// The type tag of a value, with Bignums reported as Integers.
pub(crate) fn type_of(value: Value) -> c_int {
    immediate_or_object_type(value, Gc::<RObject>::from_object_value(value))
}

pub(crate) fn uses_immediate_dispatch(value: Value) -> bool {
    matches!(type_of(value), INTEGER | NIL | TRUE | FALSE)
}

pub(crate) fn value_is_frozen(value: Value) -> bool {
    let object = Gc::<RObject>::from_object_value(value);
    matches!(immediate_or_object_type(value, object), INTEGER | NIL | TRUE | FALSE | FLOAT)
        || object.is_some_and(|object| object.is_frozen())
}

pub(crate) fn value_has_instance_variables(value: Value) -> bool {
    !matches!(type_of(value), INTEGER | NIL | TRUE | FALSE | FLOAT | SYMBOL)
}

fn class_of(value: Value, object: Option<Gc<RObject>>) -> *mut c_void {
    let builtin = match immediate_or_object_type(value, object) {
        INTEGER => BuiltinClass::Integer,
        NIL => BuiltinClass::Nil,
        TRUE => BuiltinClass::True,
        FALSE => BuiltinClass::False,
        _ => return object.map_or(null_mut(), |object| object.klass()),
    };
    nat_rust_builtin_class(builtin)
}

fn existing_singleton(value: Value, object: Option<Gc<RObject>>) -> *mut c_void {
    match immediate_or_object_type(value, object) {
        INTEGER | FLOAT | SYMBOL => null_mut(),
        NIL | TRUE | FALSE => class_of(value, object),
        _ => object.map_or(null_mut(), |object| object.singleton_class()),
    }
}

pub(crate) fn value_class(value: Value) -> *mut c_void {
    class_of(value, Gc::<RObject>::from_object_value(value))
}

pub(crate) fn dispatch_class(value: Value) -> *mut c_void {
    let object = Gc::<RObject>::from_object_value(value);
    let singleton = existing_singleton(value, object);
    if singleton.is_null() {
        class_of(value, object)
    } else {
        singleton
    }
}

pub(crate) fn value_is_a(value: Value, sought: Value) -> bool {
    let Some(target) = Gc::<RObject>::from_object_value(sought) else { return false };
    if !matches!(target.object_type(), CLASS | MODULE) {
        return false;
    }
    let sought = sought.to_bits() as *mut c_void;
    let object = Gc::<RObject>::from_object_value(value);
    let class = class_of(value, object);
    if class == sought {
        return true;
    }
    let singleton = existing_singleton(value, object);
    if singleton == sought {
        return true;
    }
    let root = if singleton.is_null() { class } else { singleton };
    match (
        crate::module_object::ModuleRef::from_value(Value::from_bits(root as u64)),
        crate::module_object::ModuleRef::from_value(Value::from_bits(sought as u64)),
    ) {
        (Some(root), Some(sought)) => crate::module_object::ancestors_include(Some(root), sought),
        _ => false,
    }
}

enum SingletonLookup {
    Unsupported,
    Existing(Value),
    Class,
    Object(Value),
}

fn lookup_singleton(value: Value) -> SingletonLookup {
    let data = Gc::<RObject>::from_object_value(value);
    if matches!(immediate_or_object_type(value, data), INTEGER | FLOAT | SYMBOL) {
        return SingletonLookup::Unsupported;
    }
    let existing = existing_singleton(value, data);
    if !existing.is_null() {
        return SingletonLookup::Existing(Value::from_bits(existing as u64));
    }
    if data.is_some_and(|data| data.object_type() == CLASS) {
        return SingletonLookup::Class;
    }
    SingletonLookup::Object(Value::from_bits(class_of(value, data) as u64))
}

pub(crate) fn singleton_class(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    let parent_hint = match lookup_singleton(receiver) {
        SingletonLookup::Unsupported => {
            return singleton_unsupported(env);
        }
        SingletonLookup::Existing(existing) => return Ok(existing),
        SingletonLookup::Class => None,
        SingletonLookup::Object(candidate) => Some(candidate),
    };

    let name = singleton_name(env, receiver)?;
    let parent = if let Some(parent) = parent_hint {
        parent
    } else {
        let superclass = crate::class_object::class_superclass(env, receiver)?;
        singleton_class(env, superclass)?
    };
    let singleton = create_singleton_cell(parent)?;
    unsafe {
        nat_rust_freeze_singleton_if_needed(receiver, singleton);
        initialize_subclass(singleton.to_bits() as *mut c_void, parent.to_bits() as *mut c_void, name.as_ptr(), name.len(), 0, None)?;
    }
    nat_rust_install_singleton(env, receiver, singleton)
}

pub(crate) fn nat_rust_singleton_class(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    let outcome = singleton_class(env, receiver);
    outcome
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
fn lookup_type_definition(
    env: crate::env::EnvRef,
    namespace: Value,
    receiver: Value,
    name: *mut c_void,
    mode: c_int,
) -> RubyResult<Option<Value>> {
    let global = crate::global_env::global_env();
    let mode = match mode {
        1 => crate::constant::LookupMode::Qualified,
        2 => crate::constant::LookupMode::Own,
        _ => crate::constant::LookupMode::Lexical,
    };
    let mut present = false;
    let mut payload = 0;
    let status = {
        crate::constant::nat_rust_read_compiled_constant(
            env,
            namespace,
            receiver,
            crate::env::env_lexical_scope(env),
            name,
            mode,
            crate::constant::MissingConstant::Ignore,
            true,
            global.class(9),
            global.class(1),
            &mut present,
            &mut payload,
        )
    };
    let value = read_value_outcome(status, payload)?;
    Ok(present.then_some(value))
}

// A new class or module `name`, assigned as a constant of `namespace`.
fn create_type_definition(
    env: crate::env::EnvRef,
    namespace: Value,
    name: *mut c_void,
    superclass: Value,
    is_module: bool,
) -> RubyResult<Value> {
    let global = crate::global_env::global_env();
    let name_bytes = crate::symbol_object::SymbolRef::expect_ptr(name).name();
    let (bytes, length) = (name_bytes.as_ptr(), name_bytes.len());
    let definition = if is_module {
        let module = crate::module_object::create_module(global.class(8), MODULE)?;
        crate::module_object::set_module_name_bytes(
            module.to_bits() as *mut c_void,
            crate::symbol_object::SymbolRef::expect_ptr(name).name(),
        );
        module
    } else {
        let class_class = Value::from_bits(global.class(3) as u64);
        let parent = crate::class_object::nat_rust_validate_superclass(env, superclass, class_class)?;
        let metaclass = value_class(parent);
        let class = crate::class_object::create_class(metaclass)?;
        let parent_type = unsafe { (*crate::class_object::nat_rust_class_data(parent)).object_type };
        unsafe {
            crate::class_object::initialize_subclass(
                class.to_bits() as *mut c_void,
                parent.to_bits() as *mut c_void,
                bytes,
                length,
                0,
                Some(parent_type),
            )
        }?
    };
    let owner = if namespace.to_bits() == global.main_obj() as u64 {
        Value::from_bits(global.class(9) as u64)
    } else if crate::module_object::is_module(namespace) {
        namespace
    } else {
        return crate::errors::raise(
            env,
            c"TypeError",
            &[crate::errors::Part::Inspect(namespace), crate::errors::Part::Text(b" is not a class/module")],
        );
    };
    crate::constant::nat_rust_assign_constant_locked(Some(env), owner, name, definition)?;
    if !is_module {
        let parent = crate::class_object::class_superclass(env, definition)?;
        crate::class_object::notify_inherited(env, parent, definition)?;
    }
    Ok(definition)
}

pub(crate) fn nat_rust_define_type(
    env: crate::env::EnvRef,
    namespace: Value,
    receiver: Value,
    name: *mut c_void,
    mode: c_int,
    superclass: Value,
    is_module: bool,
    explicit_superclass: bool,
) -> RubyResult<Value> {
    let outcome = (|| {
        let Some(value) = (lookup_type_definition(env, namespace, receiver, name, mode))? else {
            return create_type_definition(env, namespace, name, superclass, is_module);
        };

        let kind = nat_rust_type_definition_kind(value);
        let error = if is_module && kind != DefinitionKind::Module {
            DefinitionError::ExpectedModule
        } else if !is_module && kind != DefinitionKind::Class {
            DefinitionError::ExpectedClass
        } else if !is_module && explicit_superclass {
            if crate::class_object::class_superclass(env, value)?.to_bits() == superclass.to_bits() {
                return Ok(value);
            }
            DefinitionError::SuperclassMismatch
        } else {
            return Ok(value);
        };
        type_definition_error(env, name, value, error)
    })();
    outcome
}

fn allocate_instance(env: crate::env::EnvRef, klass: Value, mode: AllocationMode) -> RubyResult<Value> {
    let (object_type, singleton) = allocation_metadata(klass);
    if !singleton && object_type == VOID_P as usize {
        let hook = crate::class_object::c_extension_allocator(klass);
        if !hook.is_null() {
            return crate::c_extension::allocate(env, klass, hook);
        }
    }
    let allocator = c_int::try_from(object_type).ok().and_then(allocator_for);
    let mut result = 0;
    let error = if matches!(mode, AllocationMode::Allocate) && allocator.is_some_and(|(_, requires_initialize)| requires_initialize) {
        AllocationError::Undefined
    } else if singleton {
        AllocationError::Singleton
    } else if let Some((construct, _)) = allocator {
        return match construct {
            ConstructCell::Abi(construct) => {
                let status = unsafe { construct(klass, &mut result) };
                read_value_outcome(status, result)
            }
            ConstructCell::Rust(construct) => construct(klass),
        };
    } else {
        AllocationError::Undefined
    };
    allocation_error(env, klass, error)
}

/// A copy of a heap object without calling initialize_copy, as Hash#to_h
/// needs before changing the copy's class.
pub(crate) fn copy_cell(env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let object_type = Gc::<RObject>::from_object_value(source).map_or(COLLECTED, |object| object.raw_object_type());
    unsafe { copy_object_cell(env, source, object_type) }
}

pub(crate) fn set_class(value: Value, klass: Value) {
    if let Some(object) = Gc::<RObject>::from_object_value(value) {
        unsafe { (*object.data()).klass = klass.to_bits() as *mut c_void };
    }
}

fn copy_source_data(source: Value) -> *const ObjectData {
    match Gc::<RObject>::from_object_value(source) {
        Some(object) if object.raw_object_type() != BIGINT => object.data().cast_const(),
        _ => core::ptr::null(),
    }
}

/// # Safety
///
/// `object_type` is `source`'s type, so its copier receives the layout it expects.
unsafe fn copy_object_cell(env: crate::env::EnvRef, source: Value, object_type: c_int) -> RubyResult<Value> {
    if object_type == SYMBOL {
        return Ok(source);
    }
    if object_type == VOID_P && !crate::void_p_object::traced_native_data(source).is_null() {
        let class = real_class(source);
        let hook = crate::class_object::c_extension_allocator(class);
        if !hook.is_null() {
            let copy = crate::c_extension::allocate(env, class, hook)?;
            let _lock = crate::gc::GcLock::new();
            copy_object_header(copy, source);
            return Ok(copy);
        }
    }
    let copier = copier_for(object_type);
    let mut detail = 0;
    let status = match copier {
        Some(CopyCell::Rust(copy)) => return unsafe { copy(env, source) },
        Some(CopyCell::Abi(copy)) => unsafe { copy(env, source, &mut detail) },
        None => return unsupported_copy(env, source),
    };
    read_value_outcome(status, detail)
}

/// # Safety
///
/// `env` is live, `source` points to the ObjectData of a live object, and
/// `copy` is a live copy of that object.
unsafe fn copy_singleton_classes(env: crate::env::EnvRef, mut source: *const ObjectData, mut copy: Value) -> RubyResult<()> {
    loop {
        let singleton = unsafe { (*source).singleton_class };
        if singleton.is_null() {
            return Ok(());
        }
        let original = Value::from_bits(singleton as u64);
        let singleton_copy = unsafe { copy_object_cell(env, original, CLASS) }?;
        attach_cloned_singleton(copy, singleton_copy);
        source = copy_source_data(original);
        copy = singleton_copy;
    }
}

/// # Safety
///
/// `env` is live, and `data` points to the ObjectData of the live object
/// `source`.
unsafe fn duplicate_object_cell(env: crate::env::EnvRef, source: Value, data: *const ObjectData) -> RubyResult<Value> {
    let object_type = unsafe { (*data).object_type };
    let copy = unsafe { copy_object_cell(env, source, object_type) }?;
    if object_type == CLASS {
        unsafe { copy_singleton_classes(env, data, copy) }?;
    }
    Ok(copy)
}

pub(crate) fn nat_rust_duplicate_object_cell(env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let outcome = duplicate_value(env, source);
    outcome
}

pub(crate) fn duplicate_value(env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let data = copy_source_data(source);
    if data.is_null() {
        Ok(source)
    } else {
        unsafe { duplicate_object_cell(env, source, data) }
    }
}

pub(crate) fn nat_rust_object_dup(env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let outcome = (|| {
        let data = copy_source_data(source);
        let Some(info) = (unsafe { data.as_ref() }) else { return Ok(source) };
        let copy = if matches!(info.object_type, ARRAY | HASH | STRING) {
            let klass = Value::from_bits(info.klass as u64);
            allocate_instance(env, klass, AllocationMode::Allocate)?
        } else {
            unsafe { duplicate_object_cell(env, source, data) }?
        };
        // For plain objects, copy_object_header already copied the instance variables.
        if info.object_type != OBJECT {
            let mut detail = 0;
            let status = nat_rust_copy_instance_variables(source, copy, &mut detail);
            read_outcome(status, detail)?;
        }
        if info.object_type == STRING {
            crate::string_object::copy_associated(source, copy);
        }
        nat_rust_invoke_initialize_dup(env, source, copy)?;
        Ok(copy)
    })();
    outcome
}

pub(crate) fn clone_object(env: crate::env::EnvRef, source: Value, freeze: Value) -> RubyResult<Value> {
    if !freeze.is_nil() && !freeze.is_boolean() {
        return clone_argument_error(env, freeze, false);
    }

    let data = copy_source_data(source);
    if data.is_null() || matches!(unsafe { (*data).object_type }, FLOAT | SYMBOL) {
        if freeze.is_nil() || freeze.is_true() {
            return Ok(source);
        }
        return clone_argument_error(env, source, true);
    }

    let copy = unsafe { copy_object_cell(env, source, (*data).object_type) }?;
    unsafe { copy_singleton_classes(env, data, copy) }?;

    invoke_initialize_clone(env, source, copy, freeze)?;
    if freeze.is_true() || (freeze.is_nil() && unsafe { (*data).frozen }) {
        nat_rust_freeze_value(copy);
    } else if unsafe { (*data).object_type == STRING } {
        copy_chilled_string_state(source, copy);
    }
    Ok(copy)
}

pub(crate) fn nat_rust_object_clone(env: crate::env::EnvRef, source: Value, freeze: Value) -> RubyResult<Value> {
    let outcome = clone_object(env, source, freeze);
    outcome
}

pub(crate) fn nat_rust_object_allocate(env: crate::env::EnvRef, klass: Value) -> RubyResult<Value> {
    let outcome = allocate_instance(env, klass, AllocationMode::Allocate);
    outcome
}

pub(crate) fn nat_rust_object_new(
    env: crate::env::EnvRef,
    klass: Value,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
) -> RubyResult<Value> {
    let outcome = (|| {
        let object = allocate_instance(env, klass, AllocationMode::New)?;
        let frame = crate::args::Args::copy_window(args, None)?;
        crate::send_frame_with_block(env, object, c"initialize", &frame, block)?;
        Ok(object)
    })();
    outcome
}

crate::rust_method::rust_method!(nat_rust_object_nil_p, |_, object, _, _, _| Ok(Value::from_bool(object.is_nil())));
crate::rust_method::rust_method!(nat_rust_object_itself, |_, object, _, _, _| Ok(object));
crate::rust_method::rust_method!(nat_rust_class_new_instance, |env, class, args, _, block| {
    args.with_native(|frame| nat_rust_object_new(env, class, frame, block.cell()))
});

pub(crate) fn real_class(value: Value) -> Value {
    Value::from_bits(value_class(value) as u64)
}

pub(crate) fn singleton_or_class(value: Value) -> Value {
    Value::from_bits(dispatch_class(value) as u64)
}

fn argument_count_error(env: crate::env::EnvRef, given: usize, expected: &core::ffi::CStr) -> RubyResult<Value> {
    let message = crate::format_start(c"wrong number of arguments (given ")?;
    let count = crate::send_with_arguments(env, Value::from_fixnum(given as i64), c"to_s", &[])?;
    crate::send_with_arguments(env, message, c"<<", &[count])?;
    crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c", expected ")?])?;
    crate::send_with_arguments(env, message, c"<<", &[crate::format_start(expected)?])?;
    crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c")")?])?;
    let class = crate::top_level_constant(env, c"ArgumentError")?;
    let exception = crate::send_with_arguments(env, class, c"new", &[message])?;
    crate::env::raise_exception(env, exception)
}

crate::rust_method::rust_method!(nat_rust_basic_object_instance_eval, |env, object, args, _, block| {
    if block.is_null() {
        if args.len() >= 1 && args.len() <= 3 {
            return crate::integer_methods::integer_error(env, c"ArgumentError", c"Natalie only supports instance_eval with a block");
        }
        return argument_count_error(env, args.len(), c"1..3");
    }
    if args.len() != 0 {
        return argument_count_error(env, args.len(), c"0");
    }
    let original = nat_rust_block_self(block.cell());
    nat_rust_instance_evaluate(env, object, original, None, block)
});
crate::rust_method::rust_method!(nat_rust_basic_object_instance_exec, |env, object, args, _, block| {
    if block.is_null() {
        return crate::integer_methods::integer_error(env, c"LocalJumpError", c"no block given");
    }
    let original = nat_rust_block_self(block.cell());
    nat_rust_instance_evaluate(env, object, original, args.native(), block)
});
crate::rust_method::rust_method!(nat_rust_kernel_singleton_class, |env, object, _, _, _| { nat_rust_singleton_class(env, object) });
crate::rust_method::rust_method!(nat_rust_kernel_clone, |env, object, _, keywords, _| {
    let freeze = keywords.get(0).unwrap_or(Value::NIL);
    nat_rust_object_clone(env, object, freeze)
});

pub(crate) fn existing_singleton_class(value: Value) -> Option<Value> {
    let data = Gc::<RObject>::from_object_value(value);
    if matches!(immediate_or_object_type(value, data), NIL | TRUE | FALSE) {
        return None;
    }
    let singleton = existing_singleton(value, data);
    if singleton.is_null() {
        None
    } else {
        Some(Value::from_bits(singleton as u64))
    }
}

fn allocation_error(env: crate::env::EnvRef, klass: Value, error: AllocationError) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = match error {
        AllocationError::Singleton => raise(env, c"TypeError", &[Part::Text(b"can't create instance of singleton class")]),
        AllocationError::Undefined => raise(env, c"TypeError", &[Part::Text(b"allocator undefined for "), Part::Display(klass)]),
    };
    outcome
}

fn singleton_unsupported(env: crate::env::EnvRef) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"can't define singleton")]);
    outcome
}

fn type_definition_error(env: crate::env::EnvRef, name: *mut c_void, value: Value, error: DefinitionError) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = {
        let name = Value::from_bits(name as u64);
        match error {
            DefinitionError::ExpectedClass => raise(env, c"TypeError", &[Part::Display(name), Part::Text(b" is not a class")]),
            DefinitionError::ExpectedModule => raise(env, c"TypeError", &[Part::Display(name), Part::Text(b" is not a module")]),
            DefinitionError::SuperclassMismatch => {
                raise(env, c"TypeError", &[Part::Text(b"superclass mismatch for class "), Part::Display(value)])
            }
        }
    };
    outcome
}

fn alias_unsupported(env: crate::env::EnvRef) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"no klass to make alias")]);
    outcome
}

fn unsupported_copy(env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"can't copy "), Part::ClassOf(source)]);
    outcome
}

fn clone_argument_error(env: crate::env::EnvRef, value: Value, unfreeze: bool) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = if unfreeze {
        raise(env, c"ArgumentError", &[Part::Text(b"can't unfreeze "), Part::ClassOf(value)])
    } else {
        raise(env, c"ArgumentError", &[Part::Text(b"unexpected value for freeze: "), Part::ClassOf(value)])
    };
    outcome
}

macro_rules! type_predicates {
    ($($name:ident => $($kind:ident)|+;)*) => {
        $(
            pub(crate) fn $name(value: Value) -> bool {
                matches!(type_of(value), $($kind)|+)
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

/// Allocates a heap object of `size` bytes whose header has the given class and
/// type, for object families Rust lays out itself. The rest of the cell is
/// zeroed; the caller writes its payload before any Ruby code runs.
pub(crate) fn allocate_object(klass: *mut c_void, object_type: c_int, size: usize) -> RubyResult<*mut u8> {
    let _lock = crate::gc::GcLock::new();
    let size = if object_type == OBJECT { size.max(OBJECT_HEADER_SIZE + EMBEDDED_IVARS * core::mem::size_of::<Value>()) } else { size };
    let cell = crate::gc::nat_rust_heap_allocate(size);
    if cell.is_null() {
        return crate::errors::raise_no_memory();
    }
    unsafe { nat_rust_init_object_data(object_data(cell.cast()).cast_mut(), klass, object_type) };
    Ok(cell)
}

/// The header of a heap object.
pub(crate) fn object_header(object: *const c_void) -> *mut ObjectData {
    object_data(object).cast_mut()
}

const OBJECT_HEADER_SIZE: usize = core::mem::size_of::<RObject>();

/// Copies the object header (class and ivars) of `source` into a freshly
/// allocated `destination`. The caller holds the GC lock.
pub(crate) fn copy_object_header(destination: Value, source: Value) {
    let (destination, source) = (object_header(destination.to_bits() as *const c_void), object_header(source.to_bits() as *const c_void));
    unsafe { nat_rust_copy_object_data(destination, source) };
}

/// Freezes `object` and its singleton classes.
pub(crate) fn freeze_object(object: Value) {
    unsafe { nat_rust_freeze_object_data(object_header(object.to_bits() as *const c_void)) };
}

/// Gives `object` the class of `source`, as IO#reopen does.
pub(crate) fn adopt_class(object: Value, source: Value) {
    let class = unsafe { (*object_header(source.to_bits() as *const c_void)).klass };
    unsafe { (*object_header(object.to_bits() as *const c_void)).klass = class };
}

// Objects whose layout Rust owns: an object header followed by a payload.
// cell_dispatch.cpp traces and destroys the header and calls these for the
// payload of the types it lists in has_rust_payload().

/// # Safety
///
/// `object` must be a live object of a type with a Rust payload, and the
/// visitor and outcome slots valid.
unsafe fn nat_rust_trace_object_payload(object: *const c_void, visitor: *mut c_void) {
    let value = Value::from_bits(object as u64);
    match type_of(value) {
        COMPLEX => unsafe { crate::complex_object::trace_payload(object, visitor) },
        RATIONAL => unsafe { crate::rational_object::trace_payload(object, visitor) },
        IO_BUFFER => unsafe { crate::io_buffer_object::trace_payload(object, visitor) },
        ENCODING_CONVERTER => unsafe { crate::encoding::converter::trace_payload(object, visitor) },
        TIME => unsafe { crate::time_object::trace_payload(object, visitor) },
        DIR => unsafe { crate::dir_object::trace_payload(object, visitor) },
        THREAD_GROUP => unsafe { crate::thread_group_object::trace_payload(object, visitor) },
        THREAD_MUTEX => unsafe { crate::thread_object::trace_mutex_payload(object, visitor) },
        THREAD_BACKTRACE_LOCATION => unsafe { crate::backtrace_location::trace_payload(object, visitor) },
        RANGE => unsafe { crate::range_object::trace_payload(object, visitor) },
        METHOD | UNBOUND_METHOD => unsafe { crate::method_object::trace_payload(object, visitor) },
        MATCH_DATA => unsafe { crate::match_data_object::trace_payload(object, visitor) },
        PROC => unsafe { crate::proc_object::trace_payload(object, visitor) },
        REGEXP => unsafe { crate::regexp_object::trace_payload(object, visitor) },
        IO | FILE => unsafe { crate::io_object::trace_payload(object, visitor) },
        EXCEPTION => unsafe { crate::exception_object::trace_payload(object, visitor) },
        SYMBOL => unsafe { crate::symbol_object::trace_payload(object, visitor) },
        HASH => unsafe { crate::hash_object::trace_payload(object, visitor) },
        ARRAY => unsafe { crate::array_object::trace_payload(object, visitor) },
        STRING => unsafe { crate::string_object::trace_payload(object, visitor) },
        ARITHMETIC_SEQUENCE => unsafe { crate::arithmetic_sequence_object::trace_payload(object, visitor) },
        BINDING => unsafe { crate::env::trace_binding_payload(object, visitor) },
        VOID_P => unsafe { crate::void_p_object::trace_payload(object, visitor) },
        _ => {}
    }
}

/// # Safety
///
/// `object` must be an object being destroyed by the collector.
unsafe fn nat_rust_drop_object_payload(object: *mut c_void) {
    // Dispatch by the stored type so heap Integers release their bigint words.
    match unsafe { (*object_data(object)).object_type } {
        IO_BUFFER => unsafe { crate::io_buffer_object::drop_payload(object) },
        RANDOM => unsafe { crate::random_object::drop_payload(object) },
        TIME => unsafe { crate::time_object::drop_payload(object) },
        DIR => unsafe { crate::dir_object::drop_payload(object) },
        MATCH_DATA => unsafe { crate::match_data_object::drop_payload(object) },
        REGEXP => unsafe { crate::regexp_object::drop_payload(object) },
        IO | FILE => crate::io_object::drop_payload(object),
        HASH => unsafe { crate::hash_object::drop_payload(object) },
        ARRAY => unsafe { crate::array_object::drop_payload(object) },
        STRING => unsafe { crate::string_object::drop_payload(object) },
        BIGINT => unsafe { crate::bignum::drop_payload(object) },
        crate::void_p_object::VOID_P => unsafe { crate::void_p_object::drop_payload(object) },
        _ => {}
    }
}

fn nat_rust_type_definition_kind(value: Value) -> DefinitionKind {
    match type_of(value) {
        CLASS => DefinitionKind::Class,
        MODULE => DefinitionKind::Module,
        _ => DefinitionKind::Other,
    }
}

fn nat_rust_invoke_initialize_dup(env: crate::env::EnvRef, source: Value, copy: Value) -> RubyResult<Value> {
    let outcome = crate::send_with_arguments(env, copy, c"initialize_dup", &[source]);
    outcome
}

/// A frozen object's singleton class is frozen too.
pub(crate) fn nat_rust_freeze_singleton_if_needed(receiver: Value, singleton: Value) {
    if value_is_frozen(receiver) {
        nat_rust_freeze_value(singleton);
    }
}

fn nat_rust_block_self(block: Option<crate::block::BlockRef>) -> Value {
    block.map_or(Value::NIL, crate::block::block_receiver)
}

/// Freezes a heap object; immediates are left alone.
pub(crate) fn nat_rust_freeze_value(value: Value) {
    let Some(object) = Gc::<RObject>::from_object_value(value) else { return };
    unsafe { nat_rust_freeze_object_data(object.data()) };
}

fn attach_cloned_singleton(copy: Value, singleton: Value) {
    set_singleton_class(copy, singleton);
}

fn copy_chilled_string_state(source: Value, copy: Value) {
    crate::string_object::copy_chilled(source, copy);
}

pub(crate) fn set_singleton_class(object: Value, singleton: Value) {
    crate::class_object::attach_singleton(singleton, object);
    unsafe { (*object_data(object.to_bits() as *const c_void).cast_mut()).singleton_class = singleton.to_bits() as *mut c_void };
}

pub(crate) fn nat_rust_copy_instance_variables(source: Value, copy: Value, _payload: &mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    unsafe { nat_rust_copy_object_ivars(object_data(copy.to_bits() as *const c_void).cast_mut(), heap_data(source)) };
    Status::Ok
}

fn nat_rust_install_singleton(env: crate::env::EnvRef, receiver: Value, singleton: Value) -> RubyResult<Value> {
    {
        set_singleton_class(receiver, singleton);
        nat_rust_freeze_singleton_if_needed(receiver, singleton);
    }
    let chilled = is_string(receiver) && crate::string_object::string_is_chilled(receiver.to_bits() as *const c_void);
    let outcome = if chilled { crate::warn_chilled(env, receiver).map(|()| singleton) } else { Ok(singleton) };
    outcome
}

/// The class whose constants a value's `::` lookups search.
pub(crate) fn constant_namespace_class(value: Value) -> *mut c_void {
    real_class(value).to_bits() as *mut c_void
}

// "#<Class:X>" for a new singleton class of `receiver`, or empty (no name)
// when the receiver has no inspect method.
fn singleton_name(env: crate::env::EnvRef, receiver: Value) -> RubyResult<crate::byte_buffer::Bytes> {
    let mut name = crate::byte_buffer::Bytes::new();
    let object_type = type_of(receiver);
    let inspected = if object_type == MODULE || object_type == CLASS {
        crate::module_object::module_name(receiver.to_bits() as *mut c_void, true)?.unwrap_or(Value::NIL)
    } else if crate::responds_to(env, receiver, c"inspect")? {
        crate::send_with_arguments(env, receiver, c"inspect", &[])?
    } else {
        return Ok(name);
    };
    name.extend(b"#<Class:");
    if is_string(inspected) {
        let string = inspected.to_bits() as *mut c_void;
        let bytes_copy = crate::string_object::string_to_vec(string);
        let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
        let mut index = 0;
        while index < length {
            name.push(bytes[index]);
            index = index.wrapping_add(1);
        }
    }
    name.push(b'>');
    Ok(name)
}

// copy.initialize_clone(source), passing freeze: when clone was given one.
fn invoke_initialize_clone(env: crate::env::EnvRef, source: Value, copy: Value, freeze: Value) -> RubyResult<Value> {
    if freeze.is_nil() {
        return crate::send_with_arguments(env, copy, c"initialize_clone", &[source]);
    }
    let keywords = crate::hash_object::create_hash()?;
    let key = crate::value::intern_method_name(c"freeze")?;
    crate::hash_object::store_entry(env, keywords, key, freeze)?;
    let arguments = [source, keywords];
    let frame = crate::args::Args::push_values(&arguments, true)?;
    crate::send_frame(env, copy, c"initialize_clone", &frame)
}

/// Traces an object cell, or returns None for the types C++ still traces
/// (fibers and threads, which scan their stacks, and native data objects,
/// which can carry a C++ visit callback).
///
/// # Safety
///
/// `object` must be a live object cell and the outcome slots writable.
pub(crate) unsafe fn trace_object_cell(object: *const c_void, visitor: *mut c_void) {
    let object_type = type_of(Value::from_bits(object as u64));
    if object_type == COLLECTED {
        return;
    }
    unsafe { nat_rust_trace_object_data(object_data(object), visitor) };
    if object_type == MODULE || object_type == CLASS {
        unsafe { crate::module_object::trace_module_cell(object.cast_mut(), visitor) };
    }
    if object_type == FIBER {
        unsafe { crate::fiber_object::trace_fiber(object.cast_mut(), visitor) };
    }
    if object_type == THREAD {
        unsafe { crate::thread_object::trace_thread(Value::from_bits(object as u64), visitor) };
    }
    unsafe { nat_rust_trace_object_payload(object, visitor) };
}

/// Releases an object cell, or returns false for fibers and threads, whose
/// C++ destructors release native resources.
///
/// # Safety
///
/// `object` must be an object cell being destroyed.
pub(crate) unsafe fn drop_object_cell(object: *mut c_void) {
    let object_type = type_of(Value::from_bits(object as u64));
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
pub(crate) fn nat_rust_builtin_class(builtin: BuiltinClass) -> *mut c_void {
    use crate::constant::own_constant_value as constant;
    let _lock = crate::gc::GcLock::new();
    let classes = crate::global_env::global_env();
    let object = classes.class(9);
    unsafe {
        match builtin {
            BuiltinClass::Array => classes.class(0),
            BuiltinClass::Binding => classes.class(2),
            BuiltinClass::Float => classes.class(5),
            BuiltinClass::Hash => classes.class(6),
            BuiltinClass::Integer => classes.class(7),
            BuiltinClass::Object => object,
            BuiltinClass::Regexp => classes.class(12),
            BuiltinClass::String => classes.class(13),
            BuiltinClass::Symbol => classes.class(14),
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
/// The slot holding a heap object's instance variable table.
pub(crate) fn ivars_slot(object: Value) -> (*mut *mut InstanceVariables, *mut Value) {
    let data = object_header(object.to_bits() as *const c_void);
    let inline = if unsafe { (*data).object_type } == OBJECT { data.wrapping_add(1).cast() } else { null_mut() };
    (unsafe { core::ptr::addr_of_mut!((*data).ivars) }, inline)
}

/// Sets an object's class pointer, for the classes startup wires by hand.
pub(crate) fn set_class_pointer(object: Value, class: Value) {
    if !has_object_type(class, &[CLASS]) {
        crate::abort();
    }
    unsafe { (*object_header(object.to_bits() as *const c_void)).klass = class.to_bits() as *mut c_void };
}

/// A new instance of `class` with no payload, like `Object.new` before
/// `initialize`.
pub(crate) fn allocate_plain_object(class: Value) -> RubyResult<Value> {
    allocate_object(class.to_bits() as *mut c_void, OBJECT, OBJECT_HEADER_SIZE).map(|cell| Value::from_bits(cell as u64))
}
