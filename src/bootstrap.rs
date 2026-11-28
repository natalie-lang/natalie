// Builds the runtime at startup: the core class tree, constants, standard
// IO streams, special globals, and the builtin methods.

use crate::{read_outcome, read_value_outcome, write_value_outcome, RubyResult, Status, Value};
use core::ffi::{c_char, c_int, c_void, CStr};
use core::ptr::null_mut;

// ObjectType values (object_type.hpp).
const ARRAY: c_int = 1;
const BINDING: c_int = 3;
const COMPLEX: c_int = 5;
const DIR: c_int = 6;
const ENCODING_CONVERTER: c_int = 8;
const ENUMERATOR: c_int = 9;
const ARITHMETIC_SEQUENCE: c_int = 10;
const EXCEPTION: c_int = 12;
const FALSE: c_int = 13;
const FIBER: c_int = 14;
const FILE: c_int = 15;
const FILE_STAT: c_int = 16;
const FLOAT: c_int = 17;
const HASH: c_int = 18;
const INTEGER: c_int = 19;
const IO: c_int = 20;
const IO_BUFFER: c_int = 21;
const MATCH_DATA: c_int = 22;
const METHOD: c_int = 23;
const MODULE: c_int = 24;
const NIL: c_int = 25;
const OBJECT: c_int = 26;
const PROC: c_int = 27;
const RANGE: c_int = 28;
const RANDOM: c_int = 29;
const RATIONAL: c_int = 30;
const REGEXP: c_int = 31;
const STRING: c_int = 32;
const SYMBOL: c_int = 33;
const THREAD: c_int = 34;
const THREAD_BACKTRACE_LOCATION: c_int = 35;
const THREAD_GROUP: c_int = 36;
const THREAD_MUTEX: c_int = 37;
const TIME: c_int = 38;
const TRUE: c_int = 39;
const UNBOUND_METHOD: c_int = 40;

// Indexes into GlobalEnvData::classes.
const ARRAY_INDEX: usize = 0;
const BASIC_OBJECT_INDEX: usize = 1;
const BINDING_INDEX: usize = 2;
const CLASS_INDEX: usize = 3;
const COMPLEX_INDEX: usize = 4;
const FLOAT_INDEX: usize = 5;
const HASH_INDEX: usize = 6;
const INTEGER_INDEX: usize = 7;
const MODULE_INDEX: usize = 8;
const OBJECT_INDEX: usize = 9;
const RANDOM_INDEX: usize = 10;
const RATIONAL_INDEX: usize = 11;
const REGEXP_INDEX: usize = 12;
const STRING_INDEX: usize = 13;
const SYMBOL_INDEX: usize = 14;
const TIME_INDEX: usize = 15;

// IO fmode flags (io_object.rs).
const FMODE_READABLE: c_int = 1;
const FMODE_WRITABLE: c_int = 2;
const FMODE_SYNC: c_int = 8;

#[repr(C)]
struct IntegerConstant {
    name: *const c_char,
    value: i64,
}

extern "C" {
    static nat_file_constants: [IntegerConstant; 0];
    static nat_io_constants: [IntegerConstant; 0];
    static nat_ruby_platform: *const c_char;
    static nat_ruby_release_date: *const c_char;
    static nat_ruby_revision: *const c_char;
    fn nat_rust_prepare_main_thread();
    fn nat_rust_new_standard_io(fileno: c_int, fmode: c_int) -> Value;
    fn nat_rust_create_default_random(klass: Value) -> Value;
    fn nat_rust_create_default_thread_group(klass: Value) -> Value;
    fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    fn strlen(text: *const c_char) -> usize;
}

#[cfg(target_os = "macos")]
const LC_CTYPE: c_int = 2;
#[cfg(not(target_os = "macos"))]
const LC_CTYPE: c_int = 0;

struct Boot {
    env: *mut c_void,
    ne: *mut c_void,
}

