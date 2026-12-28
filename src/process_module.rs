// Process primitives behind src/process.rb, plus Kernel#spawn.

use crate::object::Gc;
use crate::{
    byte_buffer::{ByteResult, Bytes},
    rust_call::rust_call,
    send_with_arguments, send_without_arguments,
    symbol_object::SymbolRef,
    value::{call_optional_conversion, coerce_value, conversion_error, ConversionError, ValueConversion},
    ArrayObject, RubyResult, Value,
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec::Vec,
};
use core::ffi::{c_char, c_int, c_void};
use core::sync::atomic::{AtomicI64, Ordering};

extern "C" {
    static environ: *const *const c_char;
    fn nat_set_process_title(title: *const c_char);
    fn nat_popen2(
        file: *const c_char,
        argv: *const *const c_char,
        mode: *const c_char,
        merge_stderr: c_int,
        pid: *mut c_int,
    ) -> *mut c_void;
    fn nat_spawn_directory_errno(directory: *const c_char) -> c_int;
    fn nat_spawnp(
        pid: *mut c_int,
        file: *const c_char,
        argv: *const *const c_char,
        envp: *const *const c_char,
        directory: *const c_char,
        redirects: *const SpawnRedirect,
        count: usize,
        files: *const SpawnFileAction,
        file_count: usize,
    ) -> c_int;
}

fn argument_error(env: crate::env::EnvRef, message: &[u8]) -> RubyResult<()> {
    crate::array_packer::argument_error_bytes(env, message)
}

fn raise_errno(env: crate::env::EnvRef, code: c_int) -> RubyResult<Value> {
    crate::errors::raise_errno_code(env, code)
}

fn string_bytes(string: Value) -> alloc::vec::Vec<u8> {
    let pointer = string.to_bits() as *mut c_void;
    crate::string_object::string_to_vec(pointer)
}

// Build the pointer array only after the NUL-separated strings stop growing.
struct StringList {
    bytes: Bytes,
    count: usize,
}

impl StringList {
    fn new() -> Self {
        Self { bytes: Bytes::new(), count: 0 }
    }

    fn push(&mut self, bytes: &[u8]) -> ByteResult<()> {
        self.bytes.extend(bytes)?;
        self.bytes.push(0)?;
        self.count = self.count.wrapping_add(1);
        Ok(())
    }

    fn pointers(&self) -> RubyResult<Vec<*const c_char>> {
        let mut pointers = Vec::new();
        if pointers.try_reserve_exact(self.count.saturating_add(1)).is_err() {
            return crate::errors::raise_no_memory();
        }
        for word in self.bytes.split_inclusive(|&byte| byte == 0).take(self.count) {
            pointers.push(word.as_ptr().cast());
        }
        pointers.push(core::ptr::null());
        Ok(pointers)
    }
}

fn environment(env: crate::env::EnvRef, hash: Value) -> RubyResult<StringList> {
    let mut overrides = BTreeMap::new();
    let pairs = send_without_arguments(env, hash, c"to_a")?;
    let mut index = 0;
    while let Some(pair) = Gc::<ArrayObject>::from_value(pairs).and_then(|array| array.get(index)) {
        let pair = Gc::<ArrayObject>::from_value(pair);
        let name = pair.as_ref().and_then(|pair| pair.get(0)).unwrap_or(Value::NIL);
        let value = pair.as_ref().and_then(|pair| pair.get(1)).unwrap_or(Value::NIL);
        let name = coerce_value(env, name, ValueConversion::String)?;
        let name_bytes_copy = string_bytes(name);
        let name_bytes = &name_bytes_copy;
        if name_bytes.contains(&b'=') {
            let mut message = Bytes::new();
            message.extend(b"environment name contains a equal : ")?;
            message.extend(name_bytes)?;
            crate::array_packer::argument_error_bytes(env, &message)?;
        }
        if name_bytes.contains(&0) {
            argument_error(env, b"string contains null byte")?;
        }
        let value = if value.is_nil() {
            None
        } else {
            let value = string_bytes(coerce_value(env, value, ValueConversion::String)?);
            if value.contains(&0) {
                argument_error(env, b"string contains null byte")?;
            }
            Some(value)
        };
        overrides.insert(name_bytes_copy, value);
        index = index.wrapping_add(1);
    }

    let mut list = StringList::new();
    (|| -> ByteResult<()> {
        let lock = crate::gc::GcLock::new();
        for pair in crate::env_object::entries(&lock) {
            let name = pair.split(|&byte| byte == b'=').next().unwrap_or_default();
            if !overrides.contains_key(name) {
                list.push(pair)?;
            }
        }
        Ok(())
    })()?;
    for (name, value) in overrides {
        let Some(value) = value else { continue };
        let mut combined = Bytes::new();
        combined.extend(&name)?;
        combined.push(b'=')?;
        combined.extend(&value)?;
        list.push(&combined)?;
    }
    Ok(list)
}

