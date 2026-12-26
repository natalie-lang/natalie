// What happens when a program, REPL input, or thread finishes: `at_exit`
// handlers, reporting an uncaught exception, and the exit status.

use crate::array_object::ArrayObject;
use crate::errors::Part;
use crate::object::Gc;
use crate::{RubyResult, Value};
use core::ffi::{c_int, c_void};

use crate::thread_object::nat_rust_clean_up_and_exit;

fn intern(name: &core::ffi::CStr) -> RubyResult<Value> {
    crate::value::intern_method_name(name)
}

/// Runs the `at_exit` handlers, most recently registered first, with `$!`
/// set to the exception ending the program, if any.
pub(crate) fn run_at_exit_handlers(env: crate::env::EnvRef, exception: Option<Value>) -> RubyResult<()> {
    let result = run_handlers(env, exception);
    crate::finalizer::drain(env, true);
    result
}

fn run_handlers(env: crate::env::EnvRef, exception: Option<Value>) -> RubyResult<()> {
    crate::signal_module::run_exit_trap(env)?;
    let handlers = crate::global_env::read_global_variable(env, intern(c"$NAT_at_exit_handlers")?)?;
    let Some(handlers) = Gc::<ArrayObject>::from_value(handlers) else { return Ok(()) };
    // The script has finished: handlers keep its exception context but don't
    // report the script as their caller.
    let callback_env = crate::env::nat_rust_copy_env(env);
    unsafe { crate::env::set_location(callback_env, core::ptr::null(), 0) };
    if let Some(exception) = exception {
        crate::env::set_env_exception(callback_env, exception);
    }
    loop {
        let length = handlers.len();
        if length == 0 {
            return Ok(());
        }
        let handler = handlers.take_at(-1, false).unwrap_or(Value::NIL);
        if crate::object::type_of(handler) != crate::object::PROC {
            continue;
        }
        let block = crate::proc_object::proc_block(handler);
        let args = crate::args::NativeArgs::empty();
        let mut payload = 0;
        let status = { crate::block::nat_rust_run_block_checked(block, callback_env, &args, None, Value::NIL, false, &mut payload) };
        crate::read_value_outcome(status, payload)?;
    }
}

/// Prints an uncaught exception and its backtrace to `$stderr`, oldest
/// frame first, as MRI does for a dying program or a reporting thread.
pub(crate) fn print_exception(env: crate::env::EnvRef, exception: Value, thread: Option<Value>) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    let out = crate::global_env::read_global_variable(env, intern(c"$stderr")?)?;
    let say = |method: &core::ffi::CStr, parts: &[Part]| -> RubyResult<()> {
        let line = crate::errors::message(env, parts)?;
        crate::send_with_arguments(env, out, method, &[line]).map(|_| ())
    };
    if let Some(thread) = thread {
        say(c"puts", &[Part::Inspect(thread), Part::Text(b" terminated with exception (report_on_exception is true):")])?;
    }
    let backtrace = unsafe { crate::exception_object::exception_backtrace(exception.to_bits() as *mut c_void, false) }?;
    if let Some(frames) = Gc::<ArrayObject>::from_value(backtrace) {
        let count = frames.len();
        if count > 0 {
            say(c"puts", &[Part::Text(b"Traceback (most recent call last):")])?;
            let mut index = count.wrapping_sub(1);
            while index > 0 {
                let frame = frames.get(index).unwrap_or(Value::NIL);
                say(
                    c"puts",
                    &[
                        Part::Text(b"        "),
                        Part::Display(Value::from_nonnegative_fixnum(index)),
                        Part::Text(b": from "),
                        Part::Display(frame),
                    ],
                )?;
                index = index.wrapping_sub(1);
            }
            say(c"print", &[Part::Display(frames.get(0).unwrap_or(Value::NIL)), Part::Text(b": ")])?;
        }
    }
    let detail = (|| {
        let options = crate::hash_object::create_hash()?;
        crate::hash_object::store_entry(env, options, intern(c"highlight")?, Value::from_bool(false))?;
        let args = crate::args::Args::push_values(&[options], true)?;
        let method = crate::symbol_object::SymbolRef::expect(intern(c"detailed_message")?);
        crate::value::forward_send(env, exception, method, &args, None, false)
    })();
    if let Ok(message) = detail {
        if crate::object::is_string(message) {
            return say(c"puts", &[Part::Display(message)]);
        }
    }

    // A failing formatter must still leave the original exception visible.
    let message = crate::exception_object::exception_message(env, exception, crate::exception_object::ExceptionMessage::ToS, Value::NIL)?;
    let class = Value::from_bits(crate::object::value_class(exception) as u64);
    say(c"puts", &[Part::Display(message), Part::Text(b" ("), Part::Inspect(class), Part::Text(b")")])
}

