// Process primitives behind src/process.rb, plus Kernel#spawn.

use crate::{
    rust_call::rust_call,
    args::{nat_rust_argument_value, Args},
    array_object::ArrayHandle,
    array_packer::pack_argument_error_status,
    byte_buffer::Bytes,
    read_outcome, read_value_outcome, responds_to, send_with_arguments, send_without_arguments,
    value::{coerce_value, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};
use core::sync::atomic::{AtomicI64, Ordering};

extern "C" {
    static environ: *const *const c_char;
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn strlen(text: *const c_char) -> usize;
    fn posix_spawnp(
        pid: *mut c_int, file: *const c_char, actions: *const c_void, attributes: *const c_void,
        argv: *const *const c_char, envp: *const *const c_char,
    ) -> c_int;
    fn nat_rust_collect_array_element(array: Value, value: Value, payload: *mut u64) -> Status;
    fn nat_rust_raise_errno_code(env: *mut c_void, code: c_int, payload: *mut u64) -> Status;
}

fn argument_error(env: *mut c_void, message: &[u8]) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe {
        pack_argument_error_status(env, message.as_ptr().cast(), message.len(), &mut detail)
    };
    read_outcome(status, detail).map(|_| ())
}

fn raise_errno(env: *mut c_void, code: c_int) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_raise_errno_code(env, code, &mut detail) };
    read_value_outcome(status, detail)
}

fn string_bytes(string: Value) -> (*const u8, usize) {
    let pointer = string.to_bits() as *mut c_void;
    unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) }
}

fn contains(bytes: *const u8, length: usize, wanted: u8) -> bool {
    let mut index = 0;
    while index < length {
        if unsafe { bytes.wrapping_add(index).read() } == wanted {
            return true;
        }
        index = index.wrapping_add(1);
    }
    false
}

fn append(buffer: &mut Bytes, bytes: *const u8, length: usize) {
    let mut index = 0;
    while index < length {
        buffer.push(unsafe { bytes.wrapping_add(index).read() });
        index = index.wrapping_add(1);
    }
}

// NUL-separated strings, turned into a null-terminated pointer array once
// the buffer stops growing.
struct StringList {
    bytes: Bytes,
    count: usize,
    pointers: *mut *const c_char,
}

impl StringList {
    fn new() -> Self {
        Self { bytes: Bytes::new(), count: 0, pointers: core::ptr::null_mut() }
    }

    fn push(&mut self, bytes: *const u8, length: usize) {
        append(&mut self.bytes, bytes, length);
        self.bytes.push(0);
        self.count = self.count.wrapping_add(1);
    }

    fn pointers(&mut self) -> *const *const c_char {
        let size = self.count.wrapping_add(1).wrapping_mul(core::mem::size_of::<*const c_char>());
        self.pointers = unsafe { malloc(size) }.cast();
        if self.pointers.is_null() {
            return core::ptr::null();
        }
        let mut offset = 0;
        let mut index = 0;
        while index < self.count {
            let start = self.bytes.data.wrapping_add(offset);
            unsafe { self.pointers.wrapping_add(index).write(start.cast()) };
            offset = offset.wrapping_add(unsafe { strlen(start.cast()) }).wrapping_add(1);
            index = index.wrapping_add(1);
        }
        unsafe { self.pointers.wrapping_add(self.count).write(core::ptr::null()) };
        self.pointers
    }
}

impl Drop for StringList {
    fn drop(&mut self) {
        unsafe { free(self.pointers.cast()) };
    }
}

