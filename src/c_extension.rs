// Bridge from Ruby's checked calling convention to C-extension callbacks.
use core::ffi::{c_char, c_int, c_long, c_void, CStr};

use crate::{env::EnvRef, errors::Part, Status, Value};

extern "C" {
    pub(crate) fn nat_c_extension_drop_data(data: *mut c_void);
    pub(crate) fn nat_c_extension_trace_data(data: *mut c_void, visitor: *mut c_void);
    fn nat_cext_visit_hash_entry(key: Value, value: Value, context: *mut c_void, payload: &mut u64) -> Status;
    fn nat_c_extension_invoke(
        env: EnvRef,
        function: *const c_void,
        arity: c_int,
        receiver: Value,
        argc: usize,
        argv: *const Value,
        keywords: bool,
        payload: &mut u64,
    ) -> Status;
}

unsafe extern "C" fn call_extension_method(
    env: EnvRef,
    receiver: Value,
    args: *mut c_void,
    _: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let method = crate::env::nat_rust_env_current_method(Some(env)).unwrap_or_else(|| crate::abort());
    let arity = crate::method::method_arity(method);
    let args = unsafe { crate::args::frame(args) };
    if arity >= 0 {
        let expected = arity as usize;
        if let Err(error) = crate::args::check_argc(env, args.count(), expected, expected, 0, &|_| unreachable!()) {
            return crate::write_value_outcome(Err(error), payload);
        }
    }

    // A nested call can move the fiber's argument stack.
    let values: alloc::vec::Vec<Value> = (0..args.count()).map(|index| args.value(index)).collect();
    unsafe {
        nat_c_extension_invoke(
            env,
            crate::method::native_function(method),
            arity,
            receiver,
            values.len(),
            values.as_ptr(),
            args.window().2,
            payload,
        )
    }
}

#[no_mangle]
extern "C" fn nat_cext_check_interrupts(env: EnvRef, payload: &mut u64) -> Status {
    crate::write_value_outcome(
        crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::Blocking),
        payload,
    )
}

pub(crate) fn same_method(left: crate::method::MethodRef, right: crate::method::MethodRef) -> bool {
    use crate::method::{method_arity, method_entry, native_function};
    let entry = call_extension_method as *const c_void;
    method_entry(left) == entry
        && method_entry(right) == entry
        && native_function(left) == native_function(right)
        && method_arity(left) == method_arity(right)
}

#[no_mangle]
unsafe extern "C" fn nat_c_extension_define_method(
    env: EnvRef,
    owner: Value,
    name: *const c_char,
    function: *const c_void,
    arity: c_int,
    visibility: u32,
    singleton: bool,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        if !(-1..=8).contains(&arity) {
            return crate::errors::raise(env, c"ArgumentError", &[Part::Text(b"unsupported C extension method arity")]);
        }
        let owner = if singleton { crate::object::singleton_class(env, owner)? } else { owner };
        let name = crate::value::intern_method_name(unsafe { CStr::from_ptr(name) })?;
        unsafe {
            crate::module_object::nat_rust_define_native_method(
                env,
                owner,
                name.to_bits() as *mut c_void,
                None,
                function,
                arity,
                visibility,
                core::ptr::null(),
                Some(call_extension_method),
            )
        }
    })();
    crate::write_value_outcome(outcome, payload)
}

#[no_mangle]
unsafe extern "C" fn nat_c_extension_send(
    env: EnvRef,
    receiver: Value,
    name: Value,
    count: usize,
    values: *const Value,
    keywords: bool,
    payload: &mut u64,
) -> Status {
    let values = if count == 0 { &[] } else { unsafe { core::slice::from_raw_parts(values, count) } };
    let args = match crate::args::Args::push_values(values, keywords) {
        Ok(args) => args,
        Err(error) => return crate::write_value_outcome(Err(error), payload),
    };
    crate::write_value_outcome(
        crate::value::forward_send(env, receiver, crate::symbol_object::SymbolRef::expect(name), &args, None, false),
        payload,
    )
}

extern "C" {
    fn nat_cext_invoke_block(
        env: EnvRef,
        function: *const c_void,
        data: Value,
        count: usize,
        values: *const Value,
        block_argument: Value,
        payload: &mut u64,
    ) -> Status;
}

unsafe extern "C" fn call_extension_block(
    env: EnvRef,
    _: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let address = crate::block::closure_value(env, 0).as_fixnum().unwrap_or_else(|| crate::abort());
    let data = crate::block::closure_value(env, 1);
    let args = unsafe { crate::args::frame(args) };
    // A Ruby call from the extension can relocate the fiber's argument stack.
    let values: alloc::vec::Vec<Value> = (0..args.count()).map(|index| args.value(index)).collect();
    let block_argument = if let Some(block) = block {
        match crate::proc_object::proc_from_block(Some(block), false) {
            Ok(proc) => proc,
            Err(error) => return crate::write_value_outcome(Err(error), payload),
        }
    } else {
        Value::NIL
    };
    unsafe { nat_cext_invoke_block(env, address as *const c_void, data, values.len(), values.as_ptr(), block_argument, payload) }
}

