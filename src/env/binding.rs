use super::*;

crate::rust_method::rust_method!(nat_rust_binding_source_location, |_, binding, _, _, _| {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    let (file, line) = env_location(binding_frame(binding));
    let length = if file.is_null() { 0 } else { unsafe { strlen(file) } };
    let bytes = if file.is_null() { b"".as_ptr() } else { file.cast::<u8>() };
    let path = unsafe { crate::string_object::string_from_bytes(bytes, length, crate::encoding::nat_rust_undump_utf8_encoding()) }?;
    let (handle, result) = Gc::<ArrayObject>::create(2)?;
    let _lock = crate::gc::GcLock::new();
    handle.push(path);
    handle.push(Value::from_fixnum(line as i64));
    Ok(result)
});

const BINDING: core::ffi::c_int = 3;

#[repr(C)]
struct BindingObject {
    base: crate::object::RObject,
    frame: EnvRef,
    receiver: Value,
}

unsafe impl crate::object::ObjectType for BindingObject {
    const TYPE: core::ffi::c_int = BINDING;
}

pub(crate) fn is_binding(value: Value) -> bool {
    crate::object::type_of(value) == BINDING
}

fn binding_object(value: Value) -> *mut BindingObject {
    Gc::<BindingObject>::from_value_of_types(value, &[BINDING]).unwrap_or_else(|| crate::abort()).as_ptr()
}

fn binding_frame(value: Value) -> EnvRef {
    unsafe { (*binding_object(value)).frame }
}

fn allocate_binding(frame: EnvRef, receiver: Value) -> RubyResult<Value> {
    let klass = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Binding);
    let cell = crate::object::allocate_object(klass, BINDING, core::mem::size_of::<BindingObject>())?;
    let object = cell.cast::<BindingObject>();
    unsafe {
        (*object).frame = frame;
        (*object).receiver = receiver;
    }
    Ok(Value::from_bits(cell as u64))
}

pub(crate) fn new_binding(env: EnvRef, receiver: Value) -> RubyResult<Value> {
    allocate_binding(nat_rust_copy_env(env), receiver)
}

// String eval shares the caller's locals, but gets a fresh receiver and
// lexical scope. Keep the caller frame unchanged even if compilation fails.
pub(crate) fn eval_string(env: EnvRef, receiver: Value, owner: Value, args: crate::rust_method::MethodArgs<'_>) -> RubyResult<Value> {
    let frame = nat_rust_copy_env(caller_or_self(env));
    let scope = crate::lexical_scope::allocate_lexical_scope(env_lexical_scope(frame), owner.to_bits() as *mut c_void);
    set_env_lexical_scope(frame, Some(scope));
    let binding = allocate_binding(frame, receiver)?;
    let argv = [args.get(0), args.get(1), args.get(2)];
    crate::send_with_arguments(env, binding, c"eval", &argv[..args.len()])
}

pub(crate) fn copy_binding(_: EnvRef, source: Value) -> RubyResult<Value> {
    let object = binding_object(source);
    let copy = unsafe { allocate_binding((*object).frame, (*object).receiver) }?;
    crate::object::copy_object_header(copy, source);
    Ok(copy)
}

/// # Safety
/// The collector provides a live Binding and visitor.
pub(crate) unsafe fn trace_binding_payload(object: *const c_void, visitor: *mut c_void) {
    let binding = object.cast::<BindingObject>();
    unsafe {
        nat_rust_visit_cell(visitor, (*binding).frame.as_void());
        nat_rust_visit_value(visitor, (*binding).receiver);
    }
}

/// # Safety
/// Names are emitted as a permanent string in the compiled unit, in slot order.
#[no_mangle]
unsafe extern "C" fn nat_llvm_local_names(env: EnvRef, names: *const u8, len: usize) {
    if let Some(vars) = unsafe { (*nat_rust_env_references(env)).vars } {
        unsafe { (*vars.as_ptr()).names = core::slice::from_raw_parts(names, len) };
    }
}

fn names(env: EnvRef) -> &'static [u8] {
    unsafe { (*nat_rust_env_references(env)).vars.map_or(&[], |v| (*v.as_ptr()).names) }
}

// As in llvm_outer, a block's callback frame sits between Ruby scopes.
fn scopes(env: EnvRef) -> impl Iterator<Item = EnvRef> {
    core::iter::successors(Some(env), |&frame| env_outer(frame).and_then(env_outer))
}