fn environment(env: *mut c_void, hash: Value) -> RubyResult<StringList> {
    let mut list = StringList::new();
    let mut entry = unsafe { environ };
    while !entry.is_null() && !unsafe { entry.read() }.is_null() {
        let pair = unsafe { entry.read() };
        list.push(pair.cast(), unsafe { strlen(pair) });
        entry = entry.wrapping_add(1);
    }
    let pairs = send_without_arguments(env, hash, c"to_a")?;
    let mut index = 0;
    while let Some(pair) = ArrayHandle::from_value(pairs).and_then(|array| array.get(index)) {
        let pair = ArrayHandle::from_value(pair);
        let name = pair.as_ref().and_then(|pair| pair.get(0)).unwrap_or(Value::NIL);
        let value = pair.as_ref().and_then(|pair| pair.get(1)).unwrap_or(Value::NIL);
        let name = coerce_value(env, name, ValueConversion::String)?;
        let (name_bytes, name_length) = string_bytes(name);
        if contains(name_bytes, name_length, b'=') {
            let mut message = Bytes::new();
            message.extend(b"environment name contains a equal : ");
            append(&mut message, name_bytes, name_length);
            let mut detail = 0;
            let status = unsafe {
                pack_argument_error_status(env, message.data.cast(), message.length, &mut detail)
            };
            read_outcome(status, detail)?;
        }
        if contains(name_bytes, name_length, 0) {
            argument_error(env, b"string contains null byte")?;
        }
        let value = coerce_value(env, value, ValueConversion::String)?;
        let (value_bytes, value_length) = string_bytes(value);
        if contains(value_bytes, value_length, 0) {
            argument_error(env, b"string contains null byte")?;
        }
        let mut combined = Bytes::new();
        append(&mut combined, name_bytes, name_length);
        combined.push(b'=');
        append(&mut combined, value_bytes, value_length);
        list.push(combined.data, combined.length);
        index = index.wrapping_add(1);
    }
    Ok(list)
}

// A command string runs through the shell when it uses quoting,
// expansion, or redirection. Otherwise it splits on whitespace.
fn command_words(bytes: *const u8, length: usize, words: &mut StringList) -> bool {
    let mut index = 0;
    while index < length {
        if matches!(unsafe { bytes.wrapping_add(index).read() }, b'"' | b'\'' | b'$' | b'<' | b'>') {
            return false;
        }
        index = index.wrapping_add(1);
    }
    index = 0;
    while index < length {
        while index < length && unsafe { bytes.wrapping_add(index).read() }.is_ascii_whitespace() {
            index = index.wrapping_add(1);
        }
        let start = index;
        while index < length && !unsafe { bytes.wrapping_add(index).read() }.is_ascii_whitespace() {
            index = index.wrapping_add(1);
        }
        if index > start {
            words.push(bytes.wrapping_add(start), index.wrapping_sub(start));
        }
    }
    true
}

pub(crate) unsafe fn spawn(env: *mut c_void, args: *const c_void) -> RubyResult<Value> {
    let count = unsafe { Args::count(args) };
    let mut first = 0;
    let mut environment_list = None;
    if count >= 1 {
        let candidate = unsafe { nat_rust_argument_value(args, 0) };
        if responds_to(env, candidate, c"to_hash")? {
            let hash = coerce_value(env, candidate, ValueConversion::Hash)?;
            environment_list = Some(environment(env, hash)?);
            first = 1;
        }
    }
    if count <= first {
        argument_error(env, b"wrong number of arguments (given 0, expected 1+)")?;
    }

    let mut words = StringList::new();
    let mut program = StringList::new();
    if count == first.wrapping_add(1) {
        let command = coerce_value(env, unsafe { nat_rust_argument_value(args, first) }, ValueConversion::String)?;
        let (bytes, length) = string_bytes(command);
        if command_words(bytes, length, &mut words) {
            if words.count == 0 {
                return raise_errno(env, 2);
            }
            let first_word = words.bytes.data;
            program.push(first_word, unsafe { strlen(first_word.cast()) });
        } else {
            words.push(b"sh".as_ptr(), 2);
            words.push(b"-c".as_ptr(), 2);
            words.push(bytes, length);
            program.push(b"/bin/sh".as_ptr(), 7);
        }
    } else {
        let mut index = first;
        while index < count {
            let word = coerce_value(env, unsafe { nat_rust_argument_value(args, index) }, ValueConversion::String)?;
            let (bytes, length) = string_bytes(word);
            words.push(bytes, length);
            if index == first {
                program.push(bytes, length);
            }
            index = index.wrapping_add(1);
        }
    }

    let argv = words.pointers();
    let envp = match environment_list.as_mut() {
        Some(list) => list.pointers(),
        None => unsafe { environ },
    };
    let mut pid: c_int = 0;
    let result = unsafe {
        posix_spawnp(&mut pid, program.bytes.data.cast(), core::ptr::null(), core::ptr::null(), argv, envp)
    };
    if result != 0 {
        return raise_errno(env, result);
    }
    Ok(Value::from_fixnum(pid as i64))
}

