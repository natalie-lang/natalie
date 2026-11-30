use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{rust_call::rust_call, RubyResult, Status, Value};
use core::ffi::{c_char, c_int, c_long, c_void};

#[repr(C)]
struct EtcPasswd {
    name: *const c_char,
    passwd: *const c_char,
    gecos: *const c_char,
    dir: *const c_char,
    shell: *const c_char,
    uid: i64,
    gid: i64,
}

#[repr(C)]
struct EtcGroup {
    name: *const c_char,
    passwd: *const c_char,
    members: *const *const c_char,
    gid: i64,
}

extern "C" {
    fn nat_etc_getpwnam(name: *const c_char, result: *mut EtcPasswd) -> c_int;
    fn nat_etc_getpwuid(uid: i64, result: *mut EtcPasswd) -> c_int;
    fn nat_etc_getpwent(result: *mut EtcPasswd) -> c_int;
    fn nat_etc_getgrnam(name: *const c_char, result: *mut EtcGroup) -> c_int;
    fn nat_etc_getgrgid(gid: i64, result: *mut EtcGroup) -> c_int;
    fn nat_etc_getgrent(result: *mut EtcGroup) -> c_int;
    fn nat_etc_setpwent();
    fn nat_etc_endpwent();
    fn nat_etc_setgrent();
    fn nat_etc_endgrent();
    fn nat_etc_current_uid() -> i64;
    fn nat_etc_current_gid() -> i64;
    fn nat_etc_uname_field(field: c_int, buffer: *mut c_char, size: usize) -> c_int;
    fn nat_etc_nprocessors() -> c_long;
    fn nat_etc_user_temp_dir(buffer: *mut c_char, size: usize) -> usize;
    fn confstr(name: c_int, buffer: *mut c_char, size: usize) -> usize;
    fn sysconf(name: c_int) -> c_long;
    fn getlogin() -> *const c_char;
    fn getenv(name: *const c_char) -> *const c_char;
    fn strlen(text: *const c_char) -> usize;
    fn nat_rust_env_errno(env: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_undump_utf8_encoding() -> *mut c_void;
    #[cfg(target_os = "macos")]
    fn __error() -> *mut c_int;
    #[cfg(not(target_os = "macos"))]
    fn __errno_location() -> *mut c_int;
}

fn errno_slot() -> *mut c_int {
    #[cfg(target_os = "macos")]
    return unsafe { __error() };
    #[cfg(not(target_os = "macos"))]
    return unsafe { __errno_location() };
}

fn raise_errno(env: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_env_errno(env, &mut detail) };
    crate::read_value_outcome(status, detail)
}

fn text(pointer: *const c_char) -> RubyResult<Value> {
    let (bytes, length) = if pointer.is_null() { (b"".as_ptr(), 0) } else { (pointer.cast::<u8>(), unsafe { strlen(pointer) }) };
    crate::string_object::string_from_bytes(bytes, length, unsafe { nat_rust_undump_utf8_encoding() })
}

fn integer(number: i64) -> RubyResult<Value> {
    crate::integer_methods::box_integer_magnitude(number.unsigned_abs(), number < 0)
}

fn native_integer(env: *mut c_void, value: Value) -> RubyResult<i64> {
    let value = crate::value::coerce_value(env, value, crate::value::ValueConversion::Integer)?;
    match value.as_fixnum() {
        Some(number) => Ok(number),
        None => crate::integer_methods::integer_error(env, c"RangeError", c"bignum too big to convert into 'long'"),
    }
}

fn string_argument(env: *mut c_void, value: Value) -> RubyResult<*const c_char> {
    if !crate::object::is_string(value) {
        crate::implicit_conversion_error(env, value, c"String")?;
    }
    Ok(crate::string_object::string_bytes_address(value.to_bits() as *mut c_void).cast())
}

fn build(env: *mut c_void, etc: Value, class: &core::ffi::CStr, fields: &[(&core::ffi::CStr, Value)]) -> RubyResult<Value> {
    let name = crate::value::intern_method_name(class)?;
    let class = crate::send_with_arguments(env, etc, c"const_get", &[name])?;
    let record = crate::send_with_arguments(env, class, c"new", &[])?;
    let mut index = 0;
    while let Some(&(setter, value)) = fields.get(index) {
        crate::send_with_arguments(env, record, setter, &[value])?;
        index = index.wrapping_add(1);
    }
    Ok(record)
}

fn passwd_record(env: *mut c_void, etc: Value, entry: &EtcPasswd) -> RubyResult<Value> {
    let fields = [
        (c"name=", text(entry.name)?),
        (c"uid=", integer(entry.uid)?),
        (c"gid=", integer(entry.gid)?),
        (c"dir=", text(entry.dir)?),
        (c"gecos=", text(entry.gecos)?),
        (c"passwd=", text(entry.passwd)?),
        (c"shell=", text(entry.shell)?),
    ];
    build(env, etc, c"Passwd", &fields)
}