// A new eval scope shares the binding's existing slots but owns additions.
// A dup made before the addition continues to point to the previous scope.
fn extend_scope(parent: EnvRef) -> EnvRef {
    let callback = nat_rust_allocate_env(Some(parent));
    let frame = nat_rust_copy_env(parent);
    unsafe {
        let refs = &mut *nat_rust_env_references(frame);
        refs.outer = Some(callback);
        refs.vars = None;
    }
    frame
}

fn numbered_parameter(name: &[u8]) -> bool {
    matches!(name, [b'_', b'1'..=b'9'])
}

fn local_name(env: EnvRef, value: Value) -> RubyResult<crate::symbol_object::SymbolRef> {
    let name = crate::module_object::symbol_ref_argument(env, value)?;
    if numbered_parameter(name.name()) {
        use crate::errors::Part;
        return crate::errors::raise_name_error(
            env,
            name.value(),
            &[Part::Text(b"numbered parameter '"), Part::Text(name.name()), Part::Text(b"' is not a local variable")],
        );
    }
    Ok(name)
}

fn implicit_parameter(env: EnvRef, binding: Value, value: Value, defined: bool) -> RubyResult<Value> {
    use crate::errors::Part;
    let name = crate::module_object::symbol_ref_argument(env, value)?;
    if name.name() != b"it" && !numbered_parameter(name.name()) {
        return crate::errors::raise_name_error(
            env,
            name.value(),
            &[Part::Text(b"'"), Part::Text(name.name()), Part::Text(b"' is not an implicit parameter")],
        );
    }
    let frame = binding_frame(binding);
    let index = names(frame).split(|&b| b == b'\n').position(|slot| slot.strip_prefix(b":") == Some(name.name()));
    if defined {
        return Ok(Value::from_bool(index.is_some()));
    }
    if let Some(index) = index {
        return Ok(env_variable(frame, index));
    }
    crate::errors::raise_name_error(
        env,
        name.value(),
        &[Part::Text(b"implicit parameter '"), Part::Text(name.name()), Part::Text(b"' is not defined for this binding")],
    )
}

crate::rust_method::rust_method!(nat_rust_binding_implicit_get, |env, binding, args, _, _| {
    implicit_parameter(env, binding, args.get(0), false)
});

crate::rust_method::rust_method!(nat_rust_binding_implicit_defined, |env, binding, args, _, _| {
    implicit_parameter(env, binding, args.get(0), true)
});

crate::rust_method::rust_method!(nat_rust_binding_implicit_parameters, |_, binding, _, _, _| {
    let (array, result) = Gc::<ArrayObject>::create(0)?;
    for name in names(binding_frame(binding)).split(|&b| b == b'\n').filter_map(|slot| slot.strip_prefix(b":")) {
        array.push(crate::symbol_object::intern_method_name(name)?);
    }
    Ok(result)
});

pub(crate) fn local_slot(frame: EnvRef, name: &[u8]) -> Option<(EnvRef, usize)> {
    for scope in scopes(frame) {
        if let Some(index) = names(scope).split(|&b| b == b'\n').position(|n| !n.is_empty() && n == name) {
            return Some((scope, index));
        }
    }
    None
}

fn local_variables(frame: EnvRef) -> RubyResult<Value> {
    let (array, result) = Gc::<ArrayObject>::create(0)?;
    for scope in scopes(frame) {
        for name in names(scope).split(|&b| b == b'\n').filter(|n| !n.is_empty() && !n.starts_with(b":")) {
            let symbol = crate::symbol_object::intern_method_name(name)?;
            if !(0..array.len()).any(|i| array.get(i).is_some_and(|item| item.to_bits() == symbol.to_bits())) {
                array.push(symbol);
            }
        }
    }
    Ok(result)
}

crate::rust_method::rust_method!(nat_rust_binding_receiver, |_, binding, _, _, _| { Ok(unsafe { (*binding_object(binding)).receiver }) });

crate::rust_method::rust_method!(nat_rust_kernel_locals, |env, _, _, _, _| { local_variables(caller_or_self(env)) });

crate::rust_method::rust_method!(nat_rust_binding_locals, |_, binding, _, _, _| { local_variables(binding_frame(binding)) });