fn shell_reserved(word: &[u8]) -> bool {
    matches!(
        word,
        b"." | b":"
            | b"!"
            | b"break"
            | b"case"
            | b"continue"
            | b"do"
            | b"done"
            | b"elif"
            | b"else"
            | b"esac"
            | b"eval"
            | b"exec"
            | b"exit"
            | b"export"
            | b"fi"
            | b"for"
            | b"if"
            | b"in"
            | b"readonly"
            | b"return"
            | b"set"
            | b"shift"
            | b"then"
            | b"times"
            | b"trap"
            | b"unset"
            | b"until"
            | b"while"
    )
}

struct Command {
    words: StringList,
    use_shell: bool,
}

impl Command {
    fn from_string(env: crate::env::EnvRef, command: Value) -> RubyResult<Self> {
        let bytes = string_bytes(command);
        if bytes.contains(&0) {
            argument_error(env, b"string contains null byte")?;
        }
        let mut parts = bytes.split(|&byte| matches!(byte, b' ' | b'\t')).filter(|part| !part.is_empty());
        let Some(first) = parts.next() else {
            return crate::errors::raise_errno_code(env, 2);
        };
        let use_shell =
            first.contains(&b'=') || shell_reserved(first) || bytes.iter().any(|byte| b"*?{}[]<>()~&|\\$;'\"`\n#".contains(byte));
        let mut words = StringList::new();
        if use_shell {
            words.push(b"sh")?;
            words.push(b"-c")?;
            words.push(&bytes)?;
        } else {
            words.push(first)?;
            for part in parts {
                words.push(part)?;
            }
        }
        Ok(Self { words, use_shell })
    }

    fn executable(&self) -> *const c_char {
        if self.use_shell {
            c"/bin/sh".as_ptr()
        } else {
            self.words.bytes.as_ptr().cast()
        }
    }
}

pub(crate) fn popen(env: crate::env::EnvRef, command: Value, mode: &Bytes, merge_stderr: bool, pid: &mut c_int) -> RubyResult<*mut c_void> {
    let command = Command::from_string(env, command)?;
    let argv = command.words.pointers()?;
    let file = {
        let _lock = crate::gc::GcLock::new();
        unsafe { nat_popen2(command.executable(), argv.as_ptr(), mode.as_ptr().cast(), c_int::from(merge_stderr), pid) }
    };
    if file.is_null() {
        return crate::errors::raise_errno_code(env, crate::sys::errno());
    }
    Ok(file)
}

#[repr(C)]
struct SpawnRedirect {
    source: c_int,
    destination: c_int,
}

struct SpawnFile {
    path: Vec<u8>,
    descriptors: Vec<c_int>,
    flags: c_int,
    permissions: u32,
}

#[repr(C)]
struct SpawnFileAction {
    path: *const c_char,
    descriptors: *const c_int,
    count: usize,
    flags: c_int,
    permissions: u32,
}

impl SpawnFile {
    fn action(&self) -> SpawnFileAction {
        SpawnFileAction {
            path: self.path.as_ptr().cast(),
            descriptors: self.descriptors.as_ptr(),
            count: self.descriptors.len(),
            flags: self.flags,
            permissions: self.permissions,
        }
    }
}

#[derive(Default)]
struct SpawnOptions {
    redirects: Vec<SpawnRedirect>,
    files: Vec<SpawnFile>,
    directory: Option<(Value, Vec<u8>)>,
}

fn spawn_hash(env: crate::env::EnvRef, value: Value) -> RubyResult<Option<Value>> {
    use crate::object::{type_of, ARRAY, HASH, STRING};

    match type_of(value) {
        HASH => Ok(Some(value)),
        STRING | ARRAY => Ok(None),
        _ => match call_optional_conversion(env, value, c"to_hash")? {
            Some(hash) if type_of(hash) == HASH => Ok(Some(hash)),
            None => Ok(None),
            Some(result) if result.is_nil() => Ok(None),
            Some(result) => conversion_error(env, value, c"Hash", ConversionError::BadResult(c"to_hash", result)).map(Some),
        },
    }
}