fn is_a(env: crate::env::EnvRef, value: Value, class: &core::ffi::CStr) -> RubyResult<bool> {
    let class = crate::top_level_constant(env, class)?;
    Ok(crate::send_with_arguments(env, value, c"is_a?", &[class])?.is_truthy())
}

fn exit_code(env: crate::env::EnvRef, exception: Value, ivar: &core::ffi::CStr, offset: i64) -> RubyResult<c_int> {
    let name = intern(ivar)?;
    let status = crate::instance_variables::access_named_ivar(env, exception, name.to_bits() as *mut c_void, None)?;
    Ok(match status.as_fixnum() {
        Some(code) if (0..=255).contains(&code) => code.wrapping_add(offset) as c_int,
        _ => 1,
    })
}

/// Handles an exception that reached the top of the program or a thread:
/// SystemExit and SignalException end the process with their status; any
/// other is printed (by a thread only when it reports exceptions). With
/// `run_exit_handlers`, the `at_exit` handlers run first, as when a program
/// ends.
pub(crate) fn handle_top_level_exception(env: crate::env::EnvRef, exception: Value, run_exit_handlers: bool) -> RubyResult<()> {
    if is_a(env, exception, c"SystemExit")? {
        let code = exit_code(env, exception, c"@status", 0)?;
        if run_exit_handlers {
            run_at_exit_handlers(env, Some(exception))?;
        }
        nat_rust_clean_up_and_exit(code);
    }
    if is_a(env, exception, c"SignalException")? {
        let signal = exit_code(env, exception, c"@signo", 0)?;
        if run_exit_handlers {
            run_at_exit_handlers(env, Some(exception))?;
        }
        unsafe { nat_terminate_with_signal(signal) };
        nat_rust_clean_up_and_exit(128_i32.wrapping_add(signal));
    }
    let thread = crate::thread_object::current_thread_value();
    if crate::thread_object::is_main_thread(thread) {
        if run_exit_handlers {
            if let Err(exit) = run_at_exit_handlers(env, Some(exception)) {
                let failure = crate::fiber_object::root_exit_exception(env, exit);
                handle_top_level_exception(env, Value::from_bits(failure), false)?;
            }
        }
        print_exception(env, exception, None)
    } else if crate::thread_object::reports_exceptions(thread) {
        print_exception(env, exception, Some(thread))
    } else {
        Ok(())
    }
}

extern "C" {
    fn nat_line_buffer_stdout();
    fn nat_init_stack_sizes();
    fn nat_init_process_title(argc: c_int, argv: *const *const core::ffi::c_char);
    fn nat_terminate_with_signal(signal: c_int);
    fn strlen(text: *const core::ffi::c_char) -> usize;
}

/// `--profile-app`: record a profile and write it at exit.
const PROFILE: u32 = 1;
/// `--print-objects`: keep every object and print the heap at exit.
const PRINT_OBJECTS: u32 = 2;

type ProgramEntry = unsafe extern "C" fn(crate::env::EnvRef, Value, &mut u64) -> crate::Status;

fn argument_string(text: *const core::ffi::c_char) -> RubyResult<Value> {
    unsafe { crate::string_object::string_from_bytes(text.cast(), strlen(text), crate::string_object::utf8_encoding()) }
}