fn group_record(env: *mut c_void, etc: Value, entry: &EtcGroup) -> RubyResult<Value> {
    let (members, list) = Gc::<ArrayObject>::create(0)?;
    let mut cursor = entry.members;
    while !cursor.is_null() && !unsafe { cursor.read() }.is_null() {
        let member = text(unsafe { cursor.read() })?;
        let _lock = crate::gc::GcLock::new();
        members.push(member);
        cursor = cursor.wrapping_add(1);
    }
    let fields = [(c"name=", text(entry.name)?), (c"passwd=", text(entry.passwd)?), (c"gid=", integer(entry.gid)?), (c"mem=", list)];
    build(env, etc, c"Group", &fields)
}

fn empty_passwd() -> EtcPasswd {
    let null = core::ptr::null();
    EtcPasswd { name: null, passwd: null, gecos: null, dir: null, shell: null, uid: 0, gid: 0 }
}

fn empty_group() -> EtcGroup {
    EtcGroup { name: core::ptr::null(), passwd: core::ptr::null(), members: core::ptr::null(), gid: 0 }
}

fn not_found(env: *mut c_void, prefix: &core::ffi::CStr, name: Value) -> RubyResult<Value> {
    let message = crate::format_start(prefix)?;
    crate::send_with_arguments(env, message, c"<<", &[name])?;
    let error = crate::top_level_constant(env, c"ArgumentError")?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }
}