fn spawn_descriptor(env: crate::env::EnvRef, value: Value, retained_ios: &Gc<ArrayObject>) -> RubyResult<Option<c_int>> {
    let descriptor = if crate::object::is_integer(value) {
        let number = crate::integer_methods::integer_to_i64(env, value)?;
        if number < 0 || number > c_int::MAX as i64 {
            argument_error(env, b"invalid file descriptor")?;
        }
        number as c_int
    } else if crate::object::is_io(value) {
        retained_ios.push(value);
        crate::io_object::open_descriptor(env, value)?
    } else if let Some(symbol) = SymbolRef::from_value(value) {
        return Ok(match symbol.name() {
            b"in" => Some(0),
            b"out" => Some(1),
            b"err" => Some(2),
            _ => None,
        });
    } else if let Some(io) = call_optional_conversion(env, value, c"to_io")?.filter(|result| !result.is_nil()) {
        if !crate::object::is_io(io) {
            return conversion_error(env, value, c"IO", ConversionError::BadResult(c"to_io", io)).map(|_| None);
        }
        retained_ios.push(io);
        crate::io_object::open_descriptor(env, io)?
    } else {
        return Ok(None);
    };
    Ok(Some(descriptor))
}

fn spawn_path(env: crate::env::EnvRef, path: Value) -> RubyResult<(Value, Vec<u8>)> {
    let path = crate::dir_object::path_argument(env, path)?;
    let mut bytes = string_bytes(path);
    if bytes.contains(&0) {
        argument_error(env, b"string contains null byte")?;
    }
    bytes.push(0);
    Ok((path, bytes))
}

fn spawn_options(env: crate::env::EnvRef, options: Value, retained_ios: &Gc<ArrayObject>) -> RubyResult<SpawnOptions> {
    let mut redirects = BTreeMap::new();
    let mut destinations = BTreeSet::new();
    let mut result = SpawnOptions::default();
    let mut descriptor = |key| -> RubyResult<i32> {
        let Some(destination) = spawn_descriptor(env, key, retained_ios)? else {
            argument_error(env, b"unsupported spawn option or descriptor")?;
            return Ok(0);
        };
        if !destinations.insert(destination) {
            argument_error(env, b"file descriptor specified twice")?;
        }
        Ok(destination)
    };
    crate::hash_object::each_entry(env, options, |key, value| {
        if SymbolRef::from_value(key).is_some_and(|symbol| symbol.name() == b"chdir") {
            result.directory = Some(spawn_path(env, value)?);
            return Ok(());
        }
        let mut descriptors = Vec::new();
        if let Some(group) = Gc::<ArrayObject>::from_value(key) {
            let mut member = 0;
            while let Some(destination) = group.get(member) {
                descriptors.push(descriptor(destination)?);
                member = member.wrapping_add(1);
            }
        } else {
            descriptors.push(descriptor(key)?);
        }
        let file = if let Some(tuple) = Gc::<ArrayObject>::from_value(value) {
            let path = tuple.get(0).unwrap_or(Value::NIL);
            if SymbolRef::from_value(path).is_some_and(|symbol| symbol.name() == b"child") {
                return argument_error(env, b"unsupported spawn option or redirection");
            }
            let mut open = crate::ioutil::empty_options();
            crate::ioutil::parse_open_options(env, tuple.get(1).unwrap_or(Value::NIL), Value::NIL, &mut open)?;
            let permissions = match tuple.get(2).filter(|value| !value.is_nil()) {
                Some(value) => crate::integer_methods::integer_to_i64(env, value)? as u32,
                None => 0o644,
            };
            Some((path, open.flags & !crate::ioutil::CLOSE_ON_EXEC, permissions))
        } else if crate::object::is_string(value) {
            let flags =
                if descriptors.iter().all(|&fd| fd == 1 || fd == 2) { 1 | crate::ioutil::CREATE | crate::ioutil::TRUNCATE } else { 0 };
            Some((value, flags, 0o644))
        } else {
            None
        };
        if let Some((path, flags, permissions)) = file {
            let (_, path) = spawn_path(env, path)?;
            if !descriptors.is_empty() {
                result.files.push(SpawnFile { path, descriptors, flags, permissions });
            }
            return Ok(());
        }
        let source = if SymbolRef::from_value(value).is_some_and(|symbol| symbol.name() == b"close") {
            -1
        } else if let Some(fd) = spawn_descriptor(env, value, retained_ios)? {
            fd
        } else {
            return argument_error(env, b"unsupported spawn option or redirection");
        };
        for destination in descriptors {
            redirects.insert(destination, source);
        }
        Ok(())
    })?;
    result.redirects = redirects.into_iter().map(|(destination, source)| SpawnRedirect { source, destination }).collect();
    Ok(result)
}