crate::rust_method::rust_method!(nat_rust_binding_layout, |_, binding, _, _, _| {
    let (array, result) = Gc::<ArrayObject>::create(0)?;
    for scope in scopes(binding_frame(binding)) {
        array.push(crate::string_object::string_from_slice(names(scope), crate::string_object::utf8_encoding())?);
    }
    Ok(result)
});

crate::rust_method::rust_method!(nat_rust_binding_defined, |env, binding, args, _, _| {
    let name = local_name(env, args.get(0))?;
    Ok(Value::from_bool(local_slot(binding_frame(binding), name.name()).is_some()))
});

crate::rust_method::rust_method!(nat_rust_binding_get, |env, binding, args, _, _| {
    let name = local_name(env, args.get(0))?;
    let Some((scope, index)) = local_slot(binding_frame(binding), name.name()) else {
        use crate::errors::Part;
        return crate::errors::raise_name_error(
            env,
            name.value(),
            &[Part::Text(b"local variable '"), Part::Text(name.name()), Part::Text(b"' is not defined for this binding")],
        );
    };
    Ok(env_variable(scope, index))
});

crate::rust_method::rust_method!(nat_rust_binding_set, |env, binding, args, _, _| {
    let name = local_name(env, args.get(0))?;
    let value = args.get(1);
    let frame = binding_frame(binding);
    if let Some((scope, index)) = local_slot(frame, name.name()) {
        set_env_variable(scope, index, value);
    } else {
        if !crate::symbol_object::is_local_name(name.value()) {
            return crate::errors::raise_name_error(env, name.value(), &[crate::errors::Part::Text(b"invalid local variable name")]);
        }
        let scope = extend_scope(frame);
        set_env_variable(scope, 0, value);
        unsafe {
            nat_llvm_local_names(scope, name.name().as_ptr(), name.name().len());
            (*binding_object(binding)).frame = scope;
        }
    }
    Ok(value)
});

/// A literal eval has a known body but an unknown local layout. Add only
/// names missing from the binding, preserving existing shared cells.
pub(crate) fn literal_eval_frame(binding: Value, locals: &'static [u8]) -> (EnvRef, Value) {
    let mut parent = binding_frame(binding);
    for name in locals.split(|&byte| byte == b'\n').filter(|name| !name.is_empty()) {
        if local_slot(parent, name).is_none() {
            let scope = extend_scope(parent);
            set_env_variable(scope, 0, Value::NIL);
            unsafe { nat_llvm_local_names(scope, name.as_ptr(), name.len()) };
            parent = scope;
        }
    }
    let object = binding_object(binding);
    unsafe { (*object).frame = parent };
    (extend_scope(parent), unsafe { (*object).receiver })
}

// Eval libraries can install methods or return blocks. Their code and literal
// tables must stay mapped after the initiating Binding#eval returns.
crate::rust_method::rust_method!(nat_rust_binding_run, |env, binding, args, _, _| {
    use crate::errors::{raise, Part};
    extern "C" {
        fn dlopen(path: *const c_char, flags: core::ffi::c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }
    let path = crate::value::coerce_value(env, args.get(0), crate::value::ValueConversion::String)?;
    let mut bytes = crate::string_object::string_to_vec(path.to_bits() as *mut c_void);
    bytes.push(0);
    let handle = unsafe { dlopen(bytes.as_ptr().cast(), 2) }; // RTLD_NOW
    let entry = if handle.is_null() { null_mut() } else { unsafe { dlsym(handle, c"nat_eval_binding".as_ptr()) } };
    if entry.is_null() {
        let error = unsafe { dlerror() };
        let message = if error.is_null() { c"could not load eval library" } else { unsafe { core::ffi::CStr::from_ptr(error) } };
        return raise(env, c"LoadError", &[Part::CText(message)]);
    }
    let run: unsafe extern "C" fn(EnvRef, Value, &mut u64) -> Status = unsafe { core::mem::transmute(entry) };
    let object = binding_object(binding);
    let frame = extend_scope(binding_frame(binding));
    if args.get(1).is_truthy() {
        unsafe { (*object).frame = frame };
    }
    set_env_caller(frame, Some(env));
    let mut payload = 0;
    let status = unsafe { run(frame, (*object).receiver, &mut payload) };
    set_env_caller(frame, None);
    crate::read_value_outcome(status, payload)
});