#[repr(C)]
struct TimeSpec {
    seconds: i64,
    nanoseconds: core::ffi::c_long,
}

// Reads tv_usec as its low 32 bits, which holds on little-endian macOS
// (32-bit suseconds_t plus padding) and Linux (64-bit suseconds_t).
#[repr(C)]
pub(crate) struct TimeValue {
    seconds: i64,
    microseconds: i32,
    padding: i32,
}

impl TimeValue {
    pub(crate) const ZERO: Self = Self { seconds: 0, microseconds: 0, padding: 0 };
}

#[repr(C)]
pub(crate) struct ResourceUsage {
    pub(crate) user_time: TimeValue,
    pub(crate) system_time: TimeValue,
    pub(crate) counters: [core::ffi::c_long; 14],
}

#[repr(C)]
struct ResourceLimit {
    current: u64,
    maximum: u64,
}

// struct passwd and struct group both start with two char pointers before
// the numeric id on macOS and Linux.
#[repr(C)]
struct IdEntry {
    name: *const c_char,
    password: *const c_char,
    id: u32,
}

#[cfg(target_os = "macos")]
const NGROUPS_MAX_NAME: c_int = 4;
#[cfg(not(target_os = "macos"))]
const NGROUPS_MAX_NAME: c_int = 3;

extern "C" {
    fn getpid() -> c_int;
    fn getppid() -> c_int;
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn getgid() -> u32;
    fn getegid() -> u32;
    fn setreuid(real: u32, effective: u32) -> c_int;
    fn setregid(real: u32, effective: u32) -> c_int;
    fn getpwnam(name: *const c_char) -> *const IdEntry;
    fn getgrnam(name: *const c_char) -> *const IdEntry;
    fn getpgid(pid: c_int) -> c_int;
    fn getpgrp() -> c_int;
    fn setpgid(pid: c_int, group: c_int) -> c_int;
    fn setsid() -> c_int;
    fn getsid(pid: c_int) -> c_int;
    fn getpriority(which: c_int, who: u32) -> c_int;
    fn getrlimit(resource: c_int, limit: *mut ResourceLimit) -> c_int;
    fn clock_gettime(clock: c_int, time: *mut TimeSpec) -> c_int;
    // macOS's extended getgroups reports groups beyond the legacy limit.
    #[cfg_attr(target_os = "macos", link_name = "getgroups$DARWIN_EXTSN")]
    fn getgroups(size: c_int, list: *mut u32) -> c_int;
    fn kill(pid: c_int, signal: c_int) -> c_int;
    fn sysconf(name: c_int) -> core::ffi::c_long;
    pub(crate) fn getrusage(who: c_int, usage: *mut ResourceUsage) -> c_int;
    fn waitpid(pid: c_int, status: *mut c_int, flags: c_int) -> c_int;
    fn fork() -> c_int;
    fn nat_rust_gc_reset_lock_after_fork();
    fn exit(status: c_int) -> !;
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut c_int;
    fn nat_rust_env_errno(env: *mut c_void, payload: *mut u64) -> Status;
}

const FIXNUM_LIMIT: i64 = 1 << 62;