rust_call!(nat_rust_etc_getpwnam, |env, etc, args| {
    let name = args.get(0);
    let mut entry = empty_passwd();
    if unsafe { nat_etc_getpwnam(string_argument(env, name)?, &mut entry) } == 0 {
        return not_found(env, c"can't find user for ", name);
    }
    passwd_record(env, etc, &entry)
});
rust_call!(nat_rust_etc_getpwuid, |env, etc, args| {
    let uid = if !args.get(0).is_nil() { native_integer(env, args.get(0))? } else { unsafe { nat_etc_current_uid() } };
    let mut entry = empty_passwd();
    if unsafe { nat_etc_getpwuid(uid, &mut entry) } == 0 {
        return raise_errno(env);
    }
    passwd_record(env, etc, &entry)
});
rust_call!(nat_rust_etc_getpwent, |env, etc, _| {
    let mut entry = empty_passwd();
    if unsafe { nat_etc_getpwent(&mut entry) } == 0 {
        return Ok(Value::NIL);
    }
    passwd_record(env, etc, &entry)
});
rust_call!(nat_rust_etc_getgrnam, |env, etc, args| {
    let name = args.get(0);
    let mut entry = empty_group();
    if unsafe { nat_etc_getgrnam(string_argument(env, name)?, &mut entry) } == 0 {
        return not_found(env, c"can't find group for ", name);
    }
    group_record(env, etc, &entry)
});
rust_call!(nat_rust_etc_getgrgid, |env, etc, args| {
    let gid = if !args.get(0).is_nil() { native_integer(env, args.get(0))? } else { unsafe { nat_etc_current_gid() } };
    let mut entry = empty_group();
    if unsafe { nat_etc_getgrgid(gid, &mut entry) } == 0 {
        return raise_errno(env);
    }
    group_record(env, etc, &entry)
});
rust_call!(nat_rust_etc_getgrent, |env, etc, _| {
    let mut entry = empty_group();
    if unsafe { nat_etc_getgrent(&mut entry) } == 0 {
        return Ok(Value::NIL);
    }
    group_record(env, etc, &entry)
});
rust_call!(nat_rust_etc_setpwent, |_, _, _| {
    unsafe { nat_etc_setpwent() };
    Ok(Value::NIL)
});
rust_call!(nat_rust_etc_endpwent, |_, _, _| {
    unsafe { nat_etc_endpwent() };
    Ok(Value::NIL)
});
rust_call!(nat_rust_etc_setgrent, |_, _, _| {
    unsafe { nat_etc_setgrent() };
    Ok(Value::NIL)
});
rust_call!(nat_rust_etc_endgrent, |_, _, _| {
    unsafe { nat_etc_endgrent() };
    Ok(Value::NIL)
});
rust_call!(nat_rust_etc_getlogin, |env, _, _| {
    let mut login = unsafe { getlogin() };
    if login.is_null() {
        login = unsafe { getenv(c"USER".as_ptr()) };
    }
    if login.is_null() {
        return Ok(Value::NIL);
    }
    let name = text(login)?;
    let encoding_class = crate::top_level_constant(env, c"Encoding")?;
    let locale = crate::send_with_arguments(env, encoding_class, c"find", &[crate::format_start(c"locale")?])?;
    crate::send_with_arguments(env, name, c"force_encoding", &[locale])
});
rust_call!(nat_rust_etc_nprocessors, |env, _, _| {
    let count = unsafe { nat_etc_nprocessors() };
    if count < 0 {
        return raise_errno(env);
    }
    integer(count as i64)
});
rust_call!(nat_rust_etc_sysconf, |env, _, args| {
    let name = native_integer(env, args.get(0))? as c_int;
    unsafe { errno_slot().write(0) };
    let result = unsafe { sysconf(name) };
    if result < 0 {
        if unsafe { errno_slot().read() } != 0 {
            return raise_errno(env);
        }
        return Ok(Value::NIL);
    }
    integer(result as i64)
});
rust_call!(nat_rust_etc_confstr, |env, _, args| {
    let name = native_integer(env, args.get(0))? as c_int;
    unsafe { errno_slot().write(0) };
    let size = unsafe { confstr(name, core::ptr::null_mut(), 0) };
    if size == 0 {
        if unsafe { errno_slot().read() } != 0 {
            return raise_errno(env);
        }
        return Ok(Value::NIL);
    }
    let mut buffer = crate::byte_buffer::Bytes::new();
    let mut index = 0;
    while index < size {
        buffer.push(0);
        index = index.wrapping_add(1);
    }
    if unsafe { confstr(name, buffer.data.cast(), size) } == 0 {
        return raise_errno(env);
    }
    crate::string_object::string_from_bytes(buffer.data, size.wrapping_sub(1), unsafe { nat_rust_undump_utf8_encoding() })
});
rust_call!(nat_rust_etc_systmpdir, |_, _, _| {
    let mut buffer = [0 as c_char; 1025];
    let length = unsafe { nat_etc_user_temp_dir(buffer.as_mut_ptr(), buffer.len().wrapping_sub(1)) };
    let binary = unsafe { crate::string_object::nat_rust_binary_encoding() };
    if length == 0 {
        return crate::string_object::string_from_bytes(b"/tmp".as_ptr(), 4, binary);
    }
    crate::string_object::string_from_bytes(buffer.as_ptr().cast(), length.wrapping_sub(1), binary)
});
rust_call!(nat_rust_etc_uname, |env, _, _| {
    let result = crate::hash_object::new_hash()?;
    let names = [c"sysname", c"nodename", c"release", c"version", c"machine"];
    let mut field = 0;
    while let Some(name) = names.get(field) {
        let mut buffer = [0 as c_char; 257];
        if unsafe { nat_etc_uname_field(field as c_int, buffer.as_mut_ptr(), buffer.len()) } < 0 {
            return raise_errno(env);
        }
        let key = crate::value::intern_method_name(name)?;
        crate::send_with_arguments(env, result, c"[]=", &[key, text(buffer.as_ptr())?])?;
        field = field.wrapping_add(1);
    }
    Ok(result)
});

/// The home directory for `user`, or for the current user when `length` is
/// zero (preferring $HOME). Sets `found` to false when the user doesn't
/// exist.
///
/// # Safety
///
/// `user` must point to `length` readable bytes and `found` must be
/// writable. The result stays valid until the next passwd lookup.
pub(crate) unsafe fn nat_rust_home_directory(user: *const u8, length: usize, found: *mut bool) -> *const c_char {
    extern "C" {
        fn getenv(name: *const c_char) -> *const c_char;
    }
    unsafe { found.write(true) };
    let mut entry = EtcPasswd {
        name: core::ptr::null(),
        passwd: core::ptr::null(),
        gecos: core::ptr::null(),
        dir: core::ptr::null(),
        shell: core::ptr::null(),
        uid: 0,
        gid: 0,
    };
    if length == 0 {
        let home = unsafe { getenv(c"HOME".as_ptr()) };
        if !home.is_null() {
            return home;
        }
        if unsafe { nat_etc_getpwuid(nat_etc_current_uid(), &mut entry) } != 0 {
            return entry.dir;
        }
        return c"~".as_ptr();
    }
    let mut name = crate::byte_buffer::Bytes::new();
    let mut index = 0;
    while index < length {
        name.push(unsafe { user.wrapping_add(index).read() });
        index = index.wrapping_add(1);
    }
    name.push(0);
    if name.failed || unsafe { nat_etc_getpwnam(name.data.cast(), &mut entry) } == 0 {
        unsafe { found.write(false) };
        return core::ptr::null();
    }
    entry.dir
}
