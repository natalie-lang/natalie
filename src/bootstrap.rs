// Builds the runtime at startup: the core class tree, constants, standard
// IO streams, special globals, and the builtin methods.

use crate::array_object::ArrayObject;
use crate::object::{BuiltinClass, Gc};
use crate::{read_outcome, write_value_outcome, RubyResult, Status, Value};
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

use crate::io_object::{FMODE_READABLE, FMODE_SYNC, FMODE_WRITABLE};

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
    fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
}

#[cfg(target_os = "macos")]
const LC_CTYPE: c_int = 2;
#[cfg(not(target_os = "macos"))]
const LC_CTYPE: c_int = 0;

struct Boot {
    env: crate::env::EnvRef,
}

fn class_at(index: BuiltinClass) -> Value {
    Value::from_bits(crate::global_env::global_env().class(index) as u64)
}

fn set_class_at(index: BuiltinClass, class: Value) {
    crate::global_env::global_env().set_class(index, class.to_bits() as *mut c_void);
}

impl Boot {
    fn symbol(&self, name: &CStr) -> RubyResult<Value> {
        crate::symbol_object::intern_symbol(name.to_bytes(), core::ptr::null_mut())
    }

    fn string(&self, text: &CStr) -> RubyResult<Value> {
        crate::string_object::string_from_slice(text.to_bytes(), crate::string_object::utf8_encoding())
    }

    fn frozen_string(&self, text: &CStr) -> RubyResult<Value> {
        let string = self.string(text)?;
        crate::object::nat_rust_freeze_value(string);
        Ok(string)
    }

    fn const_set(&self, owner: Value, name: &CStr, value: Value) -> RubyResult<()> {
        let name = self.symbol(name)?;
        crate::constant::nat_rust_assign_constant_locked(None, owner, name.to_bits() as *mut c_void, value).map(|_| ())
    }

    fn module(&self, name: &CStr) -> RubyResult<Value> {
        let module = crate::module_object::create_module(class_at(BuiltinClass::Module).to_bits() as *mut c_void, MODULE)?;
        crate::module_object::set_module_name(module.to_bits() as *mut c_void, name);
        Ok(module)
    }

    fn named_module(&self, owner: Value, name: &CStr) -> RubyResult<Value> {
        let module = self.module(name)?;
        self.const_set(owner, name, module)?;
        Ok(module)
    }

    fn subclass(&self, parent: Value, name: &CStr, object_type: Option<c_int>) -> RubyResult<Value> {
        let metaclass = crate::object::value_class(parent);
        let class = crate::class_object::create_class(metaclass)?;
        crate::class_object::initialize_subclass(class, parent, name.to_bytes(), 0, object_type)
    }

    fn named_class(&self, owner: Value, parent: Value, name: &CStr, object_type: Option<c_int>) -> RubyResult<Value> {
        let class = self.subclass(parent, name, object_type)?;
        self.const_set(owner, name, class)?;
        Ok(class)
    }

    fn include(&self, target: Value, module: Value) -> RubyResult<()> {
        crate::module_object::splice_mixin(target.to_bits() as *mut c_void, module.to_bits() as *mut c_void)
    }

    fn singleton(&self, value: Value) -> RubyResult<Value> {
        crate::object::nat_rust_singleton_class(self.env, value)
    }

    fn extend(&self, target: Value, module: Value) -> RubyResult<()> {
        let singleton = self.singleton(target)?;
        self.include(singleton, module)
    }

    fn float(&self, number: f64) -> RubyResult<Value> {
        crate::float_object::box_float(number)
    }

    /// # Safety
    ///
    /// `table` is a C array of constants ending with a null name.
    unsafe fn integer_constants(&self, owner: Value, table: *const IntegerConstant) -> RubyResult<()> {
        let mut entry = table;
        loop {
            let IntegerConstant { name, value } = unsafe { entry.read() };
            if name.is_null() {
                return Ok(());
            }
            self.const_set(owner, unsafe { CStr::from_ptr(name) }, Value::from_fixnum(value))?;
            entry = entry.wrapping_add(1);
        }
    }

    fn global_set(&self, name: &CStr, value: Value) -> RubyResult<()> {
        crate::global_env::write_global_variable(self.env, self.symbol(name)?, value).map(|_| ())
    }

    fn readonly_global(&self, name: &CStr, value: Value) -> RubyResult<()> {
        crate::global_env::define_readonly_global(self.env, self.symbol(name)?, value)
    }

