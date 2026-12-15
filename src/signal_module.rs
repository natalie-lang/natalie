// Signal.list and Signal.signame.

use crate::{
    format_start,
    hash_object::{create_hash, store_entry},
    value::{coerce_value, ValueConversion},
    RubyResult, Value,
};
use core::ffi::CStr;

// Names and numbers in MRI's listing order. The non-macOS table follows
// Linux on x86-64 and AArch64.
#[cfg(target_os = "macos")]
static SIGNALS: [(&CStr, i64); 34] = [
    (c"EXIT", 0),
    (c"HUP", 1),
    (c"INT", 2),
    (c"QUIT", 3),
    (c"ILL", 4),
    (c"TRAP", 5),
    (c"ABRT", 6),
    (c"IOT", 6),
    (c"EMT", 7),
    (c"FPE", 8),
    (c"KILL", 9),
    (c"BUS", 10),
    (c"SEGV", 11),
    (c"SYS", 12),
    (c"PIPE", 13),
    (c"ALRM", 14),
    (c"TERM", 15),
    (c"URG", 16),
    (c"STOP", 17),
    (c"TSTP", 18),
    (c"CONT", 19),
    (c"CHLD", 20),
    (c"CLD", 20),
    (c"TTIN", 21),
    (c"TTOU", 22),
    (c"IO", 23),
    (c"XCPU", 24),
    (c"XFSZ", 25),
    (c"VTALRM", 26),
    (c"PROF", 27),
    (c"WINCH", 28),
    (c"USR1", 30),
    (c"USR2", 31),
    (c"INFO", 29),
];

#[cfg(not(target_os = "macos"))]
static SIGNALS: [(&CStr, i64); 34] = [
    (c"EXIT", 0),
    (c"HUP", 1),
    (c"INT", 2),
    (c"QUIT", 3),
    (c"ILL", 4),
    (c"TRAP", 5),
    (c"ABRT", 6),
    (c"IOT", 6),
    (c"FPE", 8),
    (c"KILL", 9),
    (c"BUS", 7),
    (c"SEGV", 11),
    (c"SYS", 31),
    (c"PIPE", 13),
    (c"ALRM", 14),
    (c"TERM", 15),
    (c"URG", 23),
    (c"STOP", 19),
    (c"TSTP", 20),
    (c"CONT", 18),
    (c"CHLD", 17),
    (c"CLD", 17),
    (c"TTIN", 21),
    (c"TTOU", 22),
    (c"IO", 29),
    (c"XCPU", 24),
    (c"XFSZ", 25),
    (c"VTALRM", 26),
    (c"PROF", 27),
    (c"WINCH", 28),
    (c"USR1", 10),
    (c"USR2", 12),
    (c"PWR", 30),
    (c"POLL", 29),
];

fn signal_list(env: crate::env::EnvRef) -> RubyResult<Value> {
    let hash = create_hash()?;
    let mut index: usize = 0;
    while let Some(&(name, number)) = SIGNALS.get(index) {
        let key = format_start(name)?;
        store_entry(env, hash, key, Value::from_fixnum(number))?;
        index = index.wrapping_add(1);
    }
    Ok(hash)
}

fn signal_name(env: crate::env::EnvRef, signal: Value) -> RubyResult<Value> {
    let number = coerce_value(env, signal, ValueConversion::Integer)?.as_fixnum();
    let mut index: usize = 0;
    while let Some(&(name, candidate)) = SIGNALS.get(index) {
        if Some(candidate) == number {
            return format_start(name);
        }
        index = index.wrapping_add(1);
    }
    Ok(Value::NIL)
}

crate::rust_method::rust_method!(nat_rust_signal_list_method, |env, _, _, _, _| signal_list(env));
crate::rust_method::rust_method!(nat_rust_signal_signame, |env, _, args, _, _| signal_name(env, args.get(0)));

use crate::{
    env::EnvRef,
    errors::{raise, Part},
    gc::GcCell,
    object::{is_integer, is_string},
    symbol_object::SymbolRef,
    value::call_optional_conversion,
};
use core::ffi::{c_int, c_void};
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Clone, Copy)]
#[repr(i32)]
enum Disposition {
    Callback = 0,
    Ignore = 1,
    SystemDefault = 2,
    Default = 3,
    Exit = 4,
}

