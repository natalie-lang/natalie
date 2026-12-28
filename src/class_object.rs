use crate::{module_object, nat_rust_visit_cell, RubyResult, Value};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec::Vec,
};
use core::{
    ffi::{c_int, c_void},
    ptr,
};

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

pub(crate) fn allocation_metadata(klass: Value) -> (usize, bool) {
    let Some(data) = (unsafe { nat_rust_read_superclass_data(klass).as_ref() }) else { crate::abort() };
    (data.object_type as usize, data.singleton)
}

impl ClassData {
    fn new(object_type: c_int) -> Self {
        Self {
            attached_object: ptr::null_mut(),
            object_type,
            singleton: false,
            initialized: false,
            iclass: false,
            allocation_hook: ptr::null_mut(),
        }
    }
}

fn mark_class_initialized(class: Value, object_type: c_int) {
    let data = unsafe { &mut *class_data_mut(class) };
    data.object_type = object_type;
    data.initialized = true;
}

/// # Safety
///
/// The class data and visitor must be live and the outcome slots writable.
pub(crate) unsafe fn nat_rust_trace_class_data(data: *const ClassData, visitor: *mut c_void) {
    let attached_object = unsafe { (*data).attached_object };
    if attached_object.is_null() {
        return;
    }
    unsafe { nat_rust_visit_cell(visitor, attached_object) }
}

pub(crate) fn create_singleton_cell(parent: Value) -> RubyResult<Value> {
    let singleton = create_class(parent.to_bits() as *mut c_void)?;
    set_singleton_flag(singleton, true);
    Ok(singleton)
}

// Neither side of this index is a GC root. The collector prunes entries
// before freeing class cells.
static SUBCLASSES: crate::gc::GcCell<BTreeMap<u64, Vec<Value>>> = crate::gc::GcCell::new(BTreeMap::new());

fn register_subclass(parent: Value, subclass: Value) {
    SUBCLASSES.with(|classes| classes.entry(parent.to_bits()).or_default().push(subclass));
}

pub(crate) fn retain_live_subclasses(mut marked: impl FnMut(Value) -> bool) {
    SUBCLASSES.with(|classes| {
        classes.retain(|parent, subclasses| {
            if !marked(Value::from_bits(*parent)) {
                return false;
            }
            subclasses.retain(|class| marked(*class));
            !subclasses.is_empty()
        });
    });
}

pub(crate) fn set_superclass(class: Value, parent: Value) {
    let _lock = crate::gc::GcLock::new();
    module_object::set_chain_super(class.to_bits() as *mut c_void, parent.to_bits() as *mut c_void);
    if !unsafe { (*class_data(class)).singleton } {
        register_subclass(parent, class);
    }
}

/// Set up a new class and its singleton chain from a validated superclass.
pub(crate) fn initialize_subclass(
    subclass: Value,
    parent: Value,
    name: &[u8],
    singleton_depth: usize,
    object_type: Option<c_int>,
) -> RubyResult<Value> {
    let parent_type = unsafe { (*nat_rust_class_data(parent)).object_type };
    if let Some(parent_singleton) = crate::object::existing_singleton_class(parent) {
        let singleton = create_singleton_cell(parent_singleton)?;
        initialize_subclass(singleton, parent_singleton, name, singleton_depth.wrapping_add(1), None)?;
        crate::object::set_singleton_class(subclass, singleton);
    }
    let cell = subclass.to_bits() as *mut c_void;
    if !name.is_empty() {
        let mut full = crate::byte_buffer::Bytes::new();
        for _ in 0..singleton_depth {
            full.extend(b"#<Class:")?;
        }
        full.extend(name)?;
        for _ in 0..singleton_depth {
            full.push(b'>')?;
        }
        crate::module_object::set_module_name_bytes(cell, &full);
    }
    let _lock = crate::gc::GcLock::new();
    mark_class_initialized(subclass, object_type.unwrap_or(parent_type));
    set_superclass(subclass, parent);
    Ok(subclass)
}