    fn global_alias(&self, new_name: &CStr, old_name: &CStr) -> RubyResult<()> {
        crate::global_env::alias_global_variable(self.env, self.symbol(new_name)?, self.symbol(old_name)?).map(|_| ())
    }

    fn read_hook(&self, name: &CStr, readonly: bool, hook: u8) -> RubyResult<()> {
        crate::global_env::install_read_hook(self.env, self.symbol(name)?, readonly, hook)
    }

    fn write_hook(&self, name: &CStr, hook: u8) -> RubyResult<()> {
        crate::global_env::install_write_hook(self.env, self.symbol(name)?, hook)
    }

    fn checked_method(&self, target: Value, name: &CStr, function: crate::method::CheckedMethodFn) -> RubyResult<()> {
        let name = self.symbol(name)?;
        let scope = crate::env::env_lexical_scope(self.env);
        unsafe {
            crate::module_object::nat_rust_define_native_method(
                self.env,
                target,
                name.to_bits() as *mut c_void,
                scope,
                core::ptr::null(),
                -1,
                2,
                core::ptr::null(),
                Some(function),
            )
        }
        .map(|_| ())
    }
}

/// Class#new and Class#allocate.
///
/// # Safety
///
/// `env`, `class`, the argument frame `args`, and `block` (if any) are live,
/// as the method dispatcher supplies them.
unsafe extern "C" fn class_new(
    env: crate::env::EnvRef,
    class: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    unsafe { crate::write_value_outcome(crate::object::nat_rust_object_new(env, class, crate::args::frame(args), block), payload) }
}

/// # Safety
///
/// `env` is live and `args` points to a live native argument frame, as the
/// method dispatcher supplies them.
unsafe extern "C" fn class_allocate(
    env: crate::env::EnvRef,
    class: Value,
    args: *mut c_void,
    _block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let count = unsafe { (*args.cast::<crate::args::NativeArgs>()).cursor.size(true) };
    if let Err(exit) = crate::args::check_positional_argc(env, count, 0, 0) {
        return write_value_outcome(Err(exit), payload);
    }
    crate::write_value_outcome(crate::object::nat_rust_object_allocate(env, class), payload)
}

/// # Safety
///
/// `encoding_class` is the live Encoding class, `name` is a NUL-terminated
/// string, and `encoding` is a live Encoding object.
unsafe extern "C" fn define_encoding_constant(encoding_class: *mut c_void, name: *const c_char, encoding: *mut c_void) {
    let mut frame = crate::env::StackEnv::detached();
    let boot = Boot { env: frame.as_env() };
    let _ = boot.const_set(Value::from_bits(encoding_class as u64), unsafe { CStr::from_ptr(name) }, Value::from_bits(encoding as u64));
}