fn integer(number: i64) -> RubyResult<Value> {
    if number >= FIXNUM_LIMIT.wrapping_neg() && number < FIXNUM_LIMIT {
        return Ok(Value::from_fixnum(number));
    }
    crate::integer_methods::box_integer_magnitude(number.unsigned_abs(), number < 0)
}

fn integer_argument(env: *mut c_void, value: Value) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => crate::integer_methods::integer_error(env, c"RangeError", c"bignum too big to convert into 'long'"),
    }
}

fn errno_error(env: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_env_errno(env, &mut detail) };
    read_value_outcome(status, detail)
}

fn checked(env: *mut c_void, result: c_int) -> RubyResult<Value> {
    if result < 0 {
        return errno_error(env);
    }
    Ok(Value::from_fixnum(result as i64))
}

fn collect(values: &[Value]) -> RubyResult<Value> {
    let (_, array) = ArrayHandle::create(values.len())?;
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        let mut detail = 0;
        let status = unsafe { nat_rust_collect_array_element(array, value, &mut detail) };
        read_outcome(status, detail)?;
        index = index.wrapping_add(1);
    }
    Ok(array)
}

const MICROSECONDS: f64 = 1e6;
const NANOSECONDS: f64 = 1e9;

fn seconds(time: &TimeValue) -> RubyResult<Value> {
    crate::float_object::box_float(time.seconds as f64 + time.microseconds as f64 / MICROSECONDS)
}

fn id_for_name(
    env: *mut c_void, name: Value, group: bool, ) -> RubyResult<Value> {
    let name = coerce_value(env, name, ValueConversion::String)?;
    let (bytes, length) = string_bytes(name);
    let mut copy = Bytes::new();
    append(&mut copy, bytes, length);
    copy.push(0);
    let entry = unsafe { if group { getgrnam(copy.data.cast()) } else { getpwnam(copy.data.cast()) } };
    if entry.is_null() {
        return Ok(Value::NIL);
    }
    Ok(Value::from_fixnum(unsafe { (*entry).id } as i64))
}

fn groups(env: *mut c_void) -> RubyResult<Value> {
    let size = unsafe { getgroups(0, core::ptr::null_mut()) };
    if size < 0 {
        return errno_error(env);
    }
    let list: *mut u32 = unsafe { malloc((size as usize).wrapping_add(1).wrapping_mul(4)) }.cast();
    let size = unsafe { getgroups(size, list) };
    let result = (|| {
        if size < 0 {
            return errno_error(env);
        }
        let (_, array) = ArrayHandle::create(size as usize)?;
        let mut index = 0;
        while index < size as usize {
            let id = Value::from_fixnum(unsafe { list.wrapping_add(index).read() } as i64);
            let mut detail = 0;
            let status = unsafe { nat_rust_collect_array_element(array, id, &mut detail) };
            read_outcome(status, detail)?;
            index = index.wrapping_add(1);
        }
        Ok(array)
    })();
    unsafe { free(list.cast()) };
    result
}

enum ProcessOperation {
    Pid,
    ParentPid,
    UserId,
    EffectiveUserId,
    GroupId,
    EffectiveGroupId,
    SetUserIds,
    SetGroupIds,
    ProcessGroup,
    CurrentProcessGroup,
    ResetProcessGroup,
    NewSession,
    Priority,
    ResourceLimits,
    Session,
    Clock,
    Groups,
    Kill,
    MaxGroups,
    SetMaxGroups,
    Times,
    Wait,
    Fork,
    Exit,
    ToInteger,
}