pub(crate) fn spawn(env: crate::env::EnvRef, args: crate::rust_method::MethodArgs) -> RubyResult<Value> {
    let mut count = args.len();
    let mut options = None;
    if count > 0 {
        options = spawn_hash(env, args.get(count.wrapping_sub(1)))?;
        if options.is_some() {
            count = count.wrapping_sub(1);
        }
    }

    let mut first = 0;
    let mut environment_list = None;
    if count > 1 || (count == 1 && options.is_some()) {
        if let Some(hash) = spawn_hash(env, args.get(0))? {
            environment_list = Some(environment(env, hash)?);
            first = 1;
        }
    }
    if count <= first {
        argument_error(env, b"wrong number of arguments (given 0, expected 1+)")?;
    }
    let (options, retained_ios) = if let Some(hash) = options {
        let (retained_ios, root) = Gc::<ArrayObject>::create(0)?;
        (spawn_options(env, hash, &retained_ios)?, root)
    } else {
        (SpawnOptions::default(), Value::NIL)
    };

    let command = if count == first.wrapping_add(1) {
        let command = coerce_value(env, args.get(first), ValueConversion::String)?;
        Command::from_string(env, command)?
    } else {
        let mut words = StringList::new();
        let mut index = first;
        while index < count {
            let word = coerce_value(env, args.get(index), ValueConversion::String)?;
            let bytes = string_bytes(word);
            words.push(&bytes)?;
            index = index.wrapping_add(1);
        }
        Command { words, use_shell: false }
    };
    let argv = command.words.pointers()?;
    let envp = environment_list.as_ref().map(StringList::pointers).transpose()?;
    let files: Vec<_> = options.files.iter().map(SpawnFile::action).collect();
    let mut pid: c_int = 0;
    let result = {
        // Even with an explicit envp, posix_spawnp may consult PATH to find the executable.
        let _lock = crate::gc::GcLock::new();
        let envp = envp.as_ref().map_or_else(|| unsafe { environ }, |pointers| pointers.as_ptr());
        let directory = options.directory.as_ref().map_or(core::ptr::null(), |(_, bytes)| bytes.as_ptr().cast());
        unsafe {
            nat_spawnp(
                &mut pid,
                command.executable(),
                argv.as_ptr(),
                envp,
                directory,
                options.redirects.as_ptr(),
                options.redirects.len(),
                files.as_ptr(),
                files.len(),
            )
        }
    };
    // A to_io conversion may have returned an IO held only by this array.
    core::hint::black_box(retained_ios);
    if result != 0 {
        if let Some((path, bytes)) = options.directory {
            if unsafe { nat_spawn_directory_errno(bytes.as_ptr().cast()) } == result {
                return crate::file_object::raise_errno(env, Some(path), i64::from(result));
            }
        }
        return raise_errno(env, result);
    }
    Ok(Value::from_fixnum(pid as i64))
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
    fn setreuid(real: u32, effective: u32) -> c_int;
    fn setregid(real: u32, effective: u32) -> c_int;
    fn getpwnam(name: *const c_char) -> *const IdEntry;
    fn getgrnam(name: *const c_char) -> *const IdEntry;
    fn getpriority(which: c_int, who: u32) -> c_int;
    fn getrlimit(resource: c_int, limit: *mut ResourceLimit) -> c_int;
    // macOS's extended getgroups reports groups beyond the legacy limit.
    #[cfg_attr(target_os = "macos", link_name = "getgroups$DARWIN_EXTSN")]
    fn getgroups(size: c_int, list: *mut u32) -> c_int;
    pub(crate) fn getrusage(who: c_int, usage: *mut ResourceUsage) -> c_int;
    fn nat_waitpid(pid: c_int, status: *mut c_int, flags: c_int) -> c_int;
    fn nat_waitpid_nohang(pid: c_int, waited: *mut c_int, status: *mut c_int) -> c_int;
    fn fork() -> c_int;
    fn nat_rust_gc_reset_lock_after_fork();
    fn exit(status: c_int) -> !;
}