fn global() -> &'static mut crate::global_env::GlobalEnvData {
    unsafe { &mut *crate::global_env::global_env_data() }
}

fn class_at(index: usize) -> Value {
    Value::from_bits(global().classes.get(index).map_or(0, |class| *class as u64))
}

fn set_class_at(index: usize, class: Value) {
    if let Some(slot) = global().classes.get_mut(index) {
        *slot = class.to_bits() as *mut c_void;
    }
}

fn c_bytes(text: *const c_char) -> (*const u8, usize) {
    (text.cast(), unsafe { strlen(text) })
}

impl Boot {
    fn symbol(&self, name: &CStr) -> RubyResult<Value> {
        self.raw_symbol(name.as_ptr())
    }

    fn raw_symbol(&self, name: *const c_char) -> RubyResult<Value> {
        let mut payload = 0;
        let status = unsafe { crate::value::nat_rust_intern_method_name(name, self.ne, &mut payload) };
        read_value_outcome(status, payload)
    }

    fn string(&self, text: &CStr) -> RubyResult<Value> {
        self.raw_string(text.as_ptr())
    }

    fn raw_string(&self, text: *const c_char) -> RubyResult<Value> {
        let (bytes, length) = c_bytes(text);
        crate::string_object::string_from_bytes(bytes, length, crate::string_object::utf8_encoding(), self.ne)
    }

    fn frozen_string(&self, text: &CStr) -> RubyResult<Value> {
        self.frozen_raw_string(text.as_ptr())
    }

    fn frozen_raw_string(&self, text: *const c_char) -> RubyResult<Value> {
        let string = self.raw_string(text)?;
        unsafe { crate::object::nat_rust_freeze_value(string) };
        Ok(string)
    }

    fn const_set(&self, owner: Value, name: &CStr, value: Value) -> RubyResult<()> {
        self.raw_const_set(owner, name.as_ptr(), value)
    }

    fn raw_const_set(&self, owner: Value, name: *const c_char, value: Value) -> RubyResult<()> {
        let name = self.raw_symbol(name)?;
        let mut detail = 0;
        let status = unsafe { crate::constant::nat_rust_assign_constant_locked(null_mut(), owner, name.to_bits() as *mut c_void, value, self.ne, &mut detail) };
        read_outcome(status, detail).map(|_| ())
    }

    fn module(&self, name: &CStr) -> RubyResult<Value> {
        let module = crate::module_object::create_module(class_at(MODULE_INDEX).to_bits() as *mut c_void, MODULE, self.ne)?;
        crate::module_object::set_module_name(module.to_bits() as *mut c_void, name);
        Ok(module)
    }

    fn named_module(&self, owner: Value, name: &CStr) -> RubyResult<Value> {
        let module = self.module(name)?;
        self.const_set(owner, name, module)?;
        Ok(module)
    }

    fn subclass(&self, parent: Value, name: &CStr, object_type: Option<c_int>) -> RubyResult<Value> {
        let metaclass = unsafe { crate::object::nat_rust_value_class(parent) };
        let class = crate::class_object::create_class(metaclass, self.ne)?;
        let (bytes, length) = c_bytes(name.as_ptr());
        let mut detail = 0;
        let status = unsafe {
            crate::class_object::nat_rust_initialize_subclass(
                class.to_bits() as *mut c_void, parent.to_bits() as *mut c_void, bytes, length, object_type.unwrap_or(0),
                object_type.is_some(), self.ne, &mut detail,
            )
        };
        read_value_outcome(status, detail)
    }

    fn named_class(&self, owner: Value, parent: Value, name: &CStr, object_type: Option<c_int>) -> RubyResult<Value> {
        let class = self.subclass(parent, name, object_type)?;
        self.const_set(owner, name, class)?;
        Ok(class)
    }

    fn include(&self, target: Value, module: Value) -> RubyResult<()> {
        crate::module_object::splice_mixin(target.to_bits() as *mut c_void, module.to_bits() as *mut c_void, self.ne)
    }