fn operate(
    env: *mut c_void, operation: ProcessOperation, first: Value, second: Value, ) -> RubyResult<Value> {
    use ProcessOperation::*;
    let int = |value| integer_argument(env, value);
    match operation {
        Pid => Ok(Value::from_fixnum(unsafe { getpid() } as i64)),
        ParentPid => Ok(Value::from_fixnum(unsafe { getppid() } as i64)),
        UserId => Ok(Value::from_fixnum(unsafe { getuid() } as i64)),
        EffectiveUserId => Ok(Value::from_fixnum(unsafe { geteuid() } as i64)),
        GroupId => Ok(Value::from_fixnum(unsafe { getgid() } as i64)),
        EffectiveGroupId => Ok(Value::from_fixnum(unsafe { getegid() } as i64)),
        SetUserIds => {
            let real = resolve_id(env, first, false)?;
            let effective = resolve_id(env, second, false)?;
            checked(env, unsafe { setreuid(real, effective) })
        }
        SetGroupIds => {
            let real = resolve_id(env, first, true)?;
            let effective = resolve_id(env, second, true)?;
            checked(env, unsafe { setregid(real, effective) })
        }
        ProcessGroup => {
            let pid = int(first)? as c_int;
            checked(env, unsafe { getpgid(pid) })
        }
        CurrentProcessGroup => Ok(Value::from_fixnum(unsafe { getpgrp() } as i64)),
        ResetProcessGroup => checked(env, unsafe { setpgid(0, 0) }),
        NewSession => checked(env, unsafe { setsid() }),
        Session => {
            let pid = int(first)? as c_int;
            checked(env, unsafe { getsid(pid) })
        }
        Priority => {
            let (which, who) = (int(first)? as c_int, int(second)? as u32);
            unsafe { errno_location().write(0) };
            let priority = unsafe { getpriority(which, who) };
            if unsafe { errno_location().read() } != 0 {
                return errno_error(env);
            }
            Ok(Value::from_fixnum(priority as i64))
        }
        ResourceLimits => {
            let resource = int(first)? as c_int;
            let mut limit = ResourceLimit { current: 0, maximum: 0 };
            if unsafe { getrlimit(resource, &mut limit) } < 0 {
                return errno_error(env);
            }
            let current = integer(limit.current as i64)?;
            let maximum = integer(limit.maximum as i64)?;
            crate::array_object::array_pair(current, maximum)
        }
        Clock => {
            let clock = int(first)? as c_int;
            let mut time = TimeSpec { seconds: 0, nanoseconds: 0 };
            if unsafe { clock_gettime(clock, &mut time) } < 0 {
                return errno_error(env);
            }
            crate::float_object::box_float(time.seconds as f64 + time.nanoseconds as f64 / NANOSECONDS)
        }
        Groups => groups(env),
        Kill => {
            let (signal, pid) = (int(first)? as c_int, int(second)? as c_int);
            checked(env, unsafe { kill(pid, signal) })
        }
        MaxGroups => Ok(Value::from_fixnum(max_groups())),
        SetMaxGroups => {
            let limit = coerce_value(env, first, ValueConversion::Integer)?;
            match limit.as_fixnum() {
                Some(count) if count > 0 => {
                    let ceiling = unsafe { sysconf(NGROUPS_MAX_NAME) } as i64;
                    let limit = count.min(ceiling);
                    if cfg!(debug_assertions) {
                        MAX_GROUPS.swap(limit, Ordering::Relaxed);
                    } else {
                        MAX_GROUPS.store(limit, Ordering::Relaxed);
                    }
                    Ok(first)
                }
                _ => {
                    let inspected = send_with_arguments(env, limit, c"inspect", &[])?;
                    raise_message(env, c"maxgroups ", inspected, c" should be positive")
                }
            }
        }
        Times => {
            let empty = || ResourceUsage {
                user_time: TimeValue::ZERO,
                system_time: TimeValue::ZERO,
                counters: [0; 14],
            };
            let (mut own, mut children) = (empty(), empty());
            if unsafe { getrusage(0, &mut own) } < 0 || unsafe { getrusage(-1, &mut children) } < 0 {
                return errno_error(env);
            }
            let values = [
                seconds(&own.user_time)?,
                seconds(&own.system_time)?,
                seconds(&children.user_time)?,
                seconds(&children.system_time)?,
            ];
            collect(&values)
        }
        Wait => {
            let pid = int(first)? as c_int;
            let flags = if second.is_nil() { 0 } else { int(second)? as c_int };
            let mut status: c_int = 0;
            let result = unsafe { waitpid(pid, &mut status, flags) };
            if result < 0 {
                return errno_error(env);
            }
            if result > 0 {
                set_process_status(env, result, status)?;
            }
            Ok(Value::from_fixnum(result as i64))
        }
        Fork => {
            // Hold the collector's lock across fork() so no other thread owns
            // it in the child, where that thread no longer exists. The child
            // can't unlock a mutex its thread didn't lock (on macOS the
            // thread's identity changes), so it starts a fresh one instead.
            let lock = crate::gc::GcLock::new();
            let pid = unsafe { fork() };
            if pid == 0 {
                core::mem::forget(lock);
                unsafe {
                    nat_rust_gc_reset_lock_after_fork();
                    crate::thread_object::nat_rust_thread_reset_after_fork();
                }
            } else {
                drop(lock);
            }
            checked(env, pid)
        }
        Exit => {
            let status = int(first)? as c_int;
            unsafe { exit(status) }
        }
        ToInteger => coerce_value(env, first, ValueConversion::Integer),
    }
}