#[no_mangle]
unsafe extern "C" fn nat_cext_block_call(
    env: EnvRef,
    receiver: Value,
    method: Value,
    count: usize,
    values: *const Value,
    function: *const c_void,
    data: Value,
    keywords: bool,
    payload: &mut u64,
) -> Status {
    let values = if count == 0 { &[] } else { unsafe { core::slice::from_raw_parts(values, count) } };
    let args = match crate::args::Args::push_values(values, keywords) {
        Ok(args) => args,
        Err(error) => return crate::write_value_outcome(Err(error), payload),
    };
    let method = crate::symbol_object::SymbolRef::expect(method);
    if function.is_null() {
        let block = crate::env::method_block(env);
        return crate::write_value_outcome(crate::value::forward_send(env, receiver, method, &args, block, false), payload);
    }
    let closure = crate::block::closure_env(&[Value::from_fixnum(function as usize as i64), data]);
    let block = Some(unsafe { crate::block::checked_block(receiver, closure, call_extension_block, -1, core::ptr::null()) });
    crate::block::with_break_target(block, payload, |payload| {
        crate::write_value_outcome(crate::value::forward_send(env, receiver, method, &args, block, false), payload)
    })
}

#[no_mangle]
extern "C" fn nat_cext_iter_break(env: EnvRef, value: Value, payload: &mut u64) -> Status {
    let target = crate::env::current_block(env).map_or(0, crate::block::break_target);
    let result = if target == 0 {
        crate::exception_object::local_jump_error(env, value, false)
    } else {
        Err(crate::throw_catch_exception::jump(target, value, false))
    };
    crate::write_value_outcome(result, payload)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_check_funcall(
    env: EnvRef,
    receiver: Value,
    method: Value,
    count: usize,
    values: *const Value,
    payload: &mut u64,
) -> Status {
    let values = if count == 0 { &[] } else { unsafe { core::slice::from_raw_parts(values, count) } };
    let result = crate::value::call_optional_method(env, receiver, method, values).map(|value| value.unwrap_or(Value::from_bits(6)));
    crate::write_value_outcome(result, payload)
}

#[no_mangle]
unsafe extern "C" fn nat_c_extension_intern(name: *const c_char, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::value::intern_method_name(unsafe { CStr::from_ptr(name) }), payload)
}

#[no_mangle]
extern "C" fn rb_id2name(id: Value) -> *const c_char {
    crate::symbol_object::SymbolRef::from_value(id).map_or(core::ptr::null(), |symbol| symbol.name().as_ptr().cast())
}

pub(crate) fn allocate(env: EnvRef, klass: Value, hook: *const c_void) -> crate::RubyResult<Value> {
    let mut payload = 0;
    let status = unsafe { nat_c_extension_invoke(env, hook, 0, klass, 0, core::ptr::null(), false, &mut payload) };
    crate::read_value_outcome(status, payload)
}

#[no_mangle]
extern "C" fn nat_c_extension_set_allocator(env: EnvRef, klass: Value, hook: *const c_void, payload: &mut u64) -> Status {
    let result = crate::ext::native_data_class(env, klass).map(|klass| {
        crate::class_object::set_c_extension_allocator(klass, hook);
        klass
    });
    crate::write_value_outcome(result, payload)
}

#[no_mangle]
extern "C" fn nat_c_extension_wrap_data(env: EnvRef, klass: Value, data: *mut c_void, payload: &mut u64) -> Status {
    let result = (|| {
        let klass = if klass.to_bits() == 0 { crate::top_level_constant(env, c"Object")? } else { klass };
        let _lock = crate::gc::GcLock::new();
        let value = crate::void_p_object::allocate_void_p(klass.to_bits() as *mut c_void, data)?;
        crate::void_p_object::nat_rust_set_native_data(value, data, Some(nat_c_extension_drop_data));
        Ok(value)
    })();
    crate::write_value_outcome(result, payload)
}

#[no_mangle]
extern "C" fn nat_c_extension_data(value: Value) -> *mut c_void {
    crate::void_p_object::traced_native_data(value)
}

type VmExitCallback = unsafe extern "C" fn(*mut c_void);
static VM_EXIT_CALLBACKS: crate::gc::GcCell<alloc::vec::Vec<VmExitCallback>> = crate::gc::GcCell::new(alloc::vec::Vec::new());

#[no_mangle]
extern "C" fn ruby_vm_at_exit(callback: VmExitCallback) {
    VM_EXIT_CALLBACKS.with(|callbacks| callbacks.push(callback));
}

pub(crate) fn run_vm_exit_callbacks() {
    // Natalie has one VM. Give callbacks a stable opaque identity after Ruby shutdown.
    static VM: u8 = 0;
    while let Some(callback) = VM_EXIT_CALLBACKS.with(|callbacks| callbacks.pop()) {
        unsafe { callback(core::ptr::addr_of!(VM).cast_mut().cast()) };
    }
}

static ROOTS: crate::gc::GcCell<alloc::vec::Vec<*const Value>> = crate::gc::GcCell::new(alloc::vec::Vec::new());
static MARK_OBJECTS: crate::gc::GcCell<alloc::vec::Vec<Value>> = crate::gc::GcCell::new(alloc::vec::Vec::new());

#[no_mangle]
extern "C" fn rb_gc_register_mark_object(value: Value) {
    MARK_OBJECTS.with(|values| {
        if !values.iter().any(|item| item.to_bits() == value.to_bits()) {
            values.push(value);
        }
    });
}

#[no_mangle]
extern "C" fn rb_gc_register_address(root: *const Value) {
    ROOTS.with(|roots| {
        if !roots.contains(&root) {
            roots.push(root);
        }
    });
}

#[no_mangle]
extern "C" fn rb_gc_unregister_address(root: *const Value) {
    ROOTS.with(|roots| {
        if let Some(index) = roots.iter().position(|&registered| registered == root) {
            roots.swap_remove(index);
        }
    });
}