    fn singleton(&self, value: Value) -> RubyResult<Value> {
        let mut detail = 0;
        let status = unsafe { crate::object::nat_rust_singleton_class(self.env, value, self.ne, &mut detail) };
        read_value_outcome(status, detail)
    }

    fn extend(&self, target: Value, module: Value) -> RubyResult<()> {
        let singleton = self.singleton(target)?;
        self.include(singleton, module)
    }

    fn float(&self, number: f64) -> RubyResult<Value> {
        crate::float_object::box_float(number, self.ne)
    }

    fn integer_constants(&self, owner: Value, table: *const IntegerConstant) -> RubyResult<()> {
        let mut entry = table;
        loop {
            let IntegerConstant { name, value } = unsafe { entry.read() };
            if name.is_null() {
                return Ok(());
            }
            self.raw_const_set(owner, name, Value::from_fixnum(value))?;
            entry = entry.wrapping_add(1);
        }
    }

    fn global_set(&self, name: &CStr, value: Value) -> RubyResult<()> {
        crate::global_env::write_global_variable(self.env, self.symbol(name)?, value, self.ne).map(|_| ())
    }

    fn readonly_global(&self, name: &CStr, value: Value) -> RubyResult<()> {
        crate::global_env::define_readonly_global(self.env, self.symbol(name)?, value, self.ne)
    }

    fn global_alias(&self, new_name: &CStr, old_name: &CStr) -> RubyResult<()> {
        crate::global_env::alias_global_variable(self.env, self.symbol(new_name)?, self.symbol(old_name)?, self.ne).map(|_| ())
    }

    fn read_hook(&self, name: &CStr, readonly: bool, hook: u8) -> RubyResult<()> {
        crate::global_env::install_read_hook(self.env, self.symbol(name)?, readonly, hook, self.ne)
    }

    fn write_hook(&self, name: &CStr, hook: u8) -> RubyResult<()> {
        crate::global_env::install_write_hook(self.env, self.symbol(name)?, hook, self.ne)
    }

    fn checked_singleton_method(&self, target: Value, name: &CStr, function: crate::method::CheckedMethodFn) -> RubyResult<()> {
        let name = self.symbol(name)?;
        let scope = unsafe { crate::env::env_lexical_scope(self.env) };
        let mut detail = 0;
        let status = unsafe {
            crate::module_object::nat_rust_define_native_method(
                self.env, target, name.to_bits() as *mut c_void, scope, core::ptr::null(), -1, 0, 2, core::ptr::null(), function as *const c_void,
                self.ne, &mut detail,
            )
        };
        read_outcome(status, detail).map(|_| ())
    }
}

// BasicObject.new and BasicObject.allocate.
unsafe extern "C" fn basic_object_new(
    env: *mut c_void, class: Value, args: *mut c_void, block: *mut c_void, ne: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { crate::object::nat_rust_object_new(env, class, args, block, ne, payload) }
}

unsafe extern "C" fn basic_object_allocate(
    env: *mut c_void, class: Value, args: *mut c_void, _block: *mut c_void, ne: *mut c_void, payload: *mut u64,
) -> Status {
    let count = unsafe { (*args.cast::<crate::args::NativeArgs>()).cursor.size(true) };
    if let Err(exit) = crate::args::check_argc(env, count, 0, 0, 0, &|_| Ok(Value::NIL), ne) {
        return unsafe { write_value_outcome(Err(exit), payload) };
    }
    unsafe { crate::object::nat_rust_object_allocate(env, class, ne, payload) }
}

unsafe extern "C" fn define_encoding_constant(encoding_class: *mut c_void, name: *const c_char, encoding: *mut c_void) {
    let boot = Boot { env: null_mut(), ne: null_mut() };
    let _ = boot.raw_const_set(Value::from_bits(encoding_class as u64), name, Value::from_bits(encoding as u64));
}