// Process.maxgroups after Process.maxgroups=, or zero for the system limit.
static MAX_GROUPS: AtomicI64 = AtomicI64::new(0);

fn max_groups() -> i64 {
    // Use an atomic operation with no invalid-ordering panic path in debug.
    let stored = if cfg!(debug_assertions) {
        MAX_GROUPS.fetch_add(0, Ordering::Relaxed)
    } else {
        MAX_GROUPS.load(Ordering::Relaxed)
    };
    if stored > 0 { stored } else { unsafe { sysconf(NGROUPS_MAX_NAME) as i64 } }
}

fn raise_message(
    env: *mut c_void, prefix: &core::ffi::CStr, detail: Value, suffix: &core::ffi::CStr, ) -> RubyResult<Value> {
    let message = crate::format_start(prefix)?;
    send_with_arguments(env, message, c"<<", &[detail])?;
    send_with_arguments(env, message, c"<<", &[crate::format_start(suffix)?])?;
    let class = crate::top_level_constant(env, c"ArgumentError")?;
    let exception = send_with_arguments(env, class, c"new", &[message])?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }
}

// A user or group id, looking a String up by name.
fn resolve_id(env: *mut c_void, value: Value, group: bool) -> RubyResult<u32> {
    if unsafe { crate::object::is_string(value) } {
        let id = id_for_name(env, value, group)?;
        if id.is_nil() {
            let prefix = if group { c"can't find group for " } else { c"can't find user for " };
            raise_message(env, prefix, value, c"")?;
        }
        return Ok(id.as_fixnum().unwrap_or(0) as u32);
    }
    Ok(integer_argument(env, value)? as u32)
}

