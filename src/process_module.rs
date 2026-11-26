// Process primitives behind src/process.rb, plus Kernel#spawn.

use crate::{
    rust_call::rust_call,
    args::{nat_rust_argument_value, Args},
    array_object::ArrayHandle,
    array_packer::nat_rust_pack_argument_error,
    byte_buffer::Bytes,
    read_outcome, read_value_outcome, responds_to, send_with_arguments, send_without_arguments,
    value::{coerce_value, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};

extern "C" {
    static environ: *const *const c_char;
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn strlen(text: *const c_char) -> usize;
    fn posix_spawnp(
        pid: *mut c_int, file: *const c_char, actions: *const c_void, attributes: *const c_void,
        argv: *const *const c_char, envp: *const *const c_char,
    ) -> c_int;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
    fn nat_rust_value_is_string(value: Value) -> bool;
    fn nat_rust_collect_array_element(array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_raise_errno_code(env: *mut c_void, code: c_int, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

fn argument_error(env: *mut c_void, message: &[u8], native_exception: *mut c_void) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_pack_argument_error(env, message.as_ptr().cast(), message.len(), native_exception, &mut detail)
    };
    read_outcome(status, detail).map(|_| ())
}

fn raise_errno(env: *mut c_void, code: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_raise_errno_code(env, code, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn string_bytes(string: Value) -> (*const u8, usize) {
    let pointer = string.to_bits() as *mut c_void;
    unsafe { (nat_rust_string_bytes(pointer), nat_rust_string_length(pointer)) }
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

fn environment(env: *mut c_void, hash: Value, native_exception: *mut c_void) -> RubyResult<StringList> {
    let mut list = StringList::new();
    let mut entry = unsafe { environ };
    while !entry.is_null() && !unsafe { entry.read() }.is_null() {
        let pair = unsafe { entry.read() };
        list.push(pair.cast(), unsafe { strlen(pair) });
        entry = entry.wrapping_add(1);
    }
    let pairs = send_without_arguments(env, hash, c"to_a", native_exception)?;
    let mut index = 0;
    while let Some(pair) = ArrayHandle::from_value(pairs).and_then(|array| array.get(index)) {
        let pair = ArrayHandle::from_value(pair);
        let name = pair.as_ref().and_then(|pair| pair.get(0)).unwrap_or(Value::NIL);
        let value = pair.as_ref().and_then(|pair| pair.get(1)).unwrap_or(Value::NIL);
        let name = coerce_value(env, name, ValueConversion::String, native_exception)?;
        let (name_bytes, name_length) = string_bytes(name);
        if contains(name_bytes, name_length, b'=') {
            let mut message = Bytes::new();
            message.extend(b"environment name contains a equal : ");
            append(&mut message, name_bytes, name_length);
            let mut detail = 0;
            let status = unsafe {
                nat_rust_pack_argument_error(env, message.data.cast(), message.length, native_exception, &mut detail)
            };
            read_outcome(status, detail)?;
        }
        if contains(name_bytes, name_length, 0) {
            argument_error(env, b"string contains null byte", native_exception)?;
        }
        let value = coerce_value(env, value, ValueConversion::String, native_exception)?;
        let (value_bytes, value_length) = string_bytes(value);
        if contains(value_bytes, value_length, 0) {
            argument_error(env, b"string contains null byte", native_exception)?;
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

pub(crate) unsafe fn spawn(env: *mut c_void, args: *const c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let count = unsafe { Args::count(args) };
    let mut first = 0;
    let mut environment_list = None;
    if count >= 1 {
        let candidate = unsafe { nat_rust_argument_value(args, 0) };
        if responds_to(env, candidate, c"to_hash", native_exception)? {
            let hash = coerce_value(env, candidate, ValueConversion::Hash, native_exception)?;
            environment_list = Some(environment(env, hash, native_exception)?);
            first = 1;
        }
    }
    if count <= first {
        argument_error(env, b"wrong number of arguments (given 0, expected 1+)", native_exception)?;
    }

    let mut words = StringList::new();
    let mut program = StringList::new();
    if count == first.wrapping_add(1) {
        let command = coerce_value(env, unsafe { nat_rust_argument_value(args, first) }, ValueConversion::String, native_exception)?;
        let (bytes, length) = string_bytes(command);
        if command_words(bytes, length, &mut words) {
            if words.count == 0 {
                return raise_errno(env, 2, native_exception);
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
            let word = coerce_value(env, unsafe { nat_rust_argument_value(args, index) }, ValueConversion::String, native_exception)?;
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
        return raise_errno(env, result, native_exception);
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
    fn getgroups(size: c_int, list: *mut u32) -> c_int;
    fn kill(pid: c_int, signal: c_int) -> c_int;
    fn sysconf(name: c_int) -> core::ffi::c_long;
    pub(crate) fn getrusage(who: c_int, usage: *mut ResourceUsage) -> c_int;
    fn waitpid(pid: c_int, status: *mut c_int, flags: c_int) -> c_int;
    fn fork() -> c_int;
    fn exit(status: c_int) -> !;
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut c_int;
    fn nat_rust_env_errno(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_set_process_status(env: *mut c_void, pid: c_int, status: c_int, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

const FIXNUM_LIMIT: i64 = 1 << 62;

fn integer(number: i64, native_exception: *mut c_void) -> RubyResult<Value> {
    if number >= FIXNUM_LIMIT.wrapping_neg() && number < FIXNUM_LIMIT {
        return Ok(Value::from_fixnum(number));
    }
    crate::integer_methods::box_integer_magnitude(number.unsigned_abs(), number < 0, native_exception)
}

fn integer_argument(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer, native_exception)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => crate::integer_methods::integer_error(env, c"RangeError", c"bignum too big to convert into 'long'", native_exception),
    }
}

fn errno_error(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_env_errno(env, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn checked(env: *mut c_void, result: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    if result < 0 {
        return errno_error(env, native_exception);
    }
    Ok(Value::from_fixnum(result as i64))
}

fn collect(values: &[Value], native_exception: *mut c_void) -> RubyResult<Value> {
    let (_, array) = ArrayHandle::create(values.len(), native_exception)?;
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        let mut detail = 0;
        let status = unsafe { nat_rust_collect_array_element(array, value, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        index = index.wrapping_add(1);
    }
    Ok(array)
}

const MICROSECONDS: f64 = 1e6;
const NANOSECONDS: f64 = 1e9;

fn seconds(time: &TimeValue, native_exception: *mut c_void) -> RubyResult<Value> {
    crate::float_object::box_float(time.seconds as f64 + time.microseconds as f64 / MICROSECONDS, native_exception)
}

fn id_for_name(
    env: *mut c_void, name: Value, group: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let name = coerce_value(env, name, ValueConversion::String, native_exception)?;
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

fn groups(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let size = unsafe { getgroups(0, core::ptr::null_mut()) };
    if size < 0 {
        return errno_error(env, native_exception);
    }
    let list: *mut u32 = unsafe { malloc((size as usize).wrapping_add(1).wrapping_mul(4)) }.cast();
    let size = unsafe { getgroups(size, list) };
    let result = (|| {
        if size < 0 {
            return errno_error(env, native_exception);
        }
        let (_, array) = ArrayHandle::create(size as usize, native_exception)?;
        let mut index = 0;
        while index < size as usize {
            let id = Value::from_fixnum(unsafe { list.wrapping_add(index).read() } as i64);
            let mut detail = 0;
            let status = unsafe { nat_rust_collect_array_element(array, id, native_exception, &mut detail) };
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
    env: *mut c_void, operation: ProcessOperation, first: Value, second: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    use ProcessOperation::*;
    let int = |value| integer_argument(env, value, native_exception);
    match operation {
        Pid => Ok(Value::from_fixnum(unsafe { getpid() } as i64)),
        ParentPid => Ok(Value::from_fixnum(unsafe { getppid() } as i64)),
        UserId => Ok(Value::from_fixnum(unsafe { getuid() } as i64)),
        EffectiveUserId => Ok(Value::from_fixnum(unsafe { geteuid() } as i64)),
        GroupId => Ok(Value::from_fixnum(unsafe { getgid() } as i64)),
        EffectiveGroupId => Ok(Value::from_fixnum(unsafe { getegid() } as i64)),
        SetUserIds => {
            let real = resolve_id(env, first, false, native_exception)?;
            let effective = resolve_id(env, second, false, native_exception)?;
            checked(env, unsafe { setreuid(real, effective) }, native_exception)
        }
        SetGroupIds => {
            let real = resolve_id(env, first, true, native_exception)?;
            let effective = resolve_id(env, second, true, native_exception)?;
            checked(env, unsafe { setregid(real, effective) }, native_exception)
        }
        ProcessGroup => {
            let pid = int(first)? as c_int;
            checked(env, unsafe { getpgid(pid) }, native_exception)
        }
        CurrentProcessGroup => Ok(Value::from_fixnum(unsafe { getpgrp() } as i64)),
        ResetProcessGroup => checked(env, unsafe { setpgid(0, 0) }, native_exception),
        NewSession => checked(env, unsafe { setsid() }, native_exception),
        Session => {
            let pid = int(first)? as c_int;
            checked(env, unsafe { getsid(pid) }, native_exception)
        }
        Priority => {
            let (which, who) = (int(first)? as c_int, int(second)? as u32);
            unsafe { errno_location().write(0) };
            let priority = unsafe { getpriority(which, who) };
            if unsafe { errno_location().read() } != 0 {
                return errno_error(env, native_exception);
            }
            Ok(Value::from_fixnum(priority as i64))
        }
        ResourceLimits => {
            let resource = int(first)? as c_int;
            let mut limit = ResourceLimit { current: 0, maximum: 0 };
            if unsafe { getrlimit(resource, &mut limit) } < 0 {
                return errno_error(env, native_exception);
            }
            let current = integer(limit.current as i64, native_exception)?;
            let maximum = integer(limit.maximum as i64, native_exception)?;
            crate::array_object::array_pair(current, maximum, native_exception)
        }
        Clock => {
            let clock = int(first)? as c_int;
            let mut time = TimeSpec { seconds: 0, nanoseconds: 0 };
            if unsafe { clock_gettime(clock, &mut time) } < 0 {
                return errno_error(env, native_exception);
            }
            crate::float_object::box_float(time.seconds as f64 + time.nanoseconds as f64 / NANOSECONDS, native_exception)
        }
        Groups => groups(env, native_exception),
        Kill => {
            let (signal, pid) = (int(first)? as c_int, int(second)? as c_int);
            checked(env, unsafe { kill(pid, signal) }, native_exception)
        }
        MaxGroups => Ok(Value::from_fixnum(max_groups())),
        SetMaxGroups => {
            let limit = coerce_value(env, first, ValueConversion::Integer, native_exception)?;
            match limit.as_fixnum() {
                Some(count) if count > 0 => {
                    let ceiling = unsafe { sysconf(NGROUPS_MAX_NAME) } as i64;
                    unsafe { core::ptr::addr_of_mut!(MAX_GROUPS).write(count.min(ceiling)) };
                    Ok(first)
                }
                _ => {
                    let inspected = send_with_arguments(env, limit, c"inspect", &[], native_exception)?;
                    raise_message(env, c"maxgroups ", inspected, c" should be positive", native_exception)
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
                return errno_error(env, native_exception);
            }
            let values = [
                seconds(&own.user_time, native_exception)?,
                seconds(&own.system_time, native_exception)?,
                seconds(&children.user_time, native_exception)?,
                seconds(&children.system_time, native_exception)?,
            ];
            collect(&values, native_exception)
        }
        Wait => {
            let pid = int(first)? as c_int;
            let flags = if second.is_nil() { 0 } else { int(second)? as c_int };
            let mut status: c_int = 0;
            let result = unsafe { waitpid(pid, &mut status, flags) };
            if result < 0 {
                return errno_error(env, native_exception);
            }
            if result > 0 {
                let mut detail = 0;
                let outcome = unsafe { nat_rust_set_process_status(env, result, status, native_exception, &mut detail) };
                read_outcome(outcome, detail)?;
            }
            Ok(Value::from_fixnum(result as i64))
        }
        Fork => checked(env, unsafe { fork() }, native_exception),
        Exit => {
            let status = int(first)? as c_int;
            unsafe { exit(status) }
        }
        ToInteger => coerce_value(env, first, ValueConversion::Integer, native_exception),
    }
}

// Process.maxgroups after Process.maxgroups=, or zero for the system limit.
static mut MAX_GROUPS: i64 = 0;

fn max_groups() -> i64 {
    let stored = unsafe { core::ptr::addr_of!(MAX_GROUPS).read() };
    if stored > 0 { stored } else { unsafe { sysconf(NGROUPS_MAX_NAME) as i64 } }
}

fn raise_message(
    env: *mut c_void, prefix: &core::ffi::CStr, detail: Value, suffix: &core::ffi::CStr, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let message = crate::format_start(prefix, native_exception)?;
    send_with_arguments(env, message, c"<<", &[detail], native_exception)?;
    send_with_arguments(env, message, c"<<", &[crate::format_start(suffix, native_exception)?], native_exception)?;
    let class = crate::top_level_constant(env, c"ArgumentError", native_exception)?;
    let exception = send_with_arguments(env, class, c"new", &[message], native_exception)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), native_exception) }
}

// A user or group id, looking a String up by name.
fn resolve_id(env: *mut c_void, value: Value, group: bool, native_exception: *mut c_void) -> RubyResult<u32> {
    if unsafe { nat_rust_value_is_string(value) } {
        let id = id_for_name(env, value, group, native_exception)?;
        if id.is_nil() {
            let prefix = if group { c"can't find group for " } else { c"can't find user for " };
            raise_message(env, prefix, value, c"", native_exception)?;
        }
        return Ok(id.as_fixnum().unwrap_or(0) as u32);
    }
    Ok(integer_argument(env, value, native_exception)? as u32)
}

rust_call!(nat_rust_process_pid, |env, _, args, ne| operate(env, ProcessOperation::Pid, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_parent_pid, |env, _, args, ne| operate(env, ProcessOperation::ParentPid, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_uid, |env, _, args, ne| operate(env, ProcessOperation::UserId, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_euid, |env, _, args, ne| operate(env, ProcessOperation::EffectiveUserId, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_gid, |env, _, args, ne| operate(env, ProcessOperation::GroupId, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_egid, |env, _, args, ne| operate(env, ProcessOperation::EffectiveGroupId, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_set_user_ids, |env, _, args, ne| operate(env, ProcessOperation::SetUserIds, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_set_group_ids, |env, _, args, ne| operate(env, ProcessOperation::SetGroupIds, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_getpgid, |env, _, args, ne| operate(env, ProcessOperation::ProcessGroup, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_getpgrp, |env, _, args, ne| operate(env, ProcessOperation::CurrentProcessGroup, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_setpgrp, |env, _, args, ne| operate(env, ProcessOperation::ResetProcessGroup, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_setsid, |env, _, args, ne| operate(env, ProcessOperation::NewSession, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_getpriority, |env, _, args, ne| operate(env, ProcessOperation::Priority, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_getrlimit, |env, _, args, ne| operate(env, ProcessOperation::ResourceLimits, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_getsid, |env, _, args, ne| operate(env, ProcessOperation::Session, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_clock_gettime, |env, _, args, ne| operate(env, ProcessOperation::Clock, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_groups, |env, _, args, ne| operate(env, ProcessOperation::Groups, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_kill, |env, _, args, ne| operate(env, ProcessOperation::Kill, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_max_groups, |env, _, args, ne| operate(env, ProcessOperation::MaxGroups, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_set_max_groups, |env, _, args, ne| operate(env, ProcessOperation::SetMaxGroups, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_times, |env, _, args, ne| operate(env, ProcessOperation::Times, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_wait, |env, _, args, ne| operate(env, ProcessOperation::Wait, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_fork, |env, _, args, ne| operate(env, ProcessOperation::Fork, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_exit, |env, _, args, ne| operate(env, ProcessOperation::Exit, args.get(0), args.get(1), ne));
rust_call!(nat_rust_process_to_integer, |env, _, args, ne| operate(env, ProcessOperation::ToInteger, args.get(0), args.get(1), ne));

#[repr(C)]
struct PlatformConstant {
    name: *const core::ffi::c_char,
    bits: u64,
    is_unsigned: core::ffi::c_int,
}

extern "C" {
    static nat_process_constants: [PlatformConstant; 0];
    static nat_fcntl_constants: [PlatformConstant; 0];
    static nat_etc_constants: [PlatformConstant; 0];
}

fn define_constants(env: *mut c_void, module: Value, mut entry: *const PlatformConstant, ne: *mut c_void) -> RubyResult<Value> {
    loop {
        let constant = unsafe { &*entry };
        if constant.name.is_null() {
            break;
        }
        let name = {
            let _lock = crate::gc::GcLock::new();
            let mut detail = 0;
            let status = unsafe {
                crate::symbol_object::nat_rust_intern_symbol(constant.name.cast(), strlen(constant.name), core::ptr::null_mut(), ne, &mut detail)
            };
            crate::read_value_outcome(status, detail)?
        };
        let value = if constant.is_unsigned != 0 {
            crate::integer_methods::box_integer_magnitude(constant.bits, false, ne)?
        } else {
            let signed = constant.bits as i64;
            crate::integer_methods::box_integer_magnitude(signed.unsigned_abs(), signed < 0, ne)?
        };
        crate::send_with_arguments(env, module, c"const_set", &[name, value], ne)?;
        entry = entry.wrapping_add(1);
    }
    Ok(Value::NIL)
}

crate::rust_call::rust_call!(nat_rust_define_process_constants, |env, module, _, ne| {
    define_constants(env, module, core::ptr::addr_of!(nat_process_constants).cast(), ne)
});
crate::rust_call::rust_call!(nat_rust_define_etc_constants, |env, module, _, ne| {
    define_constants(env, module, core::ptr::addr_of!(nat_etc_constants).cast(), ne)
});
crate::rust_call::rust_call!(nat_rust_define_fcntl_constants, |env, module, _, ne| {
    define_constants(env, module, core::ptr::addr_of!(nat_fcntl_constants).cast(), ne)
});