const FIXNUM_LIMIT: i64 = 1 << 62;

fn integer(number: i64) -> RubyResult<Value> {
    if number >= FIXNUM_LIMIT.wrapping_neg() && number < FIXNUM_LIMIT {
        return Ok(Value::from_fixnum(number));
    }
    crate::integer_methods::box_integer_magnitude(number.unsigned_abs(), number < 0)
}

fn integer_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => crate::integer_methods::integer_error(env, c"RangeError", c"bignum too big to convert into 'long'"),
    }
}

fn errno_error(env: crate::env::EnvRef) -> RubyResult<Value> {
    crate::errors::raise_last_errno(env)
}

fn checked(env: crate::env::EnvRef, result: c_int) -> RubyResult<Value> {
    if result < 0 {
        return errno_error(env);
    }
    Ok(Value::from_fixnum(result as i64))
}

fn collect(values: &[Value]) -> RubyResult<Value> {
    let (_, array) = Gc::<ArrayObject>::create(values.len())?;
    let mut index = 0;
    while let Some(&value) = values.get(index) {
        crate::array_object::collect_array_element(array, value);
        index = index.wrapping_add(1);
    }
    Ok(array)
}

const MICROSECONDS: f64 = 1e6;
fn clock_value(env: crate::env::EnvRef, time: crate::sys::Timespec, unit: Value) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let name = if unit.is_nil() { Some(&b"float_second"[..]) } else { SymbolRef::from_value(unit).map(SymbolRef::name) };
    let scale = match name {
        Some(b"second") => return integer(time.seconds),
        Some(b"millisecond") => 1_000,
        Some(b"microsecond") => 1_000_000,
        Some(b"nanosecond") => 1_000_000_000,
        Some(b"float_second") => return crate::float_object::box_float(time.seconds as f64 + time.nanoseconds as f64 / 1e9),
        Some(b"float_millisecond") => return crate::float_object::box_float(time.seconds as f64 * 1e3 + time.nanoseconds as f64 / 1e6),
        Some(b"float_microsecond") => return crate::float_object::box_float(time.seconds as f64 * 1e6 + time.nanoseconds as f64 / 1e3),
        _ => return raise(env, c"ArgumentError", &[Part::Text(b"unexpected unit: "), Part::Display(unit)]),
    };
    let fraction = time.nanoseconds / (1_000_000_000 / scale);
    if let Some(value) = time.seconds.checked_mul(scale).and_then(|v| v.checked_add(fraction)) {
        return integer(value);
    }
    let whole = send_with_arguments(env, integer(time.seconds)?, c"*", &[integer(scale)?])?;
    send_with_arguments(env, whole, c"+", &[integer(fraction)?])
}

fn seconds(time: &TimeValue) -> RubyResult<Value> {
    crate::float_object::box_float(time.seconds as f64 + time.microseconds as f64 / MICROSECONDS)
}

fn id_for_name(env: crate::env::EnvRef, name: Value, group: bool) -> RubyResult<Value> {
    let name = coerce_value(env, name, ValueConversion::String)?;
    let copy = crate::string_object::string_to_c_bytes(env, name, b"string contains null byte")?;
    let entry = unsafe {
        if group {
            getgrnam(copy.as_ptr().cast())
        } else {
            getpwnam(copy.as_ptr().cast())
        }
    };
    if entry.is_null() {
        return Ok(Value::NIL);
    }
    Ok(Value::from_fixnum(unsafe { (*entry).id } as i64))
}