rust_call!(nat_rust_process_pid, |env, _, args| operate(env, ProcessOperation::Pid, args.get(0), args.get(1)));
rust_call!(nat_rust_process_parent_pid, |env, _, args| operate(env, ProcessOperation::ParentPid, args.get(0), args.get(1)));
rust_call!(nat_rust_process_uid, |env, _, args| operate(env, ProcessOperation::UserId, args.get(0), args.get(1)));
rust_call!(nat_rust_process_euid, |env, _, args| operate(env, ProcessOperation::EffectiveUserId, args.get(0), args.get(1)));
rust_call!(nat_rust_process_gid, |env, _, args| operate(env, ProcessOperation::GroupId, args.get(0), args.get(1)));
rust_call!(nat_rust_process_egid, |env, _, args| operate(env, ProcessOperation::EffectiveGroupId, args.get(0), args.get(1)));
rust_call!(nat_rust_process_set_user_ids, |env, _, args| operate(env, ProcessOperation::SetUserIds, args.get(0), args.get(1)));
rust_call!(nat_rust_process_set_group_ids, |env, _, args| operate(env, ProcessOperation::SetGroupIds, args.get(0), args.get(1)));
rust_call!(nat_rust_process_getpgid, |env, _, args| operate(env, ProcessOperation::ProcessGroup, args.get(0), args.get(1)));
rust_call!(nat_rust_process_getpgrp, |env, _, args| operate(env, ProcessOperation::CurrentProcessGroup, args.get(0), args.get(1)));
rust_call!(nat_rust_process_setpgrp, |env, _, args| operate(env, ProcessOperation::ResetProcessGroup, args.get(0), args.get(1)));
rust_call!(nat_rust_process_setsid, |env, _, args| operate(env, ProcessOperation::NewSession, args.get(0), args.get(1)));
rust_call!(nat_rust_process_getpriority, |env, _, args| operate(env, ProcessOperation::Priority, args.get(0), args.get(1)));
rust_call!(nat_rust_process_getrlimit, |env, _, args| operate(env, ProcessOperation::ResourceLimits, args.get(0), args.get(1)));
rust_call!(nat_rust_process_getsid, |env, _, args| operate(env, ProcessOperation::Session, args.get(0), args.get(1)));
rust_call!(nat_rust_process_clock_gettime, |env, _, args| operate(env, ProcessOperation::Clock, args.get(0), args.get(1)));
rust_call!(nat_rust_process_groups, |env, _, args| operate(env, ProcessOperation::Groups, args.get(0), args.get(1)));
rust_call!(nat_rust_process_kill, |env, _, args| operate(env, ProcessOperation::Kill, args.get(0), args.get(1)));
rust_call!(nat_rust_process_max_groups, |env, _, args| operate(env, ProcessOperation::MaxGroups, args.get(0), args.get(1)));
rust_call!(nat_rust_process_set_max_groups, |env, _, args| operate(env, ProcessOperation::SetMaxGroups, args.get(0), args.get(1)));
rust_call!(nat_rust_process_times, |env, _, args| operate(env, ProcessOperation::Times, args.get(0), args.get(1)));
rust_call!(nat_rust_process_wait, |env, _, args| operate(env, ProcessOperation::Wait, args.get(0), args.get(1)));
rust_call!(nat_rust_process_fork, |env, _, args| operate(env, ProcessOperation::Fork, args.get(0), args.get(1)));
rust_call!(nat_rust_process_exit, |env, _, args| operate(env, ProcessOperation::Exit, args.get(0), args.get(1)));
rust_call!(nat_rust_process_to_integer, |env, _, args| operate(env, ProcessOperation::ToInteger, args.get(0), args.get(1)));

/// Sets `$?` to a Process::Status for a child's wait status.
pub(crate) fn set_process_status(env: *mut c_void, pid: c_int, status: c_int) -> RubyResult<()> {
    let process = crate::top_level_constant(env, c"Process")?;
    let class = unsafe { crate::constant::own_constant_value(process.to_bits() as *mut c_void, c"Status") };
    let object = crate::send_with_arguments(env, Value::from_bits(class as u64), c"new", &[])?;
    let exit_status = (status >> 8) & 0xff;
    let fields: [(&core::ffi::CStr, i64); 3] = [(c"@to_i", status as i64), (c"@exitstatus", exit_status as i64), (c"@pid", pid as i64)];
    let mut index = 0;
    while let Some(&(ivar, value)) = fields.get(index) {
        let ivar = crate::value::intern_method_name(ivar)?;
        unsafe { crate::instance_variables::access_named_ivar(env, object, ivar.to_bits() as *mut c_void, Some(Value::from_fixnum(value))) }?;
        index = index.wrapping_add(1);
    }
    let global = crate::value::intern_method_name(c"$?")?;
    crate::global_env::define_readonly_global(env, global, object)
}