/// The heap lock is held. Registered addresses stay valid until unregistered.
pub(crate) unsafe fn trace_roots(visitor: *mut c_void) {
    ROOTS.with_ref(|roots| {
        for &root in roots {
            unsafe { crate::nat_rust_visit_value(visitor, root.read()) };
        }
    });
    MARK_OBJECTS.with_ref(|values| {
        for &value in values {
            unsafe { crate::nat_rust_visit_value(visitor, value) };
        }
    });
}

#[no_mangle]
extern "C" fn nat_cext_current_method(env: EnvRef, payload: &mut u64) -> Status {
    let result = crate::env::nat_rust_env_current_method(Some(env)).map_or(Ok(Value::NIL), crate::method::nat_rust_method_symbol);
    crate::write_value_outcome(result, payload)
}

#[no_mangle]
extern "C" fn nat_cext_block_proc(env: EnvRef, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::proc_object::proc_from_block(crate::env::method_block(env), false), payload)
}

#[no_mangle]
extern "C" fn nat_cext_block_given(env: EnvRef) -> c_int {
    i32::from(crate::env::method_block(env).is_some())
}

unsafe extern "C" {
    fn nat_c_extension_env() -> EnvRef;
}

#[no_mangle]
extern "C" fn rb_backref_get() -> Value {
    crate::env::last_match(unsafe { nat_c_extension_env() })
}

#[no_mangle]
extern "C" fn rb_backref_set(value: Value) {
    crate::env::set_last_match(unsafe { nat_c_extension_env() }, value);
}

#[no_mangle]
extern "C" fn rb_copy_generic_ivar(destination: Value, source: Value) {
    crate::object::nat_rust_copy_instance_variables(source, destination, &mut 0);
}

#[no_mangle]
extern "C" fn nat_c_extension_prepare_raise(env: EnvRef, exception: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::env::raise_exception(env, exception), payload)
}

fn pointer(value: Value) -> *mut c_void {
    value.to_bits() as *mut c_void
}

#[no_mangle]
unsafe extern "C" fn nat_cext_core_class(env: EnvRef, name: *const c_char, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::top_level_constant(env, unsafe { CStr::from_ptr(name) }), payload)
}

#[no_mangle]
extern "C" fn nat_cext_define_type(env: EnvRef, parent: Value, name: Value, superclass: Value, module: bool, payload: &mut u64) -> Status {
    crate::write_value_outcome(
        crate::object::nat_rust_define_type(env, parent, parent, pointer(name), 2, superclass, module, !module),
        payload,
    )
}

#[no_mangle]
extern "C" fn nat_cext_alias(env: EnvRef, parent: Value, alias: Value, name: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::module_object::make_method_alias(env, parent, pointer(alias), pointer(name)), payload)
}

#[no_mangle]
extern "C" fn rb_type(value: Value) -> c_int {
    use crate::object::*;
    match type_of(value) {
        CLASS => 2,
        MODULE => 3,
        FLOAT => 4,
        STRING => 5,
        REGEXP => 6,
        ARRAY => 7,
        HASH => 8,
        INTEGER if value.as_fixnum().is_some() => 21,
        INTEGER => 10,
        FILE | IO => 11,
        PROC | crate::void_p_object::VOID_P => 12,
        COMPLEX => 14,
        RATIONAL => 15,
        _ if value.is_nil() => 17,
        _ if value.is_true() => 18,
        _ if value.is_boolean() => 19,
        SYMBOL => 20,
        _ if crate::object::value_is_a(
            value,
            crate::constant::own_constant_value(
                Value::from_bits(crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Object) as u64),
                b"Struct",
            )
            .unwrap_or(Value::NIL),
        ) =>
        {
            9
        }
        _ => 1,
    }
}

#[no_mangle]
extern "C" fn rb_obj_class(value: Value) -> Value {
    crate::object::real_class(value)
}

#[no_mangle]
extern "C" fn nat_c_dispatch_class(value: Value) -> Value {
    crate::object::singleton_or_class(value)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_obj_call_init(env: EnvRef, object: Value, argc: usize, argv: *const Value, payload: &mut u64) -> Status {
    let values = if argc == 0 { &[] } else { unsafe { core::slice::from_raw_parts(argv, argc) } };
    let outcome = (|| {
        let args = crate::args::Args::push_values(values, false)?;
        let name = crate::value::intern_method_name(c"initialize")?;
        crate::value::forward_send(env, object, crate::symbol_object::SymbolRef::expect(name), &args, crate::env::current_block(env), false)
    })();
    crate::write_value_outcome(outcome, payload)
}

#[no_mangle]
extern "C" fn nat_cext_range_endpoints(range: Value, first: &mut Value, last: &mut Value, exclusive: &mut bool) -> bool {
    if let Some((begin, end, excludes_end)) = crate::range_object::range_endpoints(range) {
        *first = begin;
        *last = end;
        *exclusive = excludes_end;
        true
    } else {
        false
    }
}

#[no_mangle]
unsafe extern "C" fn nat_cext_class_new_instance(
    env: EnvRef,
    klass: Value,
    argc: usize,
    argv: *const Value,
    keywords: bool,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        if crate::object::type_of(klass) != crate::object::CLASS {
            return crate::errors::raise(env, c"TypeError", &[Part::Text(b"expected a class")]);
        }
        let values = if argc == 0 { &[] } else { unsafe { core::slice::from_raw_parts(argv, argc) } };
        let args = crate::args::Args::push_values(values, keywords)?;
        let frame = crate::args::NativeArgs::borrowed(args.start(), args.len(), keywords);
        crate::object::nat_rust_object_new(env, klass, &frame, None)
    })();
    crate::write_value_outcome(outcome, payload)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_super(env: EnvRef, receiver: Value, argc: usize, argv: *const Value, payload: &mut u64) -> Status {
    let values = if argc == 0 { &[] } else { unsafe { core::slice::from_raw_parts(argv, argc) } };
    let args = match crate::args::Args::push_values(values, false) {
        Ok(args) => args,
        Err(exit) => return crate::write_value_outcome(Err(exit), payload),
    };
    let frame = crate::args::NativeArgs::borrowed(args.start(), args.len(), false);
    crate::llvm_runtime::call_super(env, receiver, &frame, crate::env::method_block(env), payload)
}