fn build(boot: &Boot) -> RubyResult<()> {
    let ne = boot.ne;
    let env = boot.env;

    // Class, BasicObject, and Object refer to each other, so they are wired
    // by hand before ordinary subclassing works.
    let class = crate::class_object::create_class(null_mut(), ne)?;
    crate::class_object::bootstrap_class(class, class, OBJECT_TYPE_CLASS, c"Class");
    set_class_at(CLASS_INDEX, class);

    let basic_object = crate::class_object::create_class(class.to_bits() as *mut c_void, ne)?;
    crate::class_object::bootstrap_class(basic_object, class, OBJECT, c"BasicObject");
    let basic_object_singleton = crate::class_object::create_class(class.to_bits() as *mut c_void, ne)?;
    crate::class_object::initialize_named_subclass(basic_object_singleton, class, c"#<Class:BasicObject>", ne)?;
    unsafe { crate::object::set_singleton_class(basic_object, basic_object_singleton) };
    set_class_at(BASIC_OBJECT_INDEX, basic_object);

    let object = boot.subclass(basic_object, c"Object", None)?;
    set_class_at(OBJECT_INDEX, object);

    // Symbols get their class from here on, so it must be recorded before
    // anything is interned.
    let symbol = boot.subclass(object, c"Symbol", Some(SYMBOL))?;
    set_class_at(SYMBOL_INDEX, symbol);
    boot.const_set(object, c"Symbol", symbol)?;
    boot.const_set(object, c"Class", class)?;
    boot.const_set(object, c"BasicObject", basic_object)?;
    boot.const_set(object, c"Object", object)?;

    let module = boot.named_class(object, object, c"Module", Some(MODULE))?;
    set_class_at(MODULE_INDEX, module);
    crate::module_object::set_chain_super(class.to_bits() as *mut c_void, module.to_bits() as *mut c_void);
    let module_singleton = boot.singleton(module)?;
    let class_singleton = crate::class_object::create_class(unsafe { crate::object::nat_rust_value_class(module_singleton) }, ne)?;
    crate::class_object::initialize_named_subclass(class_singleton, module_singleton, c"#<Class:Class>", ne)?;
    unsafe { crate::object::set_singleton_class(class, class_singleton) };

    let kernel = boot.named_module(object, c"Kernel")?;
    boot.include(object, kernel)?;
    let comparable = boot.named_module(object, c"Comparable")?;
    boot.include(symbol, comparable)?;
    let enumerable = boot.named_module(object, c"Enumerable")?;
    let enumerator = boot.named_class(object, object, c"Enumerator", Some(ENUMERATOR))?;
    boot.named_class(enumerator, enumerator, c"ArithmeticSequence", Some(ARITHMETIC_SEQUENCE))?;

    let basic_object_singleton = boot.singleton(basic_object)?;
    boot.checked_singleton_method(basic_object_singleton, c"new", basic_object_new)?;
    boot.checked_singleton_method(basic_object_singleton, c"allocate", basic_object_allocate)?;

    let singleton_classes = [(c"NilClass", NIL), (c"TrueClass", TRUE), (c"FalseClass", FALSE)];
    let mut index = 0;
    while let Some(&(name, object_type)) = singleton_classes.get(index) {
        let class = boot.named_class(object, object, name, Some(object_type))?;
        crate::class_object::set_singleton_flag(class, false);
        index = index.wrapping_add(1);
    }
    boot.named_class(object, object, c"Fiber", Some(FIBER))?;

    let numeric = boot.named_class(object, object, c"Numeric", None)?;
    boot.include(numeric, comparable)?;
    set_class_at(INTEGER_INDEX, boot.named_class(object, numeric, c"Integer", Some(INTEGER))?);
    let float = boot.named_class(object, numeric, c"Float", Some(FLOAT))?;
    set_class_at(FLOAT_INDEX, float);
    boot.include(float, comparable)?;
    let float_constants = [
        (c"DIG", 15.0),
        (c"EPSILON", f64::EPSILON),
        (c"INFINITY", f64::INFINITY),
        (c"MANT_DIG", 53.0),
        (c"MAX", f64::MAX),
        (c"MAX_10_EXP", 308.0),
        (c"MAX_EXP", 1024.0),
        (c"MIN", f64::MIN_POSITIVE),
        (c"MIN_10_EXP", -307.0),
        (c"MIN_EXP", -1021.0),
        (c"NAN", f64::NAN),
        (c"RADIX", 2.0),
    ];
    let mut index = 0;
    while let Some(&(name, value)) = float_constants.get(index) {
        boot.const_set(float, name, boot.float(value)?)?;
        index = index.wrapping_add(1);
    }
    set_class_at(RATIONAL_INDEX, boot.named_class(object, numeric, c"Rational", Some(RATIONAL))?);

    let math = boot.named_module(object, c"Math")?;
    boot.const_set(math, c"E", boot.float(core::f64::consts::E)?)?;
    boot.const_set(math, c"PI", boot.float(core::f64::consts::PI)?)?;
    boot.named_module(object, c"Signal")?;

    let string = boot.named_class(object, object, c"String", Some(STRING))?;
    set_class_at(STRING_INDEX, string);
    boot.include(string, comparable)?;
    let array = boot.named_class(object, object, c"Array", Some(ARRAY))?;
    set_class_at(ARRAY_INDEX, array);
    boot.include(array, enumerable)?;
    set_class_at(BINDING_INDEX, boot.named_class(object, object, c"Binding", Some(BINDING))?);
    let hash = boot.named_class(object, object, c"Hash", Some(HASH))?;
    set_class_at(HASH_INDEX, hash);
    boot.include(hash, enumerable)?;

    let random = boot.named_class(object, object, c"Random", Some(RANDOM))?;
    set_class_at(RANDOM_INDEX, random);
    boot.const_set(random, c"DEFAULT", unsafe { nat_rust_create_default_random(random) })?;
    let formatter = boot.named_module(random, c"Formatter")?;
    boot.extend(random, formatter)?;

    let regexp = boot.named_class(object, object, c"Regexp", Some(REGEXP))?;
    set_class_at(REGEXP_INDEX, regexp);
    let regexp_options = [(c"IGNORECASE", 1), (c"EXTENDED", 2), (c"MULTILINE", 4), (c"FIXEDENCODING", 16), (c"NOENCODING", 32)];
    let mut index = 0;
    while let Some(&(name, bits)) = regexp_options.get(index) {
        boot.const_set(regexp, name, Value::from_fixnum(bits))?;
        index = index.wrapping_add(1);
    }

    let range = boot.named_class(object, object, c"Range", Some(RANGE))?;
    boot.include(range, enumerable)?;
    set_class_at(COMPLEX_INDEX, boot.named_class(object, numeric, c"Complex", Some(COMPLEX))?);
    set_class_at(TIME_INDEX, boot.named_class(object, object, c"Time", Some(TIME))?);
    boot.named_class(object, object, c"MatchData", Some(MATCH_DATA))?;
    boot.named_class(object, object, c"Proc", Some(PROC))?;

    let io = boot.named_class(object, object, c"IO", Some(IO))?;
    boot.include(io, enumerable)?;
    boot.integer_constants(io, core::ptr::addr_of!(nat_io_constants).cast())?;
    boot.named_class(io, io, c"Buffer", Some(IO_BUFFER))?;
    let file = boot.named_class(object, io, c"File", Some(FILE))?;
    boot.include(file, enumerable)?;
    boot.named_module(object, c"FileTest")?;
    let file_stat = boot.named_class(file, object, c"Stat", Some(FILE_STAT))?;
    boot.include(file_stat, comparable)?;
    let dir = boot.named_class(object, object, c"Dir", Some(DIR))?;
    boot.include(dir, enumerable)?;

    let exception = boot.named_class(object, object, c"Exception", Some(EXCEPTION))?;
    let script_error = boot.named_class(object, exception, c"ScriptError", Some(EXCEPTION))?;
    boot.named_class(object, script_error, c"SyntaxError", Some(EXCEPTION))?;
    let standard_error = boot.named_class(object, exception, c"StandardError", Some(EXCEPTION))?;
    boot.named_class(object, standard_error, c"NameError", Some(EXCEPTION))?;

    let encoding = boot.named_class(object, object, c"Encoding", None)?;
    boot.named_class(encoding, encoding, c"Converter", Some(ENCODING_CONVERTER))?;
    unsafe { crate::encoding::nat_rust_define_encodings(encoding.to_bits() as *mut c_void, define_encoding_constant) };
    // The default encodings depend on the locale and the encodings above.
    unsafe { setlocale(LC_CTYPE, c"".as_ptr()) };
    let mut detail = 0;
    let status = unsafe { crate::encoding::methods::nat_rust_encoding_initialize_defaults(env, ne, &mut detail) };
    read_outcome(status, detail)?;

    let process = boot.named_module(object, c"Process")?;
    boot.named_module(process, c"Sys")?;
    boot.named_module(process, c"UID")?;
    boot.named_module(process, c"GID")?;

    let thread = boot.named_class(object, object, c"Thread", Some(THREAD))?;
    let thread_backtrace = boot.named_module(thread, c"Backtrace")?;
    boot.named_class(thread_backtrace, object, c"Location", Some(THREAD_BACKTRACE_LOCATION))?;
    let thread_group = boot.named_class(object, object, c"ThreadGroup", Some(THREAD_GROUP))?;
    boot.const_set(thread_group, c"Default", unsafe { nat_rust_create_default_thread_group(thread_group) })?;
    let mutex = boot.subclass(object, c"Mutex", Some(THREAD_MUTEX))?;
    boot.const_set(thread, c"Mutex", mutex)?;
    boot.const_set(object, c"Mutex", mutex)?;

    // The main thread and fiber hold the argument stack, so they must exist
    // before anything passes arguments.
    unsafe { nat_rust_prepare_main_thread() };

    boot.named_class(object, object, c"Method", Some(METHOD))?;
    boot.named_class(object, object, c"UnboundMethod", Some(UNBOUND_METHOD))?;

    // File::Constants holds strings, so it comes after the encodings.
    let file_constants = boot.named_module(file, c"Constants")?;
    boot.integer_constants(file_constants, core::ptr::addr_of!(nat_file_constants).cast())?;
    let null_file = boot.frozen_string(c"/dev/null")?;
    crate::string_object::set_encoding(null_file.to_bits() as *mut c_void, unsafe { crate::string_object::nat_rust_ascii_encoding() });
    boot.const_set(file_constants, c"NULL", null_file)?;
    boot.include(file, file_constants)?;
    boot.include(io, file_constants)?;

    let handlers = crate::array_object::ArrayHandle::create(0, ne)?.1;
    boot.global_set(c"$NAT_at_exit_handlers", handlers)?;

    let main = crate::object::allocate_plain_object(object, ne)?;
    global().main_obj = main.to_bits() as *mut c_void;

    let stdin = unsafe { nat_rust_new_standard_io(0, FMODE_READABLE) };
    boot.global_set(c"$stdin", stdin)?;
    boot.const_set(object, c"STDIN", stdin)?;
    let stdout = unsafe { nat_rust_new_standard_io(1, FMODE_WRITABLE) };
    boot.global_set(c"$stdout", stdout)?;
    boot.write_hook(c"$stdout", crate::global_env::WRITE_HOOK_STDOUT)?;
    boot.global_alias(c"$>", c"$stdout")?;
    boot.const_set(object, c"STDOUT", stdout)?;
    // stderr is unbuffered.
    let stderr = unsafe { nat_rust_new_standard_io(2, FMODE_WRITABLE | FMODE_SYNC) };
    boot.global_set(c"$stderr", stderr)?;
    boot.const_set(object, c"STDERR", stderr)?;

    boot.global_set(c"$/", boot.string(c"\n")?)?;
    boot.write_hook(c"$/", crate::global_env::WRITE_HOOK_STRING_OR_NIL)?;
    boot.global_alias(c"$-0", c"$/")?;
    boot.global_set(c"$\\", Value::NIL)?;
    boot.write_hook(c"$\\", crate::global_env::WRITE_HOOK_STRING_OR_NIL)?;
    boot.global_set(c"$;", Value::NIL)?;
    boot.global_alias(c"$-F", c"$;")?;
    boot.write_hook(c"$;", crate::global_env::WRITE_HOOK_DEPRECATED)?;
    boot.global_set(c"$,", Value::NIL)?;
    boot.write_hook(c"$,", crate::global_env::WRITE_HOOK_DEPRECATED_STRING)?;
    boot.global_set(c"$DEBUG", Value::from_bool(false))?;
    boot.global_alias(c"$-d", c"$DEBUG")?;
    boot.global_set(c"$VERBOSE", Value::from_bool(false))?;
    boot.write_hook(c"$VERBOSE", crate::global_env::WRITE_HOOK_VERBOSE)?;
    boot.global_alias(c"$-v", c"$VERBOSE")?;
    boot.global_alias(c"$-w", c"$VERBOSE")?;
    boot.read_hook(c"$$", true, crate::global_env::READ_HOOK_PROCESS_ID)?;
    // $: is a placeholder; Natalie resolves requires at compile time.
    boot.readonly_global(c"$:", crate::array_object::ArrayHandle::create(0, ne)?.1)?;
    boot.global_alias(c"$-I", c"$:")?;
    boot.global_alias(c"$LOAD_PATH", c"$:")?;
    boot.global_alias(c"$PROGRAM_NAME", c"$0")?;
    boot.readonly_global(c"$\"", crate::array_object::ArrayHandle::create(0, ne)?.1)?;
    boot.global_alias(c"$LOADED_FEATURES", c"$\"")?;
    boot.readonly_global(c"$?", Value::NIL)?;
    boot.global_set(c"$.", Value::from_fixnum(0))?;
    boot.write_hook(c"$.", crate::global_env::WRITE_HOOK_TO_INTEGER)?;
    boot.readonly_global(c"$!", Value::NIL)?;
    boot.global_set(c"$@", Value::NIL)?;
    boot.read_hook(c"$!", true, crate::global_env::READ_HOOK_LAST_EXCEPTION)?;
    boot.read_hook(c"$@", false, crate::global_env::READ_HOOK_EXCEPTION_BACKTRACE)?;
    boot.write_hook(c"$@", crate::global_env::WRITE_HOOK_EXCEPTION_BACKTRACE)?;
    boot.read_hook(c"$~", false, crate::global_env::READ_HOOK_LAST_MATCH)?;
    boot.write_hook(c"$~", crate::global_env::WRITE_HOOK_LAST_MATCH)?;
    boot.read_hook(c"$`", true, crate::global_env::READ_HOOK_PRE_MATCH)?;
    boot.read_hook(c"$'", true, crate::global_env::READ_HOOK_POST_MATCH)?;
    boot.read_hook(c"$+", true, crate::global_env::READ_HOOK_LAST_CAPTURE)?;
    boot.read_hook(c"$&", true, crate::global_env::READ_HOOK_WHOLE_MATCH)?;

    let env_object = crate::object::allocate_plain_object(object, ne)?;
    boot.const_set(object, c"ENV", env_object)?;
    boot.extend(env_object, enumerable)?;

    let ruby = boot.named_module(object, c"Ruby")?;
    let version = boot.frozen_string(c"4.0.0")?;
    boot.const_set(object, c"RUBY_VERSION", version)?;
    boot.const_set(ruby, c"VERSION", version)?;
    let copyright = boot.frozen_string(c"natalie - Copyright (c) 2025 Tim Morgan and contributors")?;
    boot.const_set(object, c"RUBY_COPYRIGHT", copyright)?;
    boot.const_set(ruby, c"COPYRIGHT", copyright)?;
    let platform = boot.frozen_raw_string(unsafe { nat_ruby_platform })?;
    let release_date = boot.frozen_raw_string(unsafe { nat_ruby_release_date })?;
    let revision = boot.frozen_raw_string(unsafe { nat_ruby_revision })?;
    // Built from bytes: no methods exist yet.
    let mut text = crate::byte_buffer::Bytes::new();
    let append = |text: &mut crate::byte_buffer::Bytes, source: *const c_char, limit: usize| {
        let (bytes, length) = c_bytes(source);
        let mut index = 0;
        while index < length && index < limit {
            text.push(unsafe { bytes.add(index).read() });
            index = index.wrapping_add(1);
        }
    };
    append(&mut text, c"natalie (like ruby 4.0.0) (".as_ptr(), usize::MAX);
    append(&mut text, unsafe { nat_ruby_release_date }, usize::MAX);
    append(&mut text, c" revision ".as_ptr(), usize::MAX);
    append(&mut text, unsafe { nat_ruby_revision }, 10);
    append(&mut text, c") [".as_ptr(), usize::MAX);
    append(&mut text, unsafe { nat_ruby_platform }, usize::MAX);
    append(&mut text, c"]".as_ptr(), usize::MAX);
    let description = crate::string_object::string_from_bytes(text.data, text.length, crate::string_object::utf8_encoding(), ne)?;
    unsafe { crate::object::nat_rust_freeze_value(description) };
    boot.const_set(object, c"RUBY_DESCRIPTION", description)?;
    boot.const_set(ruby, c"DESCRIPTION", description)?;
    let engine = boot.frozen_string(c"natalie")?;
    boot.const_set(object, c"RUBY_ENGINE", engine)?;
    boot.const_set(ruby, c"ENGINE", engine)?;
    let engine_version = boot.frozen_string(c"0.1")?;
    boot.const_set(object, c"RUBY_ENGINE_VERSION", engine_version)?;
    boot.const_set(ruby, c"ENGINE_VERSION", engine_version)?;
    boot.const_set(object, c"RUBY_PATCHLEVEL", Value::from_fixnum(-1))?;
    boot.const_set(ruby, c"PATCHLEVEL", Value::from_fixnum(-1))?;
    boot.const_set(object, c"RUBY_PLATFORM", platform)?;
    boot.const_set(ruby, c"PLATFORM", platform)?;
    boot.const_set(object, c"RUBY_RELEASE_DATE", release_date)?;
    boot.const_set(ruby, c"RELEASE_DATE", release_date)?;
    boot.const_set(object, c"RUBY_REVISION", revision)?;
    boot.const_set(ruby, c"REVISION", revision)?;

    boot.named_module(object, c"GC")?;

    let mut detail = 0;
    let status = unsafe { crate::bindings_support::nat_rust_init_bindings(env, ne, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

const OBJECT_TYPE_CLASS: c_int = 4;

/// Builds the runtime and returns the top-level frame. The main thread
/// finishes its setup afterward.
///
/// # Safety
///
/// Called once, at startup, before any Ruby code runs.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_build_top_env(native_exception: *mut c_void, payload: *mut u64) -> Status {
    let env = crate::env::nat_rust_allocate_env(null_mut());
    global().main_env = env;
    let boot = Boot { env, ne: native_exception };
    let outcome = build(&boot).map(|_| Value::from_bits(env as u64));
    unsafe { write_value_outcome(outcome, payload) }
}