fn build(boot: &Boot) -> RubyResult<()> {
    let env = boot.env;

    // Class, BasicObject, and Object refer to each other, so they are wired
    // by hand before ordinary subclassing works.
    let class = crate::class_object::create_class(null_mut())?;
    crate::class_object::bootstrap_class(class, class, OBJECT_TYPE_CLASS, c"Class");
    set_class_at(BuiltinClass::Class, class);

    let basic_object = crate::class_object::create_class(class.to_bits() as *mut c_void)?;
    crate::class_object::bootstrap_class(basic_object, class, OBJECT, c"BasicObject");
    let basic_object_singleton = crate::class_object::create_singleton_cell(class)?;
    crate::class_object::initialize_named_subclass(basic_object_singleton, class, c"#<Class:BasicObject>")?;
    crate::object::set_singleton_class(basic_object, basic_object_singleton);
    set_class_at(BuiltinClass::BasicObject, basic_object);

    let object = boot.subclass(basic_object, c"Object", None)?;
    set_class_at(BuiltinClass::Object, object);

    // Symbols get their class from here on, so it must be recorded before
    // anything is interned.
    let symbol = boot.subclass(object, c"Symbol", Some(SYMBOL))?;
    set_class_at(BuiltinClass::Symbol, symbol);
    boot.const_set(object, c"Symbol", symbol)?;
    boot.const_set(object, c"Class", class)?;
    boot.const_set(object, c"BasicObject", basic_object)?;
    boot.const_set(object, c"Object", object)?;

    let module = boot.named_class(object, object, c"Module", Some(MODULE))?;
    set_class_at(BuiltinClass::Module, module);
    crate::class_object::set_superclass(class, module);
    let module_singleton = boot.singleton(module)?;
    let class_singleton = crate::class_object::create_class(crate::object::value_class(module_singleton))?;
    crate::class_object::set_singleton_flag(class_singleton, true);
    crate::class_object::initialize_named_subclass(class_singleton, module_singleton, c"#<Class:Class>")?;
    crate::object::set_singleton_class(class, class_singleton);

    boot.named_class(object, module, c"Refinement", Some(MODULE))?;
    let kernel = boot.named_module(object, c"Kernel")?;
    boot.include(object, kernel)?;
    let comparable = boot.named_module(object, c"Comparable")?;
    boot.include(symbol, comparable)?;
    let enumerable = boot.named_module(object, c"Enumerable")?;
    let object_space = boot.named_module(object, c"ObjectSpace")?;
    let weak_map = boot.named_class(object_space, object, c"WeakMap", None)?;
    boot.include(weak_map, enumerable)?;
    let enumerator = boot.named_class(object, object, c"Enumerator", Some(ENUMERATOR))?;
    set_class_at(
        BuiltinClass::ArithmeticSequence,
        boot.named_class(enumerator, enumerator, c"ArithmeticSequence", Some(ARITHMETIC_SEQUENCE))?,
    );

    boot.checked_method(class, c"new", class_new)?;
    boot.checked_method(class, c"allocate", class_allocate)?;

    for (name, object_type, builtin) in
        [(c"NilClass", NIL, BuiltinClass::Nil), (c"TrueClass", TRUE, BuiltinClass::True), (c"FalseClass", FALSE, BuiltinClass::False)]
    {
        let class = boot.named_class(object, object, name, Some(object_type))?;
        set_class_at(builtin, class);
        crate::class_object::set_singleton_flag(class, false);
    }
    boot.named_class(object, object, c"Fiber", Some(FIBER))?;

    let numeric = boot.named_class(object, object, c"Numeric", None)?;
    boot.include(numeric, comparable)?;
    set_class_at(BuiltinClass::Integer, boot.named_class(object, numeric, c"Integer", Some(INTEGER))?);
    let float = boot.named_class(object, numeric, c"Float", Some(FLOAT))?;
    set_class_at(BuiltinClass::Float, float);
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
    set_class_at(BuiltinClass::Rational, boot.named_class(object, numeric, c"Rational", Some(RATIONAL))?);

    let math = boot.named_module(object, c"Math")?;
    boot.const_set(math, c"E", boot.float(core::f64::consts::E)?)?;
    boot.const_set(math, c"PI", boot.float(core::f64::consts::PI)?)?;
    boot.named_module(object, c"Signal")?;

    let string = boot.named_class(object, object, c"String", Some(STRING))?;
    set_class_at(BuiltinClass::String, string);
    boot.include(string, comparable)?;
    let array = boot.named_class(object, object, c"Array", Some(ARRAY))?;
    set_class_at(BuiltinClass::Array, array);
    boot.include(array, enumerable)?;
    set_class_at(BuiltinClass::Binding, boot.named_class(object, object, c"Binding", Some(BINDING))?);
    let hash = boot.named_class(object, object, c"Hash", Some(HASH))?;
    set_class_at(BuiltinClass::Hash, hash);
    boot.include(hash, enumerable)?;

    let random = boot.named_class(object, object, c"Random", Some(RANDOM))?;
    set_class_at(BuiltinClass::Random, random);
    boot.const_set(random, c"DEFAULT", crate::random_object::nat_rust_create_default_random(random))?;
    let formatter = boot.named_module(random, c"Formatter")?;
    boot.extend(random, formatter)?;

    let regexp = boot.named_class(object, object, c"Regexp", Some(REGEXP))?;
    set_class_at(BuiltinClass::Regexp, regexp);
    let regexp_options = [(c"IGNORECASE", 1), (c"EXTENDED", 2), (c"MULTILINE", 4), (c"FIXEDENCODING", 16), (c"NOENCODING", 32)];
    let mut index = 0;
    while let Some(&(name, bits)) = regexp_options.get(index) {
        boot.const_set(regexp, name, Value::from_fixnum(bits))?;
        index = index.wrapping_add(1);
    }

    let range = boot.named_class(object, object, c"Range", Some(RANGE))?;
    set_class_at(BuiltinClass::Range, range);
    boot.include(range, enumerable)?;
    set_class_at(BuiltinClass::Complex, boot.named_class(object, numeric, c"Complex", Some(COMPLEX))?);
    set_class_at(BuiltinClass::Time, boot.named_class(object, object, c"Time", Some(TIME))?);
    set_class_at(BuiltinClass::MatchData, boot.named_class(object, object, c"MatchData", Some(MATCH_DATA))?);
    set_class_at(BuiltinClass::Proc, boot.named_class(object, object, c"Proc", Some(PROC))?);

    let io = boot.named_class(object, object, c"IO", Some(IO))?;
    set_class_at(BuiltinClass::Io, io);
    boot.include(io, enumerable)?;
    unsafe { boot.integer_constants(io, core::ptr::addr_of!(nat_io_constants).cast()) }?;
    let buffer = boot.named_class(io, object, c"Buffer", Some(IO_BUFFER))?;
    boot.named_class(buffer, buffer, c"Storage", Some(IO_BUFFER))?;
    boot.named_class(buffer, buffer, c"Slice", Some(IO_BUFFER))?;
    let file = boot.named_class(object, io, c"File", Some(FILE))?;
    boot.include(file, enumerable)?;
    boot.named_module(object, c"FileTest")?;
    let file_stat = boot.named_class(file, object, c"Stat", Some(FILE_STAT))?;
    set_class_at(BuiltinClass::FileStat, file_stat);
    boot.include(file_stat, comparable)?;
    let dir = boot.named_class(object, object, c"Dir", Some(DIR))?;
    boot.include(dir, enumerable)?;

    let exception = boot.named_class(object, object, c"Exception", Some(EXCEPTION))?;
    let script_error = boot.named_class(object, exception, c"ScriptError", Some(EXCEPTION))?;
    boot.named_class(object, script_error, c"SyntaxError", Some(EXCEPTION))?;
    let standard_error = boot.named_class(object, exception, c"StandardError", Some(EXCEPTION))?;
    boot.named_class(object, standard_error, c"NameError", Some(EXCEPTION))?;

    let encoding = boot.named_class(object, object, c"Encoding", None)?;
    set_class_at(BuiltinClass::Encoding, encoding);
    boot.named_class(encoding, encoding, c"Converter", Some(ENCODING_CONVERTER))?;
    unsafe { crate::encoding::nat_rust_define_encodings(encoding.to_bits() as *mut c_void, define_encoding_constant) };
    // The default encodings depend on the locale and the encodings above.
    unsafe { setlocale(LC_CTYPE, c"".as_ptr()) };
    let mut detail = 0;
    let status = crate::encoding::methods::nat_rust_encoding_initialize_defaults(env, &mut detail);
    read_outcome(status, detail)?;

    let process = boot.named_module(object, c"Process")?;
    boot.named_module(process, c"Sys")?;
    boot.named_module(process, c"UID")?;
    boot.named_module(process, c"GID")?;

    let thread = boot.named_class(object, object, c"Thread", Some(THREAD))?;
    let thread_backtrace = boot.named_module(thread, c"Backtrace")?;
    set_class_at(
        BuiltinClass::BacktraceLocation,
        boot.named_class(thread_backtrace, object, c"Location", Some(THREAD_BACKTRACE_LOCATION))?,
    );
    let thread_group = boot.named_class(object, object, c"ThreadGroup", Some(THREAD_GROUP))?;
    boot.const_set(thread_group, c"Default", crate::thread_group_object::nat_rust_create_default_thread_group(thread_group))?;
    let mutex = boot.subclass(object, c"Mutex", Some(THREAD_MUTEX))?;
    boot.const_set(thread, c"Mutex", mutex)?;
    boot.const_set(object, c"Mutex", mutex)?;
    let queue = boot.named_class(thread, object, c"Queue", Some(crate::object::THREAD_QUEUE))?;
    boot.named_class(thread, queue, c"SizedQueue", Some(crate::object::THREAD_QUEUE))?;

    // The main thread and fiber hold the argument stack, so they must exist
    // before anything passes arguments.
    unsafe { crate::thread_object::nat_rust_prepare_main_thread() };

    set_class_at(BuiltinClass::Method, boot.named_class(object, object, c"Method", Some(METHOD))?);
    set_class_at(BuiltinClass::UnboundMethod, boot.named_class(object, object, c"UnboundMethod", Some(UNBOUND_METHOD))?);

    // File::Constants holds strings, so it comes after the encodings.
    let file_constants = boot.named_module(file, c"Constants")?;
    unsafe { boot.integer_constants(file_constants, core::ptr::addr_of!(nat_file_constants).cast()) }?;
    let null_file = boot.frozen_string(c"/dev/null")?;
    crate::string_object::set_encoding(null_file.to_bits() as *mut c_void, crate::encoding::nat_rust_ascii_encoding());
    boot.const_set(file_constants, c"NULL", null_file)?;
    boot.include(file, file_constants)?;
    boot.include(io, file_constants)?;

    let handlers = Gc::<ArrayObject>::create(0)?.1;
    boot.global_set(c"$NAT_at_exit_handlers", handlers)?;

    let main = crate::object::allocate_plain_object(object)?;
    crate::global_env::global_env().set_main_obj(main.to_bits() as *mut c_void);

    let stdin = crate::io_object::nat_rust_new_standard_io(0, FMODE_READABLE);
    boot.global_set(c"$stdin", stdin)?;
    boot.const_set(object, c"STDIN", stdin)?;
    let stdout = crate::io_object::nat_rust_new_standard_io(1, FMODE_WRITABLE);
    boot.global_set(c"$stdout", stdout)?;
    boot.write_hook(c"$stdout", crate::global_env::WRITE_HOOK_STDOUT)?;
    boot.global_alias(c"$>", c"$stdout")?;
    boot.const_set(object, c"STDOUT", stdout)?;
    // stderr is unbuffered.
    let stderr = crate::io_object::nat_rust_new_standard_io(2, FMODE_WRITABLE | FMODE_SYNC);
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
    boot.readonly_global(c"$:", Gc::<ArrayObject>::create(0)?.1)?;
    boot.global_alias(c"$-I", c"$:")?;
    boot.global_alias(c"$LOAD_PATH", c"$:")?;
    boot.global_alias(c"$PROGRAM_NAME", c"$0")?;
    boot.readonly_global(c"$\"", Gc::<ArrayObject>::create(0)?.1)?;
    boot.global_alias(c"$LOADED_FEATURES", c"$\"")?;
    boot.read_hook(c"$?", true, crate::global_env::READ_HOOK_LAST_PROCESS_STATUS)?;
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

    let env_object = crate::object::allocate_plain_object(object)?;
    boot.const_set(object, c"ENV", env_object)?;
    boot.extend(env_object, enumerable)?;

    let ruby = boot.named_module(object, c"Ruby")?;
    let version = boot.frozen_string(c"4.1.0")?;
    boot.const_set(object, c"RUBY_VERSION", version)?;
    boot.const_set(ruby, c"VERSION", version)?;
    let copyright = boot.frozen_string(c"natalie - Copyright (c) 2025 Tim Morgan and contributors")?;
    boot.const_set(object, c"RUBY_COPYRIGHT", copyright)?;
    boot.const_set(ruby, c"COPYRIGHT", copyright)?;
    // The build's C strings.
    let (platform_text, release_date_text, revision_text) =
        unsafe { (CStr::from_ptr(nat_ruby_platform), CStr::from_ptr(nat_ruby_release_date), CStr::from_ptr(nat_ruby_revision)) };
    let platform = boot.frozen_string(platform_text)?;
    let release_date = boot.frozen_string(release_date_text)?;
    let revision = boot.frozen_string(revision_text)?;
    // Built from bytes: no methods exist yet.
    let mut text = crate::byte_buffer::Bytes::new();
    let append = |text: &mut crate::byte_buffer::Bytes, source: &CStr, limit: usize| -> crate::byte_buffer::ByteResult<()> {
        for &byte in source.to_bytes().iter().take(limit) {
            text.push(byte)?;
        }
        Ok(())
    };
    append(&mut text, c"natalie (like ruby 4.1.0) (", usize::MAX)?;
    append(&mut text, release_date_text, usize::MAX)?;
    append(&mut text, c" revision ", usize::MAX)?;
    append(&mut text, revision_text, 10)?;
    append(&mut text, c") [", usize::MAX)?;
    append(&mut text, platform_text, usize::MAX)?;
    append(&mut text, c"]", usize::MAX)?;
    let description = crate::string_object::string_from_slice(&text[..], crate::string_object::utf8_encoding())?;
    crate::object::nat_rust_freeze_value(description);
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

    crate::bindings_support::nat_rust_init_bindings(env).map(|_| ())
}

const OBJECT_TYPE_CLASS: c_int = 4;

/// Builds the runtime and returns the top-level frame. The main thread
/// finishes its setup afterward.
pub(crate) fn nat_rust_build_top_env() -> RubyResult<crate::env::EnvRef> {
    let env = crate::env::nat_rust_allocate_env(None);
    crate::global_env::global_env().set_main_env(Some(env));
    let boot = Boot { env };
    build(&boot).map(|_| env)
}