// Keep the tags in sync with src/class_object.cpp.
enum ClassInitializationError {
    NonClassSuperclass,
    ClassSuperclass,
    SingletonSuperclass,
}

fn validate_superclass(env: crate::env::EnvRef, superclass: Value, class_class: Value) -> RubyResult<Value> {
    let superclass_data = nat_rust_read_superclass_data(superclass);
    let error = if superclass_data.is_null() {
        ClassInitializationError::NonClassSuperclass
    } else if superclass.to_bits() == class_class.to_bits() {
        ClassInitializationError::ClassSuperclass
    } else if unsafe { (*superclass_data).singleton } {
        ClassInitializationError::SingletonSuperclass
    } else {
        return Ok(superclass);
    };
    class_initialization_error(env, superclass, error)
}

pub(crate) fn nat_rust_validate_superclass(env: crate::env::EnvRef, superclass: Value, class_class: Value) -> RubyResult<Value> {
    let outcome = validate_superclass(env, superclass, class_class);
    outcome
}

// The class data of a Class; aborts for anything else.
fn class_data(class: Value) -> *const ClassData {
    if !crate::object::has_object_type(class, &[crate::object::CLASS]) {
        crate::abort();
    }
    nat_rust_class_data(class)
}

crate::rust_method::rust_method!(nat_rust_class_new, |env, class_class, args, _, block| {
    let superclass = if args.len() > 0 { args.get(0) } else { crate::top_level_constant(env, c"Object")? };
    let superclass = validate_superclass(env, superclass, class_class)?;
    let class = construct_class(class_class)?;
    initialize_subclass(class, superclass, &[], 0, None)?;
    notify_inherited(env, superclass, class)?;
    module_object::initialize(class, block)
});
crate::rust_method::rust_method!(nat_rust_class_superclass_method, |env, class, _, _, _| class_superclass(env, class));
crate::rust_method::rust_method!(nat_rust_class_subclasses_method, |_, class, _, _, _| {
    let (array, result) = crate::object::Gc::<crate::array_object::ArrayObject>::create(0)?;
    SUBCLASSES.with_ref(|classes| {
        if let Some(subclasses) = classes.get(&class.to_bits()) {
            for subclass in subclasses.iter().rev() {
                array.push(*subclass);
            }
        }
    });
    Ok(result)
});

crate::rust_method::rust_method!(nat_rust_module_descendants, |_, root, _, _, _| {
    let (array, result) = crate::object::Gc::<crate::array_object::ArrayObject>::create(0)?;
    let lock = crate::gc::GcLock::new();
    SUBCLASSES.with_ref(|classes| {
        // Multiple mixin paths can reach the same owner. Visit it once,
        // without invoking Ruby equality or recursing down deep class trees.
        let mut seen = BTreeSet::new();
        seen.insert(root.to_bits());
        let mut pending = alloc::vec![root];
        while let Some(parent) = pending.pop() {
            let mut add = |child: Value| {
                if seen.insert(child.to_bits()) {
                    array.push(child);
                    pending.push(child);
                }
            };
            if crate::object::type_of(parent) == crate::object::MODULE {
                module_object::ModuleRef::expect(parent).each_includer(&lock, add);
            } else if let Some(subclasses) = classes.get(&parent.to_bits()) {
                for &child in subclasses {
                    add(child);
                }
            }
        }
    });
    Ok(result)
});

crate::rust_method::rust_method!(nat_rust_class_attached_object, |env, class, _, _, _| {
    use crate::errors::{raise, Part};
    let (singleton, _, attached) = class_kind(class);
    if !singleton || attached.is_null() {
        return raise(env, c"TypeError", &[Part::Text(b"'"), Part::Inspect(class), Part::Text(b"' is not a singleton class")]);
    }
    Ok(Value::from_bits(attached as u64))
});