#[derive(Clone, Copy)]
struct Trap {
    disposition: Disposition,
    command: Value,
}

static TRAPS: GcCell<[Option<Trap>; 32]> = GcCell::new([None; 32]);
static WATCH_SIGNALS: AtomicBool = AtomicBool::new(false);
static DELIVERING: AtomicBool = AtomicBool::new(false);

extern "C" {
    fn nat_set_signal_handler(signal: c_int, disposition: c_int) -> c_int;
    fn nat_take_pending_signal() -> c_int;
}

fn string_copy(value: Value) -> alloc::vec::Vec<u8> {
    crate::string_object::string_to_vec(value.to_bits() as *mut c_void)
}

fn trap_signal_number(env: EnvRef, signal: Value) -> RubyResult<usize> {
    if is_integer(signal) {
        let number = crate::integer_methods::integer_to_i64(env, signal)?;
        if SIGNALS.iter().any(|&(_, candidate)| number == candidate) {
            return Ok(number as usize);
        }
        return raise(env, c"ArgumentError", &[Part::Text(b"invalid signal number ("), Part::Integer(number), Part::Text(b")")]);
    }
    let string;
    let name = if let Some(symbol) = SymbolRef::from_value(signal) {
        symbol.name()
    } else if is_string(signal) {
        string = string_copy(signal);
        &string
    } else if let Some(value) = call_optional_conversion(env, signal, c"to_str")?.filter(|value| is_string(*value)) {
        string = string_copy(value);
        &string
    } else {
        return raise(
            env,
            c"ArgumentError",
            &[Part::Text(b"bad signal type "), Part::Display(Value::from_bits(crate::object::value_class(signal) as u64))],
        );
    };
    if name.starts_with(b"-") {
        return raise(env, c"ArgumentError", &[Part::Text(b"negative signal name: "), Part::Text(name)]);
    }
    let name = name.strip_prefix(b"SIG").unwrap_or(name);
    for &(candidate, number) in &SIGNALS {
        if name == candidate.to_bytes() {
            return Ok(number as usize);
        }
    }
    raise(env, c"ArgumentError", &[Part::Text(b"unsupported signal 'SIG"), Part::Text(name), Part::Text(b"'")])
}

fn trap_disposition(env: EnvRef, command: Value) -> RubyResult<Disposition> {
    if command.is_nil() {
        return Ok(Disposition::Ignore);
    }
    let string;
    let name = if let Some(symbol) = SymbolRef::from_value(command) {
        symbol.name()
    } else if is_string(command) {
        string = string_copy(command);
        &string
    } else {
        return Ok(Disposition::Callback);
    };
    match name {
        b"IGNORE" | b"SIG_IGN" | b"" => Ok(Disposition::Ignore),
        b"DEFAULT" | b"SIG_DFL" => Ok(Disposition::Default),
        b"SYSTEM_DEFAULT" => Ok(Disposition::SystemDefault),
        b"EXIT" => Ok(Disposition::Exit),
        _ => raise(env, c"ArgumentError", &[Part::Text(b"unsupported command "), Part::Inspect(command)]),
    }
}

fn previous_command(number: usize, previous: Option<Trap>, disposition: Disposition) -> RubyResult<Value> {
    match previous {
        Some(Trap { disposition: Disposition::Default, .. }) => format_start(c"DEFAULT"),
        Some(Trap { disposition: Disposition::SystemDefault, .. }) => format_start(c"SYSTEM_DEFAULT"),
        Some(Trap { disposition: Disposition::Ignore, command }) if !command.is_nil() => format_start(c"IGNORE"),
        Some(Trap { disposition: Disposition::Exit, .. }) => format_start(c"EXIT"),
        Some(trap) => Ok(trap.command),
        None if number == 0 || (number == 13 && matches!(disposition, Disposition::SystemDefault)) => Ok(Value::NIL),
        None if matches!(number, 1 | 2 | 3 | 13 | 14 | 15) => format_start(c"DEFAULT"),
        None => format_start(c"SYSTEM_DEFAULT"),
    }
}