#[no_mangle]
extern "C" fn nat_cext_hash_lookup(env: EnvRef, hash: Value, key: Value, fallback: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::hash_object::table_lookup(env, hash, key, false).map(|value| value.unwrap_or(fallback)), payload)
}

#[no_mangle]
extern "C" fn nat_cext_global(env: EnvRef, name: Value, write: bool, value: Value, payload: &mut u64) -> Status {
    let result =
        if write { crate::global_env::write_global_variable(env, name, value) } else { crate::global_env::read_global_variable(env, name) };
    crate::write_value_outcome(result, payload)
}

#[no_mangle]
extern "C" fn nat_cext_string_reserve(value: Value, length: usize, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::string_object::reserve_string(value, length).map(|()| value), payload)
}

#[no_mangle]
extern "C" fn nat_cext_string_append(env: EnvRef, string: Value, suffix: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::string_object::append_string(env, pointer(string), pointer(suffix)).map(|()| string), payload)
}

#[no_mangle]
extern "C" fn nat_cext_string_replace(env: EnvRef, string: Value, replacement: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::string_object::nat_rust_replace_string_contents(env, pointer(string), pointer(replacement)), payload)
}

#[no_mangle]
extern "C" fn nat_cext_throw(env: EnvRef, tag: Value, value: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::kernel_module::nat_rust_kernel_throw(env, tag, value), payload)
}

#[no_mangle]
extern "C" fn nat_c_string_chilled(value: Value) -> c_int {
    i32::from(crate::string_object::string_is_chilled(pointer(value)))
}

#[no_mangle]
extern "C" fn nat_cext_string_modify(env: EnvRef, value: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::assert_not_frozen(env, value).map(|()| value), payload)
}

#[repr(C)]
struct CextIoEncoding {
    internal: *mut c_void,
    external: *mut c_void,
}

#[no_mangle]
extern "C" fn nat_cext_io_mode(
    env: EnvRef,
    mode: Value,
    kwargs: Value,
    oflags: &mut c_int,
    fmode: &mut c_int,
    encoding: &mut CextIoEncoding,
    payload: &mut u64,
) -> Status {
    let result = (|| {
        let kwargs = if kwargs.is_nil() { kwargs } else { crate::hash_object::copy_hash(env, kwargs)? };
        let mut options = crate::ioutil::empty_options();
        crate::ioutil::parse_stringio_options(env, mode, kwargs, &mut options)?;
        *oflags = options.flags;
        let mut flags = match options.flags & 3 {
            0 => 1,
            1 => 2,
            2 => 3,
            _ => return crate::errors::raise(env, c"ArgumentError", &[Part::Text(b"invalid access mode")]),
        };
        if options.flags & crate::ioutil::APPEND != 0 {
            flags |= 4;
        }
        if options.flags & crate::ioutil::TRUNCATE != 0 {
            flags |= 8;
        }
        if options.bom {
            flags |= 16;
        }
        *fmode = flags;
        encoding.external = options.external_encoding;
        encoding.internal = if options.internal_encoding.is_null() { encoding.external } else { options.internal_encoding };
        Ok(Value::from_bool(options.has_mode))
    })();
    crate::write_value_outcome(result, payload)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_io_print(
    env: EnvRef,
    receiver: Value,
    argc: usize,
    argv: *const Value,
    puts: bool,
    payload: &mut u64,
) -> Status {
    let values = if argc == 0 { &[] } else { unsafe { core::slice::from_raw_parts(argv, argc) } };
    let args = match crate::args::Args::push_values(values, false) {
        Ok(args) => args,
        Err(exit) => return crate::write_value_outcome(Err(exit), payload),
    };
    let frame = crate::args::NativeArgs::borrowed(args.start(), args.len(), false);
    let print = if puts { crate::io_object::nat_rust_io_puts } else { crate::io_object::nat_rust_io_print };
    unsafe { print(env, receiver, frame.as_ptr(), core::ptr::null(), None, payload) }
}

#[no_mangle]
extern "C" fn nat_cext_ivar(env: EnvRef, value: Value, name: Value, write: bool, contents: Value, payload: &mut u64) -> Status {
    let result = crate::instance_variables::access_native_ivar(env, value, pointer(name), write.then_some(contents));
    crate::write_value_outcome(result, payload)
}

#[no_mangle]
extern "C" fn rb_proc_arity(value: Value) -> c_int {
    crate::proc_object::proc_arity(value)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_call_proc(env: EnvRef, proc: Value, argc: usize, argv: *const Value, payload: &mut u64) -> Status {
    let values = if argc == 0 { &[] } else { unsafe { core::slice::from_raw_parts(argv, argc) } };
    crate::write_value_outcome(crate::proc_object::call_proc_values(env, proc, values), payload)
}

#[no_mangle]
extern "C" fn rb_obj_is_kind_of(value: Value, klass: Value) -> c_int {
    c_int::from(crate::object::value_is_a(value, klass))
}

#[no_mangle]
extern "C" fn rb_obj_frozen_p(value: Value) -> c_int {
    c_int::from(crate::object::value_is_frozen(value))
}

#[no_mangle]
extern "C" fn rb_obj_freeze(value: Value) -> Value {
    crate::object::nat_rust_freeze_value(value);
    value
}

#[no_mangle]
extern "C" fn nat_cext_integer(magnitude: u64, negative: bool, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::integer_methods::box_integer_magnitude(magnitude, negative), payload)
}

#[no_mangle]
extern "C" fn nat_cext_long(env: EnvRef, value: Value, number: &mut i64, payload: &mut u64) -> Status {
    crate::write_value_outcome(
        crate::integer_methods::integer_to_i64(env, value).map(|integer| {
            *number = integer;
            Value::NIL
        }),
        payload,
    )
}

#[no_mangle]
extern "C" fn nat_cext_to_int(env: EnvRef, value: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::value::coerce_value(env, value, crate::value::ValueConversion::Integer), payload)
}