crate::rust_method::rust_method!(nat_rust_class_singleton_class_p, |_, class, _, _, _| {
    Ok(Value::from_bool(unsafe { (*class_data(class)).singleton }))
});

fn uninitialized_class(env: crate::env::EnvRef) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"uninitialized class")]);
    outcome
}

fn class_initialization_error(env: crate::env::EnvRef, superclass: Value, error: ClassInitializationError) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = match error {
        ClassInitializationError::NonClassSuperclass => {
            let parts = [
                Part::Text(b"superclass must be an instance of Class (given an instance of "),
                Part::ClassOf(superclass),
                Part::Text(b")"),
            ];
            raise(env, c"TypeError", &parts)
        }
        ClassInitializationError::ClassSuperclass => raise(env, c"TypeError", &[Part::Text(b"can't make subclass of Class")]),
        ClassInitializationError::SingletonSuperclass => raise(env, c"TypeError", &[Part::Text(b"can't make subclass of singleton class")]),
    };
    outcome
}

#[repr(C)]
pub(crate) struct ClassObject {
    module: crate::module_object::ModuleObject,
    class: ClassData,
}

unsafe impl crate::object::ObjectType for ClassObject {
    const TYPE: c_int = crate::object::CLASS;
}

const _: () = assert!(core::mem::offset_of!(ClassObject, class) == 176);
const _: () = assert!(core::mem::size_of::<ClassObject>() == 200);

pub(crate) fn nat_rust_class_data(class: Value) -> *const ClassData {
    let Some(object) = crate::object::Gc::<ClassObject>::from_value_of_types(class, &[crate::object::CLASS]) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).class) as *const ClassData }
}

fn nat_rust_read_superclass_data(superclass: Value) -> *const ClassData {
    if crate::object::type_of(superclass) == crate::object::CLASS {
        nat_rust_class_data(superclass)
    } else {
        core::ptr::null()
    }
}

/// The instance type a class allocates, as an `ObjectType` number.
pub(crate) fn object_type_slot(class: Value) -> *mut c_int {
    unsafe { core::ptr::addr_of!((*nat_rust_class_data(class)).object_type).cast_mut() }
}

pub(crate) fn set_c_extension_allocator(class: Value, hook: *const c_void) {
    let _lock = crate::gc::GcLock::new();
    unsafe { core::ptr::addr_of_mut!((*nat_rust_class_data(class).cast_mut()).allocation_hook).write(hook.cast_mut()) };
}

pub(crate) fn c_extension_allocator(class: Value) -> *const c_void {
    let _lock = crate::gc::GcLock::new();
    let mut module = Some(crate::module_object::ModuleRef::expect(class));
    while let Some(ancestor) = module {
        if crate::object::type_of(ancestor.value()) == crate::object::CLASS && !ancestor.is_iclass() {
            let hook = unsafe { (*nat_rust_class_data(ancestor.value())).allocation_hook };
            if !hook.is_null() {
                return hook;
            }
        }
        module = ancestor.next_ancestor();
    }
    ptr::null()
}

/// A class's singleton and IClass flags, and the object a singleton class
/// is attached to.
pub(crate) fn class_kind(class: Value) -> (bool, bool, *mut c_void) {
    let data = unsafe { &*nat_rust_class_data(class) };
    (data.singleton, data.iclass, data.attached_object)
}

/// Marks `class` as the singleton class attached to `object`.
pub(crate) fn attach_singleton(class: Value, object: Value) {
    let data = nat_rust_class_data(class).cast_mut();
    unsafe {
        (*data).singleton = true;
        (*data).attached_object = object.to_bits() as *mut c_void;
    }
}

const CLASS_SIZE: usize = core::mem::size_of::<ClassObject>();

// The class data of a Class; aborts for anything else.
fn class_data_mut(class: Value) -> *mut ClassData {
    let Some(object) = crate::object::Gc::<ClassObject>::from_value_of_types(class, &[crate::object::CLASS]) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).class) as *mut ClassData }
}

