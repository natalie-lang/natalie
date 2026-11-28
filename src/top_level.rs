// What happens when a program, REPL input, or thread finishes: `at_exit`
// handlers, reporting an uncaught exception, and the exit status.

use crate::errors::Part;
use crate::{RubyResult, Value};
use core::ffi::{c_int, c_void};

extern "C" {
    fn nat_rust_clean_up_and_exit(status: c_int) -> !;
}

fn intern(name: &core::ffi::CStr, ne: *mut c_void) -> RubyResult<Value> {
    crate::value::intern_method_name(name, ne)
}

/// Runs the `at_exit` handlers, most recently registered first.
pub(crate) fn run_at_exit_handlers(env: *mut c_void, ne: *mut c_void) -> RubyResult<()> {
    let handlers = crate::global_env::read_global_variable(env, intern(c"$NAT_at_exit_handlers", ne)?, ne)?;
    let Some(handlers) = crate::array_object::ArrayHandle::from_value(handlers) else { return Ok(()) };
    // The script has finished: handlers keep its exception context but don't
    // report the script as their caller.
    let callback_env = unsafe { crate::env::nat_rust_copy_env(env) };
    unsafe { crate::env::set_location(callback_env, core::ptr::null(), 0) };
    loop {
        let length = handlers.len();
        if length == 0 {
            return Ok(());
        }
        let handler = {
            let _lock = crate::gc::GcLock::new();
            let mut value = Value::NIL;
            unsafe { crate::array_storage::nat_rust_array_storage_take_at(handlers.storage, -1, false, &mut value) };
            value
        };
        if unsafe { crate::object::nat_rust_value_type(handler) } != crate::object::PROC {
            continue;
        }
        let block = crate::proc_object::proc_block(handler);
        let mut args = crate::args::NativeArgs::empty();
        let mut payload = 0;
        let status = unsafe {
            crate::block::nat_rust_run_block_checked(
                block, callback_env, core::ptr::addr_of_mut!(args).cast(), core::ptr::null_mut(), Value::NIL, false, ne, &mut payload,
            )
        };
        crate::read_value_outcome(status, payload)?;
    }
}

/// Prints an uncaught exception and its backtrace to `$stderr`, oldest
/// frame first, as MRI does for a dying program or a reporting thread.
pub(crate) fn print_exception(env: *mut c_void, exception: Value, thread: Option<Value>, ne: *mut c_void) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    let out = crate::global_env::read_global_variable(env, intern(c"$stderr", ne)?, ne)?;
    let say = |method: &core::ffi::CStr, parts: &[Part]| -> RubyResult<()> {
        let line = crate::errors::message(env, parts, ne)?;
        crate::send_with_arguments(env, out, method, &[line], ne).map(|_| ())
    };
    if let Some(thread) = thread {
        say(c"puts", &[Part::Inspect(thread), Part::Text(b" terminated with exception (report_on_exception is true):")])?;
    }
    let mut payload = 0;
    let status = unsafe { crate::exception_object::nat_rust_exception_backtrace(exception.to_bits() as *mut c_void, false, ne, &mut payload) };
    let backtrace = crate::read_value_outcome(status, payload)?;
    if let Some(frames) = crate::array_object::ArrayHandle::from_value(backtrace) {
        let count = frames.len();
        if count > 0 {
            say(c"puts", &[Part::Text(b"Traceback (most recent call last):")])?;
            let mut index = count.wrapping_sub(1);
            while index > 0 {
                let frame = frames.get(index).unwrap_or(Value::NIL);
                say(c"puts", &[Part::Text(b"        "), Part::Display(Value::from_nonnegative_fixnum(index)), Part::Text(b": from "), Part::Display(frame)])?;
                index = index.wrapping_sub(1);
            }
            say(c"print", &[Part::Display(frames.get(0).unwrap_or(Value::NIL)), Part::Text(b": ")])?;
        }
    }
    let mut message = 0;
    let status = unsafe {
        crate::exception_object::nat_rust_exception_message(env, exception, crate::exception_object::ExceptionMessage::ToS, Value::NIL, ne, &mut message)
    };
    let message = crate::read_value_outcome(status, message)?;
    let class = Value::from_bits(unsafe { crate::object::nat_rust_value_class(exception) } as u64);
    say(c"puts", &[Part::Display(message), Part::Text(b" ("), Part::Inspect(class), Part::Text(b")")])
}

fn is_a(env: *mut c_void, value: Value, class: &core::ffi::CStr, ne: *mut c_void) -> RubyResult<bool> {
    let class = crate::top_level_constant(env, class, ne)?;
    Ok(crate::send_with_arguments(env, value, c"is_a?", &[class], ne)?.is_truthy())
}

fn exit_code(env: *mut c_void, exception: Value, ivar: &core::ffi::CStr, offset: i64, ne: *mut c_void) -> RubyResult<c_int> {
    let name = intern(ivar, ne)?;
    let status = unsafe { crate::instance_variables::access_named_ivar(env, exception, name.to_bits() as *mut c_void, None, ne) }?;
    Ok(match status.as_fixnum() {
        Some(code) if (0..=255).contains(&code) => code.wrapping_add(offset) as c_int,
        _ => 1,
    })
}