fn groups(env: crate::env::EnvRef) -> RubyResult<Value> {
    let size = unsafe { getgroups(0, core::ptr::null_mut()) };
    if size < 0 {
        return errno_error(env);
    }
    // A zero size would query the count again if group membership changed.
    let mut list = alloc::vec![0u32; size.max(1) as usize];
    let count = unsafe { getgroups(size.max(1), list.as_mut_ptr()) };
    if count < 0 {
        return errno_error(env);
    }
    let (_, array) = Gc::<ArrayObject>::create(count as usize)?;
    for &group in &list[..count as usize] {
        crate::array_object::collect_array_element(array, Value::from_fixnum(i64::from(group)));
    }
    Ok(array)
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
    SetProcessTitle,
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

fn operate(env: crate::env::EnvRef, operation: ProcessOperation, first: Value, second: Value) -> RubyResult<Value> {
    use ProcessOperation::*;
    let int = |value| integer_argument(env, value);
    match operation {
        Pid => Ok(Value::from_fixnum(crate::sys::getpid() as i64)),
        ParentPid => Ok(Value::from_fixnum(crate::sys::getppid() as i64)),
        UserId => Ok(Value::from_fixnum(crate::sys::getuid() as i64)),
        EffectiveUserId => Ok(Value::from_fixnum(crate::sys::geteuid() as i64)),
        GroupId => Ok(Value::from_fixnum(crate::sys::getgid() as i64)),
        EffectiveGroupId => Ok(Value::from_fixnum(crate::sys::getegid() as i64)),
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
            checked(env, crate::sys::getpgid(pid))
        }
        CurrentProcessGroup => Ok(Value::from_fixnum(crate::sys::getpgrp() as i64)),
        ResetProcessGroup => checked(env, crate::sys::setpgid(0, 0)),
        SetProcessTitle => {
            let title = coerce_value(env, first, ValueConversion::String)?;
            let mut bytes = string_bytes(title);
            if bytes.contains(&0) {
                // MRI's StringValueCStr checks for a full NUL character in wide strings.
                let encoding = crate::string_object::string_encoding(title.to_bits() as *mut c_void);
                let number = crate::string_object::encoding_number(encoding);
                match crate::encoding::nat_rust_encoding_property(number, crate::encoding::EncodingProperty::CodeUnitSize) {
                    2 if !bytes.as_chunks::<2>().0.contains(&[0; 2]) => {}
                    4 if !bytes.as_chunks::<4>().0.contains(&[0; 4]) => {}
                    1 => argument_error(env, b"string contains null byte")?,
                    _ => argument_error(env, b"string contains null char")?,
                }
            }
            bytes.push(0);
            let _lock = crate::gc::GcLock::new();
            unsafe { nat_set_process_title(bytes.as_ptr().cast()) };
            Ok(title)
        }
        NewSession => checked(env, crate::sys::setsid()),
        Session => {
            let pid = int(first)? as c_int;
            checked(env, crate::sys::getsid(pid))
        }
        Priority => {
            let (which, who) = (int(first)? as c_int, int(second)? as u32);
            crate::sys::set_errno(0);
            let priority = unsafe { getpriority(which, who) };
            if crate::sys::errno() != 0 {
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
            let Some(time) = crate::sys::clock_gettime(clock) else {
                return errno_error(env);
            };
            clock_value(env, time, second)
        }
        Groups => groups(env),
        Kill => {
            let (signal, pid) = (int(first)? as c_int, int(second)? as c_int);
            let code = if signal < 0 { crate::sys::killpg(pid, signal.wrapping_neg()) } else { crate::sys::kill(pid, signal) };
            let result = checked(env, code)?;
            crate::signal_module::deliver_pending(env)?;
            Ok(result)
        }
        MaxGroups => Ok(Value::from_fixnum(max_groups())),
        SetMaxGroups => {
            let limit = coerce_value(env, first, ValueConversion::Integer)?;
            match limit.as_fixnum() {
                Some(count) if count > 0 => {
                    let ceiling = crate::sys::sysconf(NGROUPS_MAX_NAME) as i64;
                    let limit = count.min(ceiling);
                    MAX_GROUPS.store(limit, Ordering::Relaxed);
                    Ok(first)
                }
                _ => {
                    let inspected = send_with_arguments(env, limit, c"inspect", &[])?;
                    raise_message(env, c"maxgroups ", inspected, c" should be positive")
                }
            }
        }
        Times => {
            let empty = || ResourceUsage { user_time: TimeValue::ZERO, system_time: TimeValue::ZERO, counters: [0; 14] };
            let (mut own, mut children) = (empty(), empty());
            if unsafe { getrusage(0, &mut own) } < 0 || unsafe { getrusage(-1, &mut children) } < 0 {
                return errno_error(env);
            }
            let values =
                [seconds(&own.user_time)?, seconds(&own.system_time)?, seconds(&children.user_time)?, seconds(&children.system_time)?];
            collect(&values)
        }
        Wait => {
            let pid = int(first)? as c_int;
            let flags = if second.is_nil() { 0 } else { int(second)? as c_int };
            let mut status: c_int = 0;
            let result = unsafe { nat_waitpid(pid, &mut status, flags) };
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
            crate::thread_object::reserve_local_access();
            let pid = unsafe { fork() };
            if pid == 0 {
                core::mem::forget(lock);
                unsafe {
                    nat_rust_gc_reset_lock_after_fork();
                    crate::thread_object::nat_rust_thread_reset_after_fork(env)?;
                    crate::constant::reset_autoloads_after_fork();
                }
            } else {
                crate::thread_object::release_local_access();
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
    let stored = MAX_GROUPS.load(Ordering::Relaxed);
    if stored > 0 {
        stored
    } else {
        crate::sys::sysconf(NGROUPS_MAX_NAME) as i64
    }
}

fn raise_message(env: crate::env::EnvRef, prefix: &core::ffi::CStr, detail: Value, suffix: &core::ffi::CStr) -> RubyResult<Value> {
    let message = crate::format_start(prefix)?;
    send_with_arguments(env, message, c"<<", &[detail])?;
    send_with_arguments(env, message, c"<<", &[crate::format_start(suffix)?])?;
    let class = crate::top_level_constant(env, c"ArgumentError")?;
    let exception = send_with_arguments(env, class, c"new", &[message])?;
    crate::env::raise_exception(env, exception)
}

// A user or group id, looking a String up by name.
fn resolve_id(env: crate::env::EnvRef, value: Value, group: bool) -> RubyResult<u32> {
    if crate::object::is_string(value) {
        let id = id_for_name(env, value, group)?;
        if id.is_nil() {
            let prefix = if group { c"can't find group for " } else { c"can't find user for " };
            raise_message(env, prefix, value, c"")?;
        }
        return Ok(id.as_fixnum().unwrap_or(0) as u32);
    }
    Ok(integer_argument(env, value)? as u32)
}

rust_call!(nat_rust_process_argv0, |_, _, _| Ok(crate::global_env::global_env().argv0()));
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
rust_call!(nat_rust_process_setproctitle, |env, _, args| operate(env, ProcessOperation::SetProcessTitle, args.get(0), args.get(1)));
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
rust_call!(nat_rust_process_to_pid, |env, _, args| {
    crate::integer_methods::int_value(env, args.get(0)).map(|pid| Value::from_fixnum(i64::from(pid)))
});
rust_call!(nat_rust_process_wait_detached, |env, _, args| {
    let pid = crate::integer_methods::int_value(env, args.get(0))?;
    loop {
        let mut waited = 0;
        let mut status = 0;
        let error = unsafe { nat_waitpid_nohang(pid, &mut waited, &mut status) };
        if error != 0 {
            return raise_errno(env, error);
        }
        match waited {
            -1 => return Ok(Value::NIL),
            0 => {
                // A timed Ruby thread sleep can be interrupted during shutdown.
                crate::thread_object::sleep(env, 0.01)?;
            }
            _ => {
                set_process_status(env, waited, status)?;
                return Ok(crate::thread_object::last_process_status());
            }
        }
    }
});

/// Sets `$?` to a Process::Status for a child's wait status.
pub(crate) fn set_process_status(env: crate::env::EnvRef, pid: c_int, status: c_int) -> RubyResult<()> {
    let process = crate::top_level_constant(env, c"Process")?;
    let class = crate::constant::own_constant_value(process, b"Status").unwrap_or(Value::NIL);
    let object = crate::send_with_arguments(env, class, c"new", &[])?;
    let fields: [(&core::ffi::CStr, i64); 2] = [(c"@to_i", status as i64), (c"@pid", pid as i64)];
    let mut index = 0;
    while let Some(&(ivar, value)) = fields.get(index) {
        let ivar = crate::value::intern_method_name(ivar)?;
        crate::instance_variables::access_named_ivar(env, object, ivar.to_bits() as *mut c_void, Some(Value::from_fixnum(value)))?;
        index = index.wrapping_add(1);
    }
    crate::thread_object::set_last_process_status(object);
    Ok(())
}