/// A new class cell of class `metaclass`, not yet a subclass of anything.
pub(crate) fn create_class(metaclass: *mut c_void) -> RubyResult<Value> {
    create_class_cell(metaclass, CLASS_SIZE)
}

fn create_class_cell(metaclass: *mut c_void, size: usize) -> RubyResult<Value> {
    let class = crate::module_object::allocate_module_cell(metaclass, crate::object::CLASS, size)?;
    unsafe { class_data_mut(class).write(ClassData::new(crate::object::OBJECT)) };
    Ok(class)
}

pub(crate) fn copy_class(_env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    crate::module_object::copy_module_cell(source, CLASS_SIZE).map(|copy| {
        let source = unsafe { &*nat_rust_class_data(source) };
        // A singleton clone acquires its attachment when installed on its new owner.
        let data = ClassData { singleton: source.singleton, initialized: source.initialized, ..ClassData::new(source.object_type) };
        unsafe { class_data_mut(copy).write(data) };
        if !source.singleton && source.initialized {
            if let Some(parent) = superclass(copy) {
                register_subclass(parent, copy);
            }
        }
        copy
    })
}

/// Class.allocate.
pub(crate) fn construct_class(klass: Value) -> RubyResult<Value> {
    create_class(klass.to_bits() as *mut c_void)
}

/// Calls `parent.inherited(class)`, as Ruby does for every new subclass.
pub(crate) fn notify_inherited(env: crate::env::EnvRef, parent: Value, class: Value) -> RubyResult<()> {
    crate::send_with_arguments(env, parent, c"inherited", &[class]).map(|_| ())
}

// Class#inherited: the default hook does nothing.
crate::rust_method::rust_method!(nat_rust_class_inherited, |_, _, _, _, _| Ok(Value::NIL));

/// The class's superclass (skipping proxies), or nil.
pub(crate) fn class_superclass(env: crate::env::EnvRef, class: Value) -> RubyResult<Value> {
    if !unsafe { (*class_data(class)).initialized } {
        return uninitialized_class(env);
    }
    let _lock = crate::gc::GcLock::new();
    Ok(superclass(class).unwrap_or(Value::NIL))
}

fn superclass(class: Value) -> Option<Value> {
    let mut parent = crate::module_object::ModuleRef::expect(class).next_ancestor();
    while let Some(module) = parent {
        if !module.is_iclass() {
            return Some(module.value());
        }
        parent = module.next_ancestor();
    }
    None
}

/// A proxy class (iclass) that puts `wrapped`'s methods in an ancestor chain
/// before `superclass`. `includer` is null for a prepend origin.
pub(crate) fn create_iclass(wrapped: *mut c_void, superclass: *mut c_void, includer: *mut c_void) -> RubyResult<*mut c_void> {
    const ICLASS_SIZE: usize = core::mem::size_of::<crate::iclass_object::IClassObject>();
    let _lock = crate::gc::GcLock::new();
    // Startup creates iclasses before Class exists.
    let metaclass = crate::global_env::global_env().class(crate::object::BuiltinClass::Class);
    let iclass = create_class_cell(metaclass, ICLASS_SIZE)?;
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
    crate::object::set_class_pointer(class, metaclass);
    mark_class_initialized(class, object_type);
    crate::module_object::set_module_name(class.to_bits() as *mut c_void, name);
}

/// Makes `class` a subclass of `parent` named `name`, without the checks
/// `Class.new` does.
pub(crate) fn initialize_named_subclass(class: Value, parent: Value, name: &core::ffi::CStr) -> RubyResult<Value> {
    initialize_subclass(class, parent, name.to_bytes(), 0, None)
}

/// Marks whether the class is a singleton class. NilClass, TrueClass, and
/// FalseClass are created as ordinary classes.
pub(crate) fn set_singleton_flag(class: Value, singleton: bool) {
    unsafe { (*class_data_mut(class)).singleton = singleton };
}