/// Handles an exception that reached the top of the program or a thread:
/// SystemExit and SignalException end the process with their status; any
/// other is printed (by a thread only when it reports exceptions).
pub(crate) fn handle_top_level_exception(env: *mut c_void, exception: Value, run_exit_handlers: bool, ne: *mut c_void) -> RubyResult<()> {
    if is_a(env, exception, c"SystemExit", ne)? {
        let code = exit_code(env, exception, c"@status", 0, ne)?;
        if run_exit_handlers {
            run_at_exit_handlers(env, ne)?;
        }
        unsafe { nat_rust_clean_up_and_exit(code) };
    }
    if is_a(env, exception, c"SignalException", ne)? {
        let code = exit_code(env, exception, c"@signo", 128, ne)?;
        unsafe { nat_rust_clean_up_and_exit(code) };
    }
    let thread = crate::thread_object::current_thread_value();
    if crate::thread_object::is_main_thread(thread) {
        print_exception(env, exception, None, ne)
    } else if crate::thread_object::reports_exceptions(thread) {
        print_exception(env, exception, Some(thread), ne)
    } else {
        Ok(())
    }
}

extern "C" {
    fn nat_rust_start_main_thread(env: *mut c_void, start_of_stack: *mut c_void);
    fn nat_rust_enable_gc();
    fn nat_rust_print_heap();
    fn nat_line_buffer_stdout();
    fn strlen(text: *const core::ffi::c_char) -> usize;
}

/// `--profile-app`: record a profile and write it at exit.
const PROFILE: u32 = 1;
/// `--print-objects`: keep every object and print the heap at exit.
const PRINT_OBJECTS: u32 = 2;

type ProgramEntry = unsafe extern "C" fn(*mut c_void, Value, *mut u64) -> crate::Status;

fn argument_string(text: *const core::ffi::c_char, ne: *mut c_void) -> RubyResult<Value> {
    crate::string_object::string_from_bytes(text.cast(), unsafe { strlen(text) }, crate::string_object::utf8_encoding(), ne)
}

// Sets `$exe` and `ARGV` from the command line.
fn set_arguments(env: *mut c_void, argc: c_int, argv: *const *const core::ffi::c_char, ne: *mut c_void) -> RubyResult<()> {
    let count = usize::try_from(argc).unwrap_or(0);
    if count > 0 {
        let exe = argument_string(unsafe { argv.read() }, ne)?;
        crate::global_env::write_global_variable(env, intern(c"$exe", ne)?, exe, ne)?;
    }
    let (arguments, array) = crate::array_object::ArrayHandle::create(count, ne)?;
    let mut index = 1;
    while index < count {
        let argument = argument_string(unsafe { argv.add(index).read() }, ne)?;
        let _lock = crate::gc::GcLock::new();
        unsafe { arguments.push_locked(argument) };
        index = index.wrapping_add(1);
    }
    let object = Value::from_bits(unsafe { (*crate::global_env::global_env_data()).classes[9] } as u64);
    let name = intern(c"ARGV", ne)?;
    let mut detail = 0;
    let status = unsafe { crate::constant::nat_rust_assign_constant_locked(core::ptr::null_mut(), object, name.to_bits() as *mut c_void, array, ne, &mut detail) };
    crate::read_outcome(status, detail).map(|_| ())
}

// Runs each built-in Ruby file (src/*.rb) at startup.
fn load_builtin_files(env: *mut c_void) {
    let main = Value::from_bits(unsafe { (*crate::global_env::global_env_data()).main_obj } as u64);
    let mut index = 0;
    while let Some(&(name, initializer)) = crate::builtin_files::BUILTIN_FILES.get(index) {
        let mut outcome = 0;
        let status = unsafe { initializer(env, main, &mut outcome) };
        unsafe { crate::llvm_runtime::nat_rust_init_builtin_file(name.as_ptr(), status, outcome) };
        index = index.wrapping_add(1);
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
pub(crate) unsafe extern "C" fn nat_rust_main(argc: c_int, argv: *const *const core::ffi::c_char, entry: ProgramEntry, flags: u32) -> c_int {
    if flags & PROFILE != 0 {
        crate::native_profiler::nat_rust_profiler_enable();
    }
    unsafe { nat_line_buffer_stdout() };
    // A zeroed std::exception_ptr is empty.
    let mut native_exception: u64 = 0;
    let ne = core::ptr::addr_of_mut!(native_exception).cast::<c_void>();
    let mut payload = 0;
    let status = unsafe { crate::bootstrap::nat_rust_build_top_env(ne, &mut payload) };
    let Ok(env) = crate::read_value_outcome(status, payload).map(|env| env.to_bits() as *mut c_void) else {
        unsafe { crate::errors::write_stderr(b"[FATAL] the runtime failed to start\n") };
        unsafe { nat_rust_clean_up_and_exit(1) };
    };
    load_builtin_files(env);
    if crate::value::record_default_coercion_hooks(env, ne).is_err() {
        unsafe { crate::errors::write_stderr(b"[FATAL] could not find the coercion hooks\n") };
        unsafe { nat_rust_clean_up_and_exit(1) };
    }
    unsafe { crate::llvm_runtime::nat_llvm_build_vars(env, 0) };
    let mut start_of_stack = 0usize;
    unsafe { nat_rust_start_main_thread(env, core::ptr::addr_of_mut!(start_of_stack).cast()) };
    if flags & PRINT_OBJECTS == 0 {
        unsafe { nat_rust_enable_gc() };
    }
    if set_arguments(env, argc, argv, ne).is_err() {
        unsafe { crate::errors::write_stderr(b"[FATAL] could not set ARGV\n") };
        unsafe { nat_rust_clean_up_and_exit(1) };
    }
    let mut result = Value::NIL;
    let code = unsafe { crate::llvm_runtime::nat_rust_eval_program(env, &mut result, entry) };
    if flags & PROFILE != 0 {
        crate::native_profiler::nat_rust_profiler_dump();
    }
    if flags & PRINT_OBJECTS != 0 {
        unsafe { nat_rust_print_heap() };
    }
    unsafe { nat_rust_clean_up_and_exit(code) }
}