#[no_mangle]
extern "C" fn nat_cext_unsigned_integer(env: EnvRef, value: Value, width: u32, number: &mut u64, payload: &mut u64) -> Status {
    crate::write_value_outcome(
        crate::integer_methods::integer_to_unsigned(env, value, width).map(|integer| {
            *number = integer;
            Value::NIL
        }),
        payload,
    )
}

#[no_mangle]
extern "C" fn nat_cext_integer_bits(value: Value) -> u32 {
    crate::integer_methods::magnitude_bits(value)
}

#[no_mangle]
extern "C" fn nat_cext_integer_magnitude_bit(value: Value, bit: u32) -> bool {
    crate::integer_methods::magnitude_bit(value, bit)
}

#[no_mangle]
extern "C" fn nat_cext_integer_negative(value: Value) -> bool {
    crate::integer_methods::compare_integers(value, Value::from_fixnum(0)) == core::cmp::Ordering::Less
}

#[no_mangle]
extern "C" fn nat_cext_big_to_string(env: EnvRef, value: Value, base: c_int, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::integer_methods::format_integer(env, value, base), payload)
}

#[no_mangle]
extern "C" fn nat_cext_fatal(exception: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(Err(crate::throw_catch_exception::fatal(exception)), payload)
}

#[no_mangle]
extern "C" fn nat_cext_integer_negative_power_of_two(value: Value) -> bool {
    if let Some(number) = value.as_fixnum() {
        return number < 0 && number.unsigned_abs().is_power_of_two();
    }
    crate::bignum::magnitude_bits(value).1
}

#[no_mangle]
extern "C" fn nat_cext_float(value: f64, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::float_object::box_float(value), payload)
}

#[no_mangle]
extern "C" fn rb_float_value(value: Value) -> f64 {
    crate::float_object::float_operand(value).unwrap_or_else(|| crate::abort())
}

#[no_mangle]
extern "C" fn nat_c_array_len(value: Value) -> usize {
    use crate::array_object::ArrayObject;
    crate::object::Gc::<ArrayObject>::from_value(value).unwrap_or_else(|| crate::abort()).len()
}

#[no_mangle]
extern "C" fn rb_array_const_ptr(value: Value) -> *const Value {
    use crate::array_object::ArrayObject;
    crate::object::Gc::<ArrayObject>::from_value(value).unwrap_or_else(|| crate::abort()).extension_elements()
}

#[no_mangle]
extern "C" fn nat_c_array_entry(value: Value, index: usize) -> Value {
    use crate::array_object::ArrayObject;
    crate::object::Gc::<ArrayObject>::from_value(value).unwrap_or_else(|| crate::abort()).get(index).unwrap_or(Value::NIL)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_array(length: usize, values: *const Value, payload: &mut u64) -> Status {
    use crate::array_object::ArrayObject;
    let values = if length == 0 { &[] } else { unsafe { core::slice::from_raw_parts(values, length) } };
    let outcome = crate::object::Gc::<ArrayObject>::create(length).map(|(array, value)| {
        let _lock = crate::gc::GcLock::new();
        for &element in values {
            array.push(element);
        }
        value
    });
    crate::write_value_outcome(outcome, payload)
}

#[no_mangle]
extern "C" fn nat_cext_hash(payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::hash_object::create_hash(), payload)
}

#[no_mangle]
extern "C" fn nat_cext_hash_copy(env: EnvRef, hash: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::hash_object::copy_hash(env, hash), payload)
}

#[no_mangle]
extern "C" fn nat_cext_array_with_capacity(capacity: usize, payload: &mut u64) -> Status {
    use crate::{array_object::ArrayObject, object::Gc};
    crate::write_value_outcome(Gc::<ArrayObject>::create(capacity).map(|(_, value)| value), payload)
}

#[no_mangle]
extern "C" fn nat_cext_array_push(array: Value, value: Value) {
    use crate::{array_object::ArrayObject, object::Gc};
    Gc::<ArrayObject>::from_value(array).unwrap_or_else(|| crate::abort()).push(value);
}

#[no_mangle]
extern "C" fn nat_cext_array_subseq(env: EnvRef, array: Value, start: c_long, length: c_long, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::array_object::extension_subseq(env, array, start as i64, length as i64), payload)
}

