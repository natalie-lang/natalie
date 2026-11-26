#![no_std]

// Socket system calls for lib/socket.rb, which builds the Ruby API on top of
// them. Each takes file descriptors and packed sockaddr Strings, raises the
// errno's SystemCallError on failure, and returns nil where Ruby decides
// what to do instead: a call that would block, or a lookup with no result.
// Struct layouts that differ by platform go through `socket_support.c`.

use core::ffi::{c_char, c_int, c_uint, c_void};
use natalie_runtime::ext::{
    binary_string, integer_argument, last_errno, new_array, raise_errno, raise_errno_code, raise_message, send_with_arguments,
    string_argument, string_bytes, string_from_c_str, CallArgs, RubyResult, Value,
};

extern "C" {
    fn nat_socket_family(address: *const u8, length: usize) -> c_int;
    fn nat_socket_unix_path_max() -> usize;
    fn nat_socket_pack_unix(path: *const u8, length: usize, out: *mut u8) -> usize;
    fn nat_socket_unpack_unix(address: *const u8, length: usize, path: *mut *const u8, path_length: *mut usize) -> c_int;
    fn nat_socket_unpack_inet(address: *const u8, length: usize, port: *mut c_int, host: *mut c_char, host_size: usize) -> c_int;
    fn nat_socket_sockaddr_length(family: c_int) -> usize;
    fn nat_socket_getaddrinfo(
        node: *const c_char, service: *const c_char, family: c_int, socktype: c_int, protocol: c_int, flags: c_int,
        result: *mut *mut c_void,
    ) -> c_int;
    fn nat_socket_addrinfo_read(
        entry: *mut c_void, address: *mut *const u8, length: *mut usize, family: *mut c_int, socktype: *mut c_int,
        protocol: *mut c_int, canonname: *mut *const c_char,
    ) -> *mut c_void;
    fn nat_socket_freeaddrinfo(result: *mut c_void);
    fn nat_socket_constant(which: c_int) -> c_int;
    fn nat_socket_ifaddrs_read(
        entry: *mut c_void, name: *mut *const c_char, flags: *mut c_uint, index: *mut c_uint, address: *mut *const u8,
        netmask: *mut *const u8, broadcast: *mut *const u8, destination: *mut *const u8,
    ) -> *mut c_void;
    fn nat_socket_getservbyname(name: *const c_char, protocol: *const c_char, port: *mut c_int) -> c_int;
    fn nat_socket_getservbyport(port: c_int, protocol: *const c_char) -> *const c_char;

    fn gai_strerror(code: c_int) -> *const c_char;
    fn getnameinfo(
        address: *const u8, length: u32, host: *mut c_char, host_length: u32, service: *mut c_char, service_length: u32,
        flags: c_int,
    ) -> c_int;
    fn inet_pton(family: c_int, source: *const c_char, destination: *mut c_void) -> c_int;
    fn getsockname(fd: c_int, address: *mut u8, length: *mut u32) -> c_int;
    fn getpeername(fd: c_int, address: *mut u8, length: *mut u32) -> c_int;
    fn getsockopt(fd: c_int, level: c_int, name: c_int, value: *mut c_void, length: *mut u32) -> c_int;
    fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_void, length: u32) -> c_int;
    fn shutdown(fd: c_int, how: c_int) -> c_int;
    fn socket(family: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn socketpair(family: c_int, kind: c_int, protocol: c_int, fds: *mut c_int) -> c_int;
    fn bind(fd: c_int, address: *const u8, length: u32) -> c_int;
    fn listen(fd: c_int, backlog: c_int) -> c_int;
    fn connect(fd: c_int, address: *const u8, length: u32) -> c_int;
    fn accept(fd: c_int, address: *mut u8, length: *mut u32) -> c_int;
    fn recvfrom(fd: c_int, buffer: *mut c_void, length: usize, flags: c_int, address: *mut u8, address_length: *mut u32) -> isize;
    fn sendto(fd: c_int, buffer: *const c_void, length: usize, flags: c_int, address: *const u8, address_length: u32) -> isize;
    fn poll(fds: *mut PollFd, count: u64, timeout: c_int) -> c_int;
    fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn gethostname(name: *mut c_char, length: usize) -> c_int;
    fn getifaddrs(result: *mut *mut c_void) -> c_int;
    fn freeifaddrs(result: *mut c_void);
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn strlen(text: *const c_char) -> usize;
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

#[derive(Clone, Copy)]
enum Constant {
    SolSocket,
    SoError,
    MsgDontwait,
    Eagain,
    Ewouldblock,
    Eintr,
    Einprogress,
    Ealready,
    Eisconn,
    Econnrefused,
    Ehostunreach,
    FGetfl,
    FSetfl,
    FSetfd,
    FdCloexec,
    ONonblock,
    Pollin,
    Pollout,
    EaiSystem,
    AfInet6,
    NiNamereqd,
}

fn constant(which: Constant) -> c_int {
    unsafe { nat_socket_constant(which as c_int) }
}

const STORAGE_SIZE: usize = 128;
const HOST_SIZE: usize = 1025;
const SERVICE_SIZE: usize = 32;

fn int(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<c_int> {
    Ok(integer_argument(env, value, ne)? as c_int)
}

fn fd(env: *mut c_void, args: &CallArgs, ne: *mut c_void) -> RubyResult<c_int> {
    int(env, args.get(0), ne)
}

// A NUL-terminated malloc'd copy of an optional String argument; null for nil.
struct CText(*mut c_char);

impl CText {
    fn new(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Self> {
        if value.is_nil() {
            return Ok(CText(core::ptr::null_mut()));
        }
        let (bytes, length) = string_bytes(string_argument(env, value, ne)?);
        let copy = unsafe { malloc(length.wrapping_add(1)) }.cast::<u8>();
        if copy.is_null() {
            return natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory", ne);
        }
        unsafe {
            memcpy(copy.cast(), bytes.cast(), length);
            *copy.add(length) = 0;
        }
        Ok(CText(copy.cast()))
    }
}

impl Drop for CText {
    fn drop(&mut self) {
        unsafe { free(self.0.cast()) };
    }
}

fn check(env: *mut c_void, result: c_int, ne: *mut c_void) -> RubyResult<Value> {
    if result == -1 {
        return raise_errno(env, ne);
    }
    Ok(Value::from_fixnum(result as i64))
}

fn would_block(code: c_int) -> bool {
    code == constant(Constant::Eagain) || code == constant(Constant::Ewouldblock) || code == constant(Constant::Eintr)
}

fn set_nonblock(fd: c_int) -> bool {
    let flags = unsafe { fcntl(fd, constant(Constant::FGetfl), 0) };
    flags != -1 && unsafe { fcntl(fd, constant(Constant::FSetfl), flags | constant(Constant::ONonblock)) } != -1
}

fn set_cloexec(fd: c_int) {
    unsafe { fcntl(fd, constant(Constant::FSetfd), constant(Constant::FdCloexec)) };
}

// [node, service, family, socktype, protocol, flags] => [[sockaddr, family,
// socktype, protocol, canonname], ...], or the getaddrinfo error code.
fn socket_getaddrinfo(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let node = CText::new(env, args.get(0), ne)?;
    let service = CText::new(env, args.get(1), ne)?;
    let hints = [int(env, args.get(2), ne)?, int(env, args.get(3), ne)?, int(env, args.get(4), ne)?, int(env, args.get(5), ne)?];
    let mut result = core::ptr::null_mut();
    let code = unsafe { nat_socket_getaddrinfo(node.0, service.0, hints[0], hints[1], hints[2], hints[3], &mut result) };
    if code != 0 {
        if code == constant(Constant::EaiSystem) {
            return raise_errno(env, ne);
        }
        return Ok(Value::from_fixnum(code as i64));
    }
    let output = collect_addrinfo(env, result, ne);
    unsafe { nat_socket_freeaddrinfo(result) };
    output
}

fn collect_addrinfo(env: *mut c_void, result: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    let output = new_array(&[], ne)?;
    let mut entry = result;
    while !entry.is_null() {
        let (mut address, mut length, mut family, mut socktype, mut protocol, mut canonname) =
            (core::ptr::null(), 0, 0, 0, 0, core::ptr::null());
        entry = unsafe {
            nat_socket_addrinfo_read(entry, &mut address, &mut length, &mut family, &mut socktype, &mut protocol, &mut canonname)
        };
        let canonname = if canonname.is_null() { Value::NIL } else { string_from_c_str(canonname, ne)? };
        let item = new_array(
            &[
                binary_string(address, length, ne)?,
                Value::from_fixnum(family as i64),
                Value::from_fixnum(socktype as i64),
                Value::from_fixnum(protocol as i64),
                canonname,
            ],
            ne,
        )?;
        send_with_arguments(env, output, c"<<", &[item], ne)?;
    }
    Ok(output)
}

fn socket_gai_strerror(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    string_from_c_str(unsafe { gai_strerror(int(env, args.get(0), ne)?) }, ne)
}

// [sockaddr, flags] => [host, service], or the getnameinfo error code.
fn socket_getnameinfo(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (address, length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let flags = int(env, args.get(1), ne)?;
    let mut host = [0 as c_char; HOST_SIZE];
    let mut service = [0 as c_char; SERVICE_SIZE];
    let code = unsafe {
        getnameinfo(address, length as u32, host.as_mut_ptr(), HOST_SIZE as u32, service.as_mut_ptr(), SERVICE_SIZE as u32, flags)
    };
    if code != 0 {
        if code == constant(Constant::EaiSystem) {
            return raise_errno(env, ne);
        }
        return Ok(Value::from_fixnum(code as i64));
    }
    let host = binary_string(host.as_ptr().cast(), unsafe { strlen(host.as_ptr()) }, ne)?;
    let service = binary_string(service.as_ptr().cast(), unsafe { strlen(service.as_ptr()) }, ne)?;
    new_array(&[host, service], ne)
}

fn socket_family(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (address, length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let family = unsafe { nat_socket_family(address, length) };
    Ok(if family < 0 { Value::NIL } else { Value::from_fixnum(family as i64) })
}

fn socket_unix_path_max(_: *mut c_void, _: Value, _: CallArgs, _: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_fixnum(unsafe { nat_socket_unix_path_max() } as i64))
}

fn socket_pack_unix(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (path, length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let mut storage = [0u8; STORAGE_SIZE];
    let size = unsafe { nat_socket_pack_unix(path, length, storage.as_mut_ptr()) };
    if size == 0 {
        return Ok(Value::NIL);
    }
    binary_string(storage.as_ptr(), size, ne)
}

fn socket_unpack_unix(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (address, length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let (mut path, mut path_length) = (core::ptr::null(), 0);
    if unsafe { nat_socket_unpack_unix(address, length, &mut path, &mut path_length) } != 0 {
        return Ok(Value::NIL);
    }
    natalie_runtime::ext::utf8_string(path, path_length, ne)
}

fn socket_unpack_inet(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (address, length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let mut port = 0;
    let mut host = [0 as c_char; 64];
    if unsafe { nat_socket_unpack_inet(address, length, &mut port, host.as_mut_ptr(), host.len()) } < 0 {
        return Ok(Value::NIL);
    }
    let host = string_from_c_str(host.as_ptr(), ne)?;
    new_array(&[Value::from_fixnum(port as i64), host], ne)
}

fn socket_inet_pton(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let family = int(env, args.get(0), ne)?;
    let host = CText::new(env, args.get(1), ne)?;
    let mut buffer = [0u8; 16];
    check(env, unsafe { inet_pton(family, host.0, buffer.as_mut_ptr().cast()) }, ne)
}

// [fd, peer] => the socket's own address, or its peer's when `peer` is true.
fn socket_address(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    let mut storage = [0u8; STORAGE_SIZE];
    let mut length = STORAGE_SIZE as u32;
    let result = if args.get(1).is_truthy() {
        unsafe { getpeername(fd, storage.as_mut_ptr(), &mut length) }
    } else {
        unsafe { getsockname(fd, storage.as_mut_ptr(), &mut length) }
    };
    check(env, result, ne)?;
    binary_string(storage.as_ptr(), core::cmp::min(length as usize, STORAGE_SIZE), ne)
}

fn socket_getsockopt(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    let (level, name) = (int(env, args.get(1), ne)?, int(env, args.get(2), ne)?);
    let mut buffer = [0u8; 1024];
    let mut length = buffer.len() as u32;
    check(env, unsafe { getsockopt(fd, level, name, buffer.as_mut_ptr().cast(), &mut length) }, ne)?;
    binary_string(buffer.as_ptr(), core::cmp::min(length as usize, buffer.len()), ne)
}

fn socket_setsockopt(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    let (level, name) = (int(env, args.get(1), ne)?, int(env, args.get(2), ne)?);
    let (data, length) = string_bytes(string_argument(env, args.get(3), ne)?);
    check(env, unsafe { setsockopt(fd, level, name, data.cast(), length as u32) }, ne)
}

fn socket_shutdown(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    check(env, unsafe { shutdown(fd, int(env, args.get(1), ne)?) }, ne)
}

// [family, type, protocol] => a new socket's fd, close-on-exec.
fn socket_open(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (family, kind, protocol) = (int(env, args.get(0), ne)?, int(env, args.get(1), ne)?, int(env, args.get(2), ne)?);
    let fd = unsafe { socket(family, kind, protocol) };
    if fd == -1 {
        return raise_errno(env, ne);
    }
    set_cloexec(fd);
    Ok(Value::from_fixnum(fd as i64))
}

fn socket_pair(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (family, kind, protocol) = (int(env, args.get(0), ne)?, int(env, args.get(1), ne)?, int(env, args.get(2), ne)?);
    let mut fds = [0 as c_int; 2];
    check(env, unsafe { socketpair(family, kind, protocol, fds.as_mut_ptr()) }, ne)?;
    new_array(&[Value::from_fixnum(fds[0] as i64), Value::from_fixnum(fds[1] as i64)], ne)
}

fn socket_bind(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    let (address, length) = string_bytes(string_argument(env, args.get(1), ne)?);
    check(env, unsafe { bind(fd, address, length as u32) }, ne)
}

fn socket_listen(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    check(env, unsafe { listen(fd, int(env, args.get(1), ne)?) }, ne)
}

fn socket_error(fd: c_int) -> c_int {
    let mut value: c_int = 0;
    let mut length = core::mem::size_of::<c_int>() as u32;
    let (level, name) = (constant(Constant::SolSocket), constant(Constant::SoError));
    if unsafe { getsockopt(fd, level, name, (&mut value as *mut c_int).cast(), &mut length) } == -1 {
        return last_errno();
    }
    value
}

fn wait_connected(fd: c_int, timeout: c_int) -> c_int {
    loop {
        let events = (constant(Constant::Pollin) | constant(Constant::Pollout)) as i16;
        let mut target = PollFd { fd, events, revents: 0 };
        let result = unsafe { poll(&mut target, 1, timeout) };
        if result == -1 && last_errno() == constant(Constant::Eintr) {
            continue;
        }
        if result == -1 {
            return last_errno();
        }
        return if result == 0 { -1 } else { 0 };
    }
}

// [fd, sockaddr, timeout_ms, lenient] => 0 when connected, -1 when the
// timeout passed, or the errno that stopped it. `lenient` follows MRI's
// TCPSocket: the fd is made nonblocking, and errors that mean the connect
// completed after all count as success.
fn socket_connect(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    let (address, length) = string_bytes(string_argument(env, args.get(1), ne)?);
    let timeout = int(env, args.get(2), ne)?;
    let lenient = args.get(3).is_truthy();
    if lenient && !set_nonblock(fd) {
        return Ok(Value::from_fixnum(last_errno() as i64));
    }
    if unsafe { connect(fd, address, length as u32) } == 0 {
        return Ok(Value::from_fixnum(0));
    }
    let code = last_errno();
    let (eintr, eagain, einprogress) = (constant(Constant::Eintr), constant(Constant::Eagain), constant(Constant::Einprogress));
    let (ealready, eisconn) = (constant(Constant::Ealready), constant(Constant::Eisconn));
    let waitable = code == einprogress || (lenient && (code == eintr || code == eagain));
    if !waitable {
        return Ok(Value::from_fixnum(code as i64));
    }
    let pending = socket_error(fd);
    if lenient {
        let fatal = pending == ealready
            || pending == eisconn
            || pending == constant(Constant::Econnrefused)
            || pending == constant(Constant::Ehostunreach);
        if fatal {
            return Ok(Value::from_fixnum(pending as i64));
        }
    } else if pending != 0 {
        return Ok(Value::from_fixnum(pending as i64));
    }
    let waited = wait_connected(fd, timeout);
    if waited != 0 {
        return Ok(Value::from_fixnum(waited as i64));
    }
    let result = socket_error(fd);
    let connected = result == 0
        || (lenient
            && (result == eintr || result == eagain || result == einprogress || result == ealready || result == eisconn));
    Ok(Value::from_fixnum(if connected { 0 } else { result as i64 }))
}

// [fd, nonblock] => [fd, sockaddr] for an accepted connection, or nil when
// none is waiting.
fn socket_accept(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    let nonblock = args.get(1).is_truthy();
    let mut storage = [0u8; STORAGE_SIZE];
    let mut length = STORAGE_SIZE as u32;
    let accepted = unsafe { accept(fd, storage.as_mut_ptr(), &mut length) };
    if accepted == -1 {
        if would_block(last_errno()) {
            return Ok(Value::NIL);
        }
        return raise_errno(env, ne);
    }
    set_cloexec(accepted);
    if nonblock {
        set_nonblock(accepted);
    }
    let address = binary_string(storage.as_ptr(), core::cmp::min(length as usize, STORAGE_SIZE), ne)?;
    new_array(&[Value::from_fixnum(accepted as i64), address], ne)
}

// [fd, maxlen, flags, from] => the bytes received (with the sender's
// sockaddr when `from` is true), or nil when nothing is waiting.
fn socket_recv(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    let maxlen = integer_argument(env, args.get(1), ne)?.max(0) as usize;
    let flags = int(env, args.get(2), ne)?;
    let from = args.get(3).is_truthy();
    let buffer = unsafe { malloc(core::cmp::max(maxlen, 1)) }.cast::<u8>();
    if buffer.is_null() {
        return natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory", ne);
    }
    let mut storage = [0u8; STORAGE_SIZE];
    let mut length = STORAGE_SIZE as u32;
    let flags = flags | constant(Constant::MsgDontwait);
    let received = unsafe { recvfrom(fd, buffer.cast(), maxlen, flags, storage.as_mut_ptr(), &mut length) };
    let result = if received < 0 {
        let code = last_errno();
        unsafe { free(buffer.cast()) };
        if would_block(code) {
            return Ok(Value::NIL);
        }
        return raise_errno_code(env, code, ne);
    } else {
        binary_string(buffer, received as usize, ne)
    };
    unsafe { free(buffer.cast()) };
    let data = result?;
    if !from {
        return Ok(data);
    }
    let address = binary_string(storage.as_ptr(), core::cmp::min(length as usize, STORAGE_SIZE), ne)?;
    new_array(&[data, address], ne)
}

fn socket_send(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let fd = fd(env, &args, ne)?;
    let (message, length) = string_bytes(string_argument(env, args.get(1), ne)?);
    let flags = int(env, args.get(2), ne)?;
    let (address, address_length) =
        if args.get(3).is_nil() { (core::ptr::null(), 0) } else { string_bytes(string_argument(env, args.get(3), ne)?) };
    let sent = unsafe { sendto(fd, message.cast(), length, flags, address, address_length as u32) };
    if sent < 0 {
        return raise_errno(env, ne);
    }
    Ok(Value::from_fixnum(sent as i64))
}

fn socket_close_fd(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    check(env, unsafe { close(fd(env, &args, ne)?) }, ne)
}

fn socket_gethostname(env: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let mut name = [0 as c_char; 256];
    check(env, unsafe { gethostname(name.as_mut_ptr(), name.len().wrapping_sub(1)) }, ne)?;
    binary_string(name.as_ptr().cast(), unsafe { strlen(name.as_ptr()) }, ne)
}

fn sockaddr_value(address: *const u8, ne: *mut c_void) -> RubyResult<Value> {
    if address.is_null() {
        return Ok(Value::NIL);
    }
    let family = unsafe { nat_socket_family(address, 16) };
    let length = unsafe { nat_socket_sockaddr_length(family) };
    if length == 0 || family == 1 {
        return Ok(Value::NIL);
    }
    binary_string(address, length, ne)
}

// => [[name, ifindex, flags, addr, netmask, broadaddr, dstaddr], ...], with
// AF_INET/AF_INET6 sockaddrs and nil for any other address.
fn socket_getifaddrs(env: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let mut list = core::ptr::null_mut();
    check(env, unsafe { getifaddrs(&mut list) }, ne)?;
    let output = collect_ifaddrs(env, list, ne);
    unsafe { freeifaddrs(list) };
    output
}

fn collect_ifaddrs(env: *mut c_void, list: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    let output = new_array(&[], ne)?;
    let mut entry = list;
    while !entry.is_null() {
        let (mut name, mut flags, mut index) = (core::ptr::null(), 0, 0);
        let (mut address, mut netmask, mut broadcast, mut destination) =
            (core::ptr::null(), core::ptr::null(), core::ptr::null(), core::ptr::null());
        entry = unsafe {
            nat_socket_ifaddrs_read(entry, &mut name, &mut flags, &mut index, &mut address, &mut netmask, &mut broadcast, &mut destination)
        };
        let item = new_array(
            &[
                string_from_c_str(name, ne)?,
                Value::from_fixnum(index as i64),
                Value::from_fixnum(flags as i64),
                sockaddr_value(address, ne)?,
                sockaddr_value(netmask, ne)?,
                sockaddr_value(broadcast, ne)?,
                sockaddr_value(destination, ne)?,
            ],
            ne,
        )?;
        send_with_arguments(env, output, c"<<", &[item], ne)?;
    }
    Ok(output)
}

fn socket_getservbyname(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let name = CText::new(env, args.get(0), ne)?;
    let protocol = CText::new(env, args.get(1), ne)?;
    let mut port = 0;
    if unsafe { nat_socket_getservbyname(name.0, protocol.0, &mut port) } != 0 {
        return Ok(Value::NIL);
    }
    Ok(Value::from_fixnum(port as i64))
}

fn socket_getservbyport(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let port = int(env, args.get(0), ne)?;
    let protocol = CText::new(env, args.get(1), ne)?;
    let name = unsafe { nat_socket_getservbyport(port, protocol.0) };
    if name.is_null() {
        return Ok(Value::NIL);
    }
    string_from_c_str(name, ne)
}

natalie_runtime::rust_call!(nat_rust_socket_getaddrinfo, socket_getaddrinfo);
natalie_runtime::rust_call!(nat_rust_socket_gai_strerror, socket_gai_strerror);
natalie_runtime::rust_call!(nat_rust_socket_getnameinfo, socket_getnameinfo);
natalie_runtime::rust_call!(nat_rust_socket_family, socket_family);
natalie_runtime::rust_call!(nat_rust_socket_unix_path_max, socket_unix_path_max);
natalie_runtime::rust_call!(nat_rust_socket_pack_unix, socket_pack_unix);
natalie_runtime::rust_call!(nat_rust_socket_unpack_unix, socket_unpack_unix);
natalie_runtime::rust_call!(nat_rust_socket_unpack_inet, socket_unpack_inet);
natalie_runtime::rust_call!(nat_rust_socket_inet_pton, socket_inet_pton);
natalie_runtime::rust_call!(nat_rust_socket_address, socket_address);
natalie_runtime::rust_call!(nat_rust_socket_getsockopt, socket_getsockopt);
natalie_runtime::rust_call!(nat_rust_socket_setsockopt, socket_setsockopt);
natalie_runtime::rust_call!(nat_rust_socket_shutdown, socket_shutdown);
natalie_runtime::rust_call!(nat_rust_socket_open, socket_open);
natalie_runtime::rust_call!(nat_rust_socket_pair, socket_pair);
natalie_runtime::rust_call!(nat_rust_socket_bind, socket_bind);
natalie_runtime::rust_call!(nat_rust_socket_listen, socket_listen);
natalie_runtime::rust_call!(nat_rust_socket_connect, socket_connect);
natalie_runtime::rust_call!(nat_rust_socket_accept, socket_accept);
natalie_runtime::rust_call!(nat_rust_socket_recv, socket_recv);
natalie_runtime::rust_call!(nat_rust_socket_send, socket_send);
natalie_runtime::rust_call!(nat_rust_socket_close_fd, socket_close_fd);
natalie_runtime::rust_call!(nat_rust_socket_gethostname, socket_gethostname);
natalie_runtime::rust_call!(nat_rust_socket_getifaddrs, socket_getifaddrs);
natalie_runtime::rust_call!(nat_rust_socket_getservbyname, socket_getservbyname);
natalie_runtime::rust_call!(nat_rust_socket_getservbyport, socket_getservbyport);

fn socket_raise_errno(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let code = int(env, args.get(0), ne)?;
    raise_errno_code(env, code, ne)
}

// [sockaddr, lookup] => [family, port, host, ip] for an AF_INET or AF_INET6
// sockaddr. With `lookup`, host is the reverse lookup of ip.
fn socket_ipaddr(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let sockaddr = string_argument(env, args.get(0), ne)?;
    let (address, length) = string_bytes(sockaddr);
    let mut port = 0;
    let mut text = [0 as c_char; 64];
    let family = unsafe { nat_socket_unpack_inet(address, length, &mut port, text.as_mut_ptr(), text.len()) };
    if family < 0 {
        return natalie_runtime::ext::integer_error(env, c"NotImplementedError", c"IPSocket#addr only supports AF_INET and AF_INET6", ne);
    }
    let name = if family == constant(Constant::AfInet6) { c"AF_INET6" } else { c"AF_INET" };
    let ip = string_from_c_str(text.as_ptr(), ne)?;
    let host = if args.get(1).is_truthy() {
        let mut host = [0 as c_char; HOST_SIZE];
        let flags = constant(Constant::NiNamereqd);
        let code = unsafe { getnameinfo(address, length as u32, host.as_mut_ptr(), HOST_SIZE as u32, core::ptr::null_mut(), 0, flags) };
        if code != 0 {
            let message = natalie_runtime::ext::format_start(c"getnameinfo: ", ne)?;
            let reason = string_from_c_str(unsafe { gai_strerror(code) }, ne)?;
            let message = send_with_arguments(env, message, c"+", &[reason], ne)?;
            let error = natalie_runtime::ext::top_level_constant(env, c"SocketError", ne)?;
            return raise_message(env, error, message, ne);
        }
        string_from_c_str(host.as_ptr(), ne)?
    } else {
        ip
    };
    new_array(&[string_from_c_str(name.as_ptr(), ne)?, Value::from_fixnum(port as i64), host, ip], ne)
}

// [class, nonblock] with the listening socket as the receiver => [socket,
// sockaddr] for the next connection, or nil in nonblocking mode when none
// is waiting. A blocking accept waits with IO#wait_readable first, since
// the listening fd may block. With no class,
// the result has the new fd in place of a socket.
fn socket_accept_io(env: *mut c_void, server: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    if send_with_arguments(env, server, c"closed?", &[], ne)?.is_truthy() {
        return natalie_runtime::ext::integer_error(env, c"IOError", c"closed stream", ne);
    }
    let fd = int(env, send_with_arguments(env, server, c"fileno", &[], ne)?, ne)?;
    let (klass, nonblock) = (args.get(0), args.get(1).is_truthy());
    if nonblock {
        set_nonblock(fd);
    }
    let mut storage = [0u8; STORAGE_SIZE];
    let accepted = loop {
        if !nonblock {
            send_with_arguments(env, server, c"wait_readable", &[], ne)?;
        }
        let mut length = STORAGE_SIZE as u32;
        let accepted = unsafe { accept(fd, storage.as_mut_ptr(), &mut length) };
        if accepted != -1 {
            break (accepted, core::cmp::min(length as usize, STORAGE_SIZE));
        }
        if !would_block(last_errno()) {
            return raise_errno(env, ne);
        }
        if nonblock {
            return Ok(Value::NIL);
        }
    };
    let (accepted, length) = accepted;
    set_cloexec(accepted);
    set_nonblock(accepted);
    let sockaddr = binary_string(storage.as_ptr(), length, ne)?;
    let fd_value = Value::from_fixnum(accepted as i64);
    if klass.is_nil() {
        return new_array(&[fd_value, sockaddr], ne);
    }
    let socket = send_with_arguments(env, klass, c"for_fd", &[fd_value], ne)?;
    let basic_socket = natalie_runtime::ext::top_level_constant(env, c"BasicSocket", ne)?;
    let lookup = send_with_arguments(env, basic_socket, c"do_not_reverse_lookup", &[], ne)?;
    send_with_arguments(env, socket, c"do_not_reverse_lookup=", &[lookup], ne)?;
    new_array(&[socket, sockaddr], ne)
}

natalie_runtime::rust_call!(nat_rust_socket_raise_errno, socket_raise_errno);
natalie_runtime::rust_call!(nat_rust_socket_ipaddr, socket_ipaddr);
natalie_runtime::rust_call!(nat_rust_socket_accept_io, socket_accept_io);