// Initializes the command-line arguments and input globals.
fn set_arguments(env: crate::env::EnvRef, argc: c_int, argv: *const *const core::ffi::c_char) -> RubyResult<()> {
    let count = usize::try_from(argc).unwrap_or(0);
    let (arguments, array) = Gc::<ArrayObject>::create(count)?;
    let mut index = 1;
    while index < count {
        let argument = argument_string(unsafe { argv.add(index).read() })?;
        let _lock = crate::gc::GcLock::new();
        arguments.push(argument);
        index = index.wrapping_add(1);
    }
    let object = Value::from_bits(crate::global_env::global_env().class(crate::object::BuiltinClass::Object) as u64);
    let name = intern(c"ARGV")?;
    crate::constant::nat_rust_assign_constant_locked(None, object, name.to_bits() as *mut c_void, array)?;
    crate::global_env::define_readonly_global(env, intern(c"$*")?, array)?;
    let input = crate::top_level_constant(env, c"ARGF")?;
    crate::global_env::define_readonly_global(env, intern(c"$<")?, input)
}

// Runs each built-in Ruby file (src/*.rb) at startup.
fn load_builtin_files(env: crate::env::EnvRef) {
    let main = Value::from_bits(crate::global_env::global_env().main_obj() as u64);
    for &(name, initializer) in &crate::builtin_files::BUILTIN_FILES {
        let mut outcome = 0;
        let status = unsafe { initializer(env, main, &mut outcome) };
        if !matches!(status, crate::Status::Ok) {
            crate::errors::write_stderr(b"[FATAL] the built-in file ");
            crate::errors::write_stderr(name.to_bytes());
            crate::errors::write_stderr(b".rb failed to load\n");
            crate::abort();
        }
    }
}

/// An executable's `main`: builds the runtime, runs the program's compiled
/// `entry`, and exits with its status. `flags` holds the `--profile-app` and
/// `--print-objects` options.
///
/// # Safety
///
/// Called once, as the process's `main`, with its arguments.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_main(
    argc: c_int,
    argv: *const *const core::ffi::c_char,
    entry: ProgramEntry,
    flags: u32,
) -> c_int {
    if flags & PROFILE != 0 {
        crate::native_profiler::nat_rust_profiler_enable();
    }
    unsafe {
        nat_init_process_title(argc, argv);
        nat_init_stack_sizes();
        nat_line_buffer_stdout();
    }
    let Ok(env) = crate::bootstrap::nat_rust_build_top_env() else {
        crate::errors::write_stderr(b"[FATAL] the runtime failed to start\n");
        nat_rust_clean_up_and_exit(1);
    };
    if argc > 0 {
        let exe = argument_string(unsafe { argv.read() });
        if exe.and_then(|exe| crate::global_env::write_global_variable(env, intern(c"$exe")?, exe)).is_err() {
            crate::errors::write_stderr(b"[FATAL] could not set $exe\n");
            nat_rust_clean_up_and_exit(1);
        }
    }
    load_builtin_files(env);
    crate::module_object::enable_method_added_hooks();
    if crate::value::record_default_coercion_hooks(env).is_err() {
        crate::errors::write_stderr(b"[FATAL] could not find the coercion hooks\n");
        nat_rust_clean_up_and_exit(1);
    }
    unsafe { crate::llvm_runtime::nat_llvm_build_vars(env, 0) };
    if crate::thread_object::start_main_thread(env).is_err() {
        crate::errors::write_stderr(b"[FATAL] could not start the main thread\n");
        nat_rust_clean_up_and_exit(1);
    }
    if flags & PRINT_OBJECTS == 0 {
        crate::gc::nat_rust_heap_set_enabled(true);
    }
    if set_arguments(env, argc, argv).is_err() {
        crate::errors::write_stderr(b"[FATAL] could not set ARGV\n");
        nat_rust_clean_up_and_exit(1);
    }
    let mut result = Value::NIL;
    let code = unsafe { crate::llvm_runtime::nat_rust_eval_program(env, &mut result, entry) };
    if flags & PROFILE != 0 {
        crate::native_profiler::nat_rust_profiler_dump();
    }
    if flags & PRINT_OBJECTS != 0 {
        crate::gc::nat_rust_heap_dump(false);
    }
    nat_rust_clean_up_and_exit(code)
}