#[no_mangle]
extern "C" fn nat_cext_array_pop(env: EnvRef, array: Value, payload: &mut u64) -> Status {
    let result = crate::assert_not_frozen(env, array).and_then(|()| crate::array_object::take_at(env, array, -1));
    crate::write_value_outcome(result, payload)
}

#[no_mangle]
extern "C" fn nat_cext_array_delete_at(env: EnvRef, array: Value, index: c_long, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::array_object::take_at(env, array, index as i64), payload)
}

#[no_mangle]
extern "C" fn nat_cext_array_join(env: EnvRef, array: Value, separator: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::array_object::join_values(env, array, separator), payload)
}

#[no_mangle]
extern "C" fn rb_obj_is_proc(value: Value) -> Value {
    Value::from_bool(crate::proc_object::is_proc(value))
}

#[no_mangle]
extern "C" fn nat_c_hash_len(hash: Value) -> usize {
    crate::hash_object::hash_len(hash)
}

#[no_mangle]
extern "C" fn rb_ascii8bit_encindex() -> c_int {
    crate::string_object::encoding_number(crate::encoding::nat_rust_binary_encoding()) as c_int
}

#[no_mangle]
extern "C" fn rb_usascii_encindex() -> c_int {
    crate::string_object::encoding_number(crate::encoding::nat_rust_ascii_encoding()) as c_int
}

#[no_mangle]
extern "C" fn rb_utf8_encindex() -> c_int {
    crate::encoding::UTF_8 as c_int
}

#[no_mangle]
extern "C" fn rb_utf8_encoding() -> *mut c_void {
    crate::string_object::utf8_encoding()
}

#[no_mangle]
extern "C" fn rb_usascii_encoding() -> *mut c_void {
    crate::encoding::nat_rust_ascii_encoding()
}

#[no_mangle]
extern "C" fn rb_ascii8bit_encoding() -> *mut c_void {
    crate::encoding::nat_rust_binary_encoding()
}

#[no_mangle]
extern "C" fn rb_enc_from_index(index: c_int) -> *mut c_void {
    crate::encoding::nat_rust_encoding_object(index as usize)
}

#[no_mangle]
extern "C" fn rb_enc_name(encoding: *const c_void) -> *const c_char {
    crate::string_object::encoding_name(encoding.cast_mut()).as_ptr()
}

#[no_mangle]
extern "C" fn rb_enc_asciicompat(encoding: *const c_void) -> c_int {
    i32::from(crate::encoding::is_ascii_compatible(crate::string_object::encoding_number(encoding)))
}

#[no_mangle]
unsafe extern "C" fn rb_enc_mbcput(codepoint: u32, output: *mut u8, encoding: *const c_void) -> c_int {
    let mut bytes = [0; 16];
    let len = crate::encoding::encode(crate::string_object::encoding_number(encoding), i64::from(codepoint), &mut bytes);
    unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), output, len) };
    len as c_int
}

#[no_mangle]
unsafe extern "C" fn nat_cext_codepoint(
    env: EnvRef,
    start: *const u8,
    length: usize,
    encoding: *const c_void,
    char_length: &mut c_int,
    payload: &mut u64,
) -> Status {
    let bytes = unsafe { core::slice::from_raw_parts(start, length) };
    let number = crate::string_object::encoding_number(encoding);
    let (valid, size) = crate::encoding::next_char(number, bytes, length, &mut 0);
    if !valid {
        return crate::write_outcome(crate::errors::raise(env, c"ArgumentError", &[Part::Text(b"invalid byte sequence")]), payload);
    }
    *char_length = size as c_int;
    *payload = crate::encoding::decode(number, bytes, size) as u64;
    Status::Ok
}

#[no_mangle]
extern "C" fn rb_enc_str_asciicompat_p(value: Value) -> c_int {
    i32::from(crate::encoding::is_ascii_compatible(rb_encoding_get(value) as usize))
}

#[no_mangle]
extern "C" fn rb_encoding_get(value: Value) -> c_int {
    crate::string_object::string_encoding_index(pointer(value)) as c_int
}

#[no_mangle]
extern "C" fn nat_cext_encoding_get(env: EnvRef, value: Value) -> *mut c_void {
    crate::encoding::nat_rust_value_encoding(env, value)
}

#[no_mangle]
extern "C" fn nat_cext_encoding_index(encoding: *const c_void) -> c_int {
    crate::string_object::encoding_number(encoding) as c_int
}

#[no_mangle]
extern "C" fn nat_cext_onig_encoding(encoding: *const c_void) -> crate::onigmo::Onig {
    let number = crate::string_object::encoding_number(encoding);
    if number == 57 {
        crate::onigmo::big5()
    } else {
        crate::onigmo::onig_encoding(number)
    }
}

#[no_mangle]
extern "C" fn rb_enc_dummy_p(encoding: *const c_void) -> c_int {
    let number = crate::string_object::encoding_number(encoding);
    crate::encoding::nat_rust_encoding_property(number, crate::encoding::EncodingProperty::Dummy) as c_int
}

#[no_mangle]
extern "C" fn rb_enc_mbmaxlen(encoding: *const c_void) -> c_int {
    crate::onigmo::max_length(nat_cext_onig_encoding(encoding))
}

#[no_mangle]
unsafe extern "C" fn rb_enc_precise_mbclen(start: *const u8, end: *const u8, encoding: *const c_void) -> c_int {
    if start >= end {
        return -2;
    }
    let bytes = unsafe { core::slice::from_raw_parts(start, end.offset_from(start) as usize) };
    crate::onigmo::character_length(nat_cext_onig_encoding(encoding), bytes)
}