fn install_trap(env: EnvRef, signal: Value, command: Value) -> RubyResult<Value> {
    let number = trap_signal_number(env, signal)?;
    if let Some(&(name, _)) = SIGNALS.iter().find(|&&(name, candidate)| {
        candidate as usize == number && matches!(name.to_bytes(), b"SEGV" | b"BUS" | b"ILL" | b"FPE" | b"VTALRM")
    }) {
        return raise(env, c"ArgumentError", &[Part::Text(b"can't trap reserved signal: SIG"), Part::CText(name)]);
    }
    let disposition = trap_disposition(env, command)?;
    let (error, previous) = TRAPS.with(|traps| {
        // The platform handler only queues a signal. Delivery looks up the
        // installed command under the same GC lock as this update.
        let error = if number == 0 { 0 } else { unsafe { nat_set_signal_handler(number as c_int, disposition as c_int) } };
        (error, if error == 0 { traps[number].replace(Trap { disposition, command }) } else { None })
    });
    if error != 0 {
        return crate::errors::raise_errno_code(env, error);
    }
    if number != 0 && matches!(disposition, Disposition::Callback | Disposition::Exit) {
        WATCH_SIGNALS.store(true, Relaxed);
    }
    previous_command(number, previous, disposition)
}

pub(crate) fn watching_signals() -> bool {
    WATCH_SIGNALS.load(Relaxed)
}

crate::rust_call::rust_call!(nat_rust_signal_has_disposition, |_, _, args| {
    let number = args.get(0).as_fixnum().unwrap_or(0);
    let uncatchable = SIGNALS.iter().any(|&(name, candidate)| candidate == number && matches!(name.to_bytes(), b"KILL" | b"STOP"));
    let registered = TRAPS.with_ref(|traps| traps.get(number as usize).copied().flatten());
    Ok(Value::from_bool(uncatchable || registered.is_some_and(|trap| !matches!(trap.disposition, Disposition::Default))))
});

fn call_trap(env: EnvRef, trap: Trap, number: i64) -> RubyResult<()> {
    match trap.disposition {
        Disposition::Callback => crate::send_with_arguments(env, trap.command, c"call", &[Value::from_fixnum(number)]).map(|_| ()),
        Disposition::Exit if number != 0 => {
            let kernel = crate::top_level_constant(env, c"Kernel")?;
            crate::send_with_arguments(env, kernel, c"exit", &[]).map(|_| ())
        }
        _ => Ok(()),
    }
}

struct SignalDelivery;

impl Drop for SignalDelivery {
    fn drop(&mut self) {
        DELIVERING.store(false, Relaxed);
    }
}

pub(crate) fn deliver_pending(env: EnvRef) -> RubyResult<()> {
    if !crate::thread_object::is_main_thread(crate::thread_object::current_thread_value()) || DELIVERING.load(Relaxed) {
        return Ok(());
    }
    let mut number = unsafe { nat_take_pending_signal() };
    if number == 0 {
        return Ok(());
    }
    DELIVERING.store(true, Relaxed);
    let _delivery = SignalDelivery;
    while number != 0 {
        if let Some(trap) = TRAPS.with_ref(|traps| traps[number as usize]) {
            call_trap(env, trap, number as i64)?;
        }
        number = unsafe { nat_take_pending_signal() };
    }
    Ok(())
}

pub(crate) fn run_exit_trap(env: EnvRef) -> RubyResult<()> {
    if let Some(trap) = TRAPS.with(|traps| traps[0].take()) {
        call_trap(env, trap, 0)?;
    }
    Ok(())
}

/// # Safety
/// The caller supplies the active collector visitor.
pub(crate) unsafe fn trace_roots(visitor: *mut c_void) {
    TRAPS.with_ref(|traps| {
        for trap in traps.iter().flatten() {
            unsafe { crate::gc::nat_rust_visit_value(visitor, trap.command) };
        }
    });
}

crate::rust_method::rust_method!(nat_rust_signal_trap, |env, _, args, _, block| {
    let command = if args.len() == 2 {
        args.get(1)
    } else if block.is_null() {
        return raise(env, c"ArgumentError", &[Part::Text(b"tried to create Proc object without a block")]);
    } else {
        crate::proc_object::new_proc(block.cell())?
    };
    install_trap(env, args.get(0), command)
});