#[no_mangle]
unsafe extern "C" fn rb_enc_left_char_head(start: *const u8, position: *const u8, end: *const u8, encoding: *const c_void) -> *const u8 {
    if position <= start || position >= end {
        return position;
    }
    unsafe { crate::onigmo::left_char_head(nat_cext_onig_encoding(encoding), start, position, end) }
}

#[no_mangle]
extern "C" fn nat_cext_encoding_check(env: EnvRef, left: Value, right: Value, payload: &mut u64) -> Status {
    crate::write_outcome(crate::string_object::nat_rust_compatible_string_encoding(env, pointer(left), pointer(right)), payload)
}

#[no_mangle]
extern "C" fn nat_cext_require_asciicompat(env: EnvRef, value: Value, payload: &mut u64) -> Status {
    crate::write_outcome(crate::string_object::require_ascii_compatible(env, pointer(value)), payload)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_encoding_mbclen(bytes: *const u8, length: usize, encoding: *const c_void) -> usize {
    let bytes = unsafe { core::slice::from_raw_parts(bytes, length) };
    let number = crate::string_object::encoding_number(encoding);
    crate::encoding::next_char(number, bytes, length, &mut 0).1
}

#[no_mangle]
unsafe extern "C" fn nat_cext_encoding_strlen(bytes: *const u8, length: usize, encoding: *const c_void) -> usize {
    let bytes = unsafe { core::slice::from_raw_parts(bytes, length) };
    let number = crate::string_object::encoding_number(encoding);
    let mut offset = 0;
    let mut count = 0usize;
    while offset < length {
        crate::encoding::next_char(number, bytes, length, &mut offset);
        count = count.wrapping_add(1);
    }
    count
}

#[no_mangle]
unsafe extern "C" fn nat_cext_memsearch(needle: *const u8, needle_length: usize, haystack: *const u8, haystack_length: usize) -> isize {
    let needle = unsafe { core::slice::from_raw_parts(needle, needle_length) };
    let haystack = unsafe { core::slice::from_raw_parts(haystack, haystack_length) };
    crate::sys::find_bytes(haystack, needle).map_or(-1, |offset| offset as isize)
}

#[no_mangle]
extern "C" fn rb_enc_associate_index(value: Value, index: c_int) -> Value {
    let _lock = crate::gc::GcLock::new();
    crate::string_object::set_encoding(pointer(value), crate::encoding::nat_rust_encoding_object(index as usize));
    value
}

#[no_mangle]
extern "C" fn rb_enc_str_coderange(value: Value) -> c_int {
    let _lock = crate::gc::GcLock::new();
    if crate::string_object::nat_rust_string_ascii_only(pointer(value)) {
        1
    } else if crate::string_object::nat_rust_string_valid_encoding(pointer(value)) {
        2
    } else {
        4
    }
}

#[no_mangle]
unsafe extern "C" fn nat_cext_interned_string(bytes: *const u8, length: usize, encoding: *mut c_void, payload: &mut u64) -> Status {
    let bytes = if length == 0 { &[] } else { unsafe { core::slice::from_raw_parts(bytes, length) } };
    crate::write_value_outcome(crate::string_object::intern_external_string(bytes, encoding), payload)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_string(bytes: *const u8, length: usize, index: c_int, payload: &mut u64) -> Status {
    let encoding = crate::encoding::nat_rust_encoding_object(index as usize);
    let outcome = if bytes.is_null() {
        crate::string_object::allocate_sized_string(length, encoding)
    } else {
        unsafe { crate::string_object::string_from_bytes(bytes, length, encoding) }
    };
    crate::write_value_outcome(outcome, payload)
}

#[no_mangle]
extern "C" fn rb_string_len(value: Value) -> usize {
    crate::string_object::string_length_at(pointer(value))
}

#[no_mangle]
extern "C" fn rb_string_ptr(value: Value) -> *const u8 {
    crate::string_object::c_extension_string_ptr(value)
}

#[no_mangle]
extern "C" fn rb_str_capacity(value: Value) -> usize {
    crate::string_object::string_capacity(value)
}

#[no_mangle]
extern "C" fn nat_cext_string_temporarily_locked(value: Value) -> bool {
    crate::string_object::temporarily_locked(value)
}

#[no_mangle]
extern "C" fn nat_cext_string_swap_temporary_lock(value: Value, locked: bool) -> bool {
    crate::string_object::swap_temporary_lock(value, locked)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_string_set_initialized_length(value: Value, length: usize) -> bool {
    // SAFETY: rb_str_set_len requires native callers to initialize new bytes.
    unsafe { crate::string_object::set_initialized_length(value, length) }
}

#[no_mangle]
extern "C" fn nat_cext_string_resize(value: Value, length: usize, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::string_object::resize_bytes(value, length).map(|()| value), payload)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_string_cat(value: Value, bytes: *const u8, length: usize, payload: &mut u64) -> Status {
    let outcome = if length == 0 {
        Ok(())
    } else {
        // SAFETY: the extension supplies a readable range under the heap lock.
        unsafe { crate::string_object::append_native_bytes(value, bytes, length) }
    };
    crate::write_value_outcome(outcome.map(|()| value), payload)
}

#[no_mangle]
extern "C" fn nat_cext_string_dump(env: EnvRef, value: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::string_object::quote_string(env, pointer(value), true), payload)
}

#[no_mangle]
extern "C" fn nat_cext_hash_foreach(env: EnvRef, hash: Value, context: *mut c_void, payload: &mut u64) -> Status {
    let outcome = crate::hash_object::c_extension_foreach(env, hash, |key, value| {
        let mut result = 0;
        // The C trampoline catches exceptions and throws before returning.
        let status = unsafe { nat_cext_visit_hash_entry(key, value, context, &mut result) };
        crate::read_value_outcome(status, result).map(Value::is_true)
    });
    crate::write_value_outcome(outcome.map(|()| Value::NIL), payload)
}

#[no_mangle]
extern "C" fn nat_cext_string_dup(value: Value, frozen: bool, payload: &mut u64) -> Status {
    let outcome = (|| {
        let _lock = crate::gc::GcLock::new();
        if frozen && crate::object::value_is_frozen(value) {
            return Ok(value);
        }
        let string = crate::string_object::copy_string_span(pointer(value), 0, crate::string_object::string_length_at(pointer(value)))?;
        if frozen {
            crate::object::freeze_object(string);
        }
        Ok(string)
    })();
    crate::write_value_outcome(outcome, payload)
}

#[no_mangle]
extern "C" fn nat_cext_hash_store(env: EnvRef, hash: Value, key: Value, value: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::hash_object::store_entry(env, hash, key, value).map(|()| value), payload)
}

#[no_mangle]
extern "C" fn nat_cext_get_open_io(env: EnvRef, io: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::io_object::c_api_open_io(env, io), payload)
}

#[no_mangle]
extern "C" fn nat_cext_io_stdio(env: EnvRef, io: Value, payload: &mut u64) -> Status {
    crate::write_outcome(crate::io_object::c_api_stdio(env, io).map(|stream| stream as u64), payload)
}

#[no_mangle]
extern "C" fn nat_cext_io_check_mode(env: EnvRef, io: Value, writable: bool, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::io_object::c_api_check_mode(env, io, writable).map(|()| Value::NIL), payload)
}

#[no_mangle]
extern "C" fn nat_cext_wait_descriptor(env: EnvRef, fd: c_int, writable: bool, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::io_object::c_api_wait_descriptor(env, fd, writable), payload)
}

#[no_mangle]
extern "C" fn nat_cext_io_descriptor(env: EnvRef, io: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::io_object::c_api_descriptor(env, io).map(|fd| Value::from_fixnum(i64::from(fd))), payload)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_optional_conversion(env: EnvRef, value: Value, method: *const c_char, payload: &mut u64) -> Status {
    let method = unsafe { CStr::from_ptr(method) };
    let outcome = crate::value::call_optional_conversion(env, value, method).map(|value| value.unwrap_or(Value::NIL));
    crate::write_value_outcome(outcome, payload)
}

#[no_mangle]
extern "C" fn nat_cext_string_value(env: EnvRef, value: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::value::coerce_value(env, value, crate::value::ValueConversion::String), payload)
}

#[no_mangle]
unsafe extern "C" fn nat_cext_get_kwargs(
    env: EnvRef,
    hash: Value,
    names: *const Value,
    required: usize,
    optional: usize,
    rest: bool,
    values: *mut Value,
    payload: &mut u64,
) -> Status {
    let outcome = (|| {
        let names = unsafe { crate::encoding::raw_slice_of(names, required.wrapping_add(optional)) };
        let (required, optional) = names.split_at(required);
        crate::args::check_keyword_args(env, hash, required, optional, i32::from(rest))?;
        let mut count = 0usize;
        for (index, &name) in names.iter().enumerate() {
            let value = if hash.is_nil() { None } else { crate::hash_object::lookup_entry(env, hash, name, !values.is_null())? };
            count = count.wrapping_add(usize::from(value.is_some()));
            if !values.is_null() {
                // Qundef in the C API denotes an omitted optional keyword.
                unsafe { values.wrapping_add(index).write(value.unwrap_or(Value::from_bits(6))) };
            }
        }
        Ok(count as u64)
    })();
    crate::write_outcome(outcome, payload)
}

#[no_mangle]
extern "C" fn nat_cext_warning(env: EnvRef, message: Value, payload: &mut u64) -> Status {
    let outcome = crate::errors::verbose_warn(env, &[Part::Display(message)]).map(|()| Value::NIL);
    crate::write_value_outcome(outcome, payload)
}

#[no_mangle]
extern "C" fn nat_cext_warn(env: EnvRef, message: Value, payload: &mut u64) -> Status {
    let outcome = crate::read_global(env, c"$VERBOSE").and_then(|verbose| {
        if !verbose.is_nil() {
            crate::errors::warn(env, &[Part::Display(message)])?;
        }
        Ok(Value::NIL)
    });
    crate::write_value_outcome(outcome, payload)
}

#[no_mangle]
extern "C" fn nat_c_regexp_ptr(regexp: Value) -> *mut c_void {
    crate::regexp_object::compiled_regexp(regexp)
}

#[no_mangle]
extern "C" fn nat_cext_regexp_match(
    env: EnvRef,
    regexp: Value,
    string: Value,
    context: *mut c_void,
    callback: unsafe extern "C" fn(*mut c_void, *mut c_void),
    payload: &mut u64,
) -> Status {
    let outcome =
        crate::regexp_object::with_c_extension_regexp(env, regexp, pointer(string), |compiled| unsafe { callback(compiled, context) });
    core::hint::black_box(regexp);
    crate::write_value_outcome(outcome, payload)
}
