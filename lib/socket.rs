#![no_std]

// Socket system calls for lib/socket.rb, which builds the Ruby API on top of
// them. Each takes file descriptors and packed sockaddr Strings, raises the
// errno's SystemCallError on failure, and returns nil where Ruby decides
// what to do instead: a call that would block, or a lookup with no result.
// Struct layouts that differ by platform go through `socket_support.c`.

use core::ffi::{c_int, CStr};
use natalie_runtime::ext::{
    binary_string, integer_argument, last_errno, new_array, raise_errno, raise_errno_code, raise_message, send_with_arguments,
    string_argument, string_from_c_str, with_string_bytes, with_string_copy, CallArgs, Env, RubyResult, Value,
};
use sys::{CText, HeapBuffer, SockAddr};

const STORAGE_SIZE: usize = 128;
const HOST_SIZE: usize = 1025;
const SERVICE_SIZE: usize = 32;

// The libc and socket_support.c calls, each wrapped so its arguments come
// from Rust references and slices. Calls that set errno return it as the
// error of a Result.
mod sys {
    use super::STORAGE_SIZE;
    use core::ffi::{c_char, c_int, c_uint, c_void, CStr};
    use core::marker::PhantomData;
    use core::ptr;

    extern "C" {
        fn nat_socket_family(address: *const u8, length: usize) -> c_int;
        fn nat_socket_unix_path_max() -> usize;
        fn nat_socket_pack_unix(path: *const u8, length: usize, out: *mut u8) -> usize;
        fn nat_socket_unpack_unix(address: *const u8, length: usize, path: *mut *const u8, path_length: *mut usize) -> c_int;
        fn nat_socket_unpack_inet(address: *const u8, length: usize, port: *mut c_int, host: *mut c_char, host_size: usize) -> c_int;
        fn nat_socket_sockaddr_length(family: c_int) -> usize;
        fn nat_socket_getaddrinfo(
            node: *const c_char,
            service: *const c_char,
            family: c_int,
            socktype: c_int,
            protocol: c_int,
            flags: c_int,
            result: *mut *mut c_void,
        ) -> c_int;
        fn nat_socket_addrinfo_read(
            entry: *mut c_void,
            address: *mut *const u8,
            length: *mut usize,
            family: *mut c_int,
            socktype: *mut c_int,
            protocol: *mut c_int,
            canonname: *mut *const c_char,
        ) -> *mut c_void;
        fn nat_socket_freeaddrinfo(result: *mut c_void);
        fn nat_socket_constant(which: c_int) -> c_int;
        fn nat_socket_ifaddrs_read(
            entry: *mut c_void,
            name: *mut *const c_char,
            flags: *mut c_uint,
            index: *mut c_uint,
            address: *mut *const u8,
            netmask: *mut *const u8,
            broadcast: *mut *const u8,
            destination: *mut *const u8,
        ) -> *mut c_void;
        fn nat_socket_getservbyname(name: *const c_char, protocol: *const c_char, port: *mut c_int) -> c_int;
        fn nat_socket_getservbyport(port: c_int, protocol: *const c_char, name: *mut c_char, size: usize) -> c_int;

        fn gai_strerror(code: c_int) -> *const c_char;
        fn getnameinfo(
            address: *const u8,
            length: u32,
            host: *mut c_char,
            host_length: u32,
            service: *mut c_char,
            service_length: u32,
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
    }

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    const AF_UNIX: c_int = 1;

    fn errno_result(result: c_int) -> Result<c_int, c_int> {
        if result == -1 {
            Err(natalie_runtime::ext::last_errno())
        } else {
            Ok(result)
        }
    }

    fn text_ptr(text: Option<&CStr>) -> *const c_char {
        text.map_or(ptr::null(), CStr::as_ptr)
    }

    /// A packed sockaddr, sized and aligned like `struct sockaddr_storage`.
    #[repr(C, align(8))]
    pub(super) struct SockAddr {
        storage: [u8; STORAGE_SIZE],
        length: u32,
    }

    impl SockAddr {
        /// Room for any address a call may write.
        pub(super) fn empty() -> Self {
            Self { storage: [0; STORAGE_SIZE], length: STORAGE_SIZE as u32 }
        }

        /// The address's bytes. A call reports the full length of an address
        /// it truncated, so the length is capped at the storage.
        pub(super) fn as_bytes(&self) -> &[u8] {
            self.storage.get(..self.length as usize).unwrap_or(&self.storage)
        }

        /// A sockaddr_un for `path`, or None when the path doesn't fit.
        pub(super) fn unix(path: &[u8]) -> Option<Self> {
            // SAFETY: nat_socket_sockaddr_length has no preconditions.
            if unsafe { nat_socket_sockaddr_length(AF_UNIX) } > STORAGE_SIZE {
                return None;
            }
            let mut address = Self::empty();
            // SAFETY: the storage holds a sockaddr_un, as checked above, and
            // the C side reads `path.len()` bytes.
            let size = unsafe { nat_socket_pack_unix(path.as_ptr(), path.len(), address.storage.as_mut_ptr()) };
            if size == 0 {
                return None;
            }
            address.length = size as u32;
            Some(address)
        }

        fn parts(&mut self) -> (*mut u8, &mut u32) {
            self.length = STORAGE_SIZE as u32;
            (self.storage.as_mut_ptr(), &mut self.length)
        }
    }

    /// The family of a packed sockaddr, or -1 when it's too short to have one.
    pub(super) fn family(address: &[u8]) -> c_int {
        // SAFETY: the C side reads at most `address.len()` bytes.
        unsafe { nat_socket_family(address.as_ptr(), address.len()) }
    }

    /// The path in a packed AF_UNIX sockaddr, or None for any other address.
    pub(super) fn unix_path(address: &[u8]) -> Option<&[u8]> {
        let (mut path, mut length) = (ptr::null(), 0);
        // SAFETY: the C side reads at most `address.len()` bytes.
        if unsafe { nat_socket_unpack_unix(address.as_ptr(), address.len(), &mut path, &mut length) } != 0 {
            return None;
        }
        if length == 0 {
            return Some(&[]);
        }
        let start = (path as usize).wrapping_sub(address.as_ptr() as usize);
        address.get(start..start.wrapping_add(length))
    }

    /// The family and port of a packed AF_INET or AF_INET6 sockaddr, writing
    /// its numeric host to `host` as a C string.
    pub(super) fn unpack_inet(address: &[u8], host: &mut [u8]) -> Option<(c_int, c_int)> {
        let mut port = 0;
        // SAFETY: the C side reads at most `address.len()` bytes and writes
        // at most `host.len()`.
        let family = unsafe { nat_socket_unpack_inet(address.as_ptr(), address.len(), &mut port, host.as_mut_ptr().cast(), host.len()) };
        if family < 0 {
            None
        } else {
            Some((family, port))
        }
    }

    pub(super) fn unix_path_max() -> usize {
        // SAFETY: no preconditions.
        unsafe { nat_socket_unix_path_max() }
    }

    pub(super) fn constant(which: c_int) -> c_int {
        // SAFETY: the C side bounds-checks `which`.
        unsafe { nat_socket_constant(which) }
    }

    pub(super) fn gai_strerror_text(code: c_int) -> &'static CStr {
        // SAFETY: gai_strerror returns a static NUL-terminated string.
        unsafe { CStr::from_ptr(gai_strerror(code)) }
    }

    /// Writes the host (and service, when given) names of a packed sockaddr
    /// as C strings, returning getnameinfo's code.
    pub(super) fn name_info(address: &[u8], host: &mut [u8], service: Option<&mut [u8]>, flags: c_int) -> c_int {
        let (service, service_length) = match service {
            Some(service) => (service.as_mut_ptr().cast(), service.len() as u32),
            None => (ptr::null_mut(), 0),
        };
        // SAFETY: each buffer pointer comes with its own length.
        unsafe {
            getnameinfo(address.as_ptr(), address.len() as u32, host.as_mut_ptr().cast(), host.len() as u32, service, service_length, flags)
        }
    }

    /// inet_pton's result, or 0 for no host.
    pub(super) fn parse_address(family: c_int, host: Option<&CStr>) -> Result<c_int, c_int> {
        let Some(host) = host else { return Ok(0) };
        let mut buffer = [0u8; 16];
        // SAFETY: 16 bytes hold an in6_addr, the largest address inet_pton writes.
        errno_result(unsafe { inet_pton(family, host.as_ptr(), buffer.as_mut_ptr().cast()) })
    }

    /// The socket's own address, or its peer's.
    pub(super) fn socket_address(fd: c_int, peer: bool, address: &mut SockAddr) -> Result<c_int, c_int> {
        let (storage, length) = address.parts();
        // SAFETY: `length` is the size of the storage.
        errno_result(unsafe {
            if peer {
                getpeername(fd, storage, length)
            } else {
                getsockname(fd, storage, length)
            }
        })
    }

    /// Reads an option into `value`, returning the length written.
    pub(super) fn get_option(fd: c_int, level: c_int, name: c_int, value: &mut [u8]) -> Result<usize, c_int> {
        let mut length = value.len() as u32;
        // SAFETY: `length` is the size of `value`.
        errno_result(unsafe { getsockopt(fd, level, name, value.as_mut_ptr().cast(), &mut length) })?;
        Ok(length as usize)
    }

    pub(super) fn set_option(fd: c_int, level: c_int, name: c_int, value: &[u8]) -> Result<c_int, c_int> {
        // SAFETY: the kernel reads `value.len()` bytes.
        errno_result(unsafe { setsockopt(fd, level, name, value.as_ptr().cast(), value.len() as u32) })
    }

    pub(super) fn shutdown_socket(fd: c_int, how: c_int) -> Result<c_int, c_int> {
        // SAFETY: no memory is passed.
        errno_result(unsafe { shutdown(fd, how) })
    }

    pub(super) fn open_socket(family: c_int, kind: c_int, protocol: c_int) -> Result<c_int, c_int> {
        // SAFETY: no memory is passed.
        errno_result(unsafe { socket(family, kind, protocol) })
    }

    pub(super) fn socket_pair(family: c_int, kind: c_int, protocol: c_int, fds: &mut [c_int; 2]) -> Result<c_int, c_int> {
        // SAFETY: `fds` holds the two fds socketpair writes.
        errno_result(unsafe { socketpair(family, kind, protocol, fds.as_mut_ptr()) })
    }

    pub(super) fn bind_socket(fd: c_int, address: &[u8]) -> Result<c_int, c_int> {
        // SAFETY: the kernel reads `address.len()` bytes.
        errno_result(unsafe { bind(fd, address.as_ptr(), address.len() as u32) })
    }

    pub(super) fn listen_socket(fd: c_int, backlog: c_int) -> Result<c_int, c_int> {
        // SAFETY: no memory is passed.
        errno_result(unsafe { listen(fd, backlog) })
    }

    pub(super) fn connect_socket(fd: c_int, address: &[u8]) -> Result<c_int, c_int> {
        // SAFETY: the kernel reads `address.len()` bytes.
        errno_result(unsafe { connect(fd, address.as_ptr(), address.len() as u32) })
    }

    pub(super) fn accept_socket(fd: c_int, address: &mut SockAddr) -> Result<c_int, c_int> {
        let (storage, length) = address.parts();
        // SAFETY: `length` is the size of the storage.
        errno_result(unsafe { accept(fd, storage, length) })
    }

    /// Receives into `buffer`, returning the bytes received.
    pub(super) fn receive<'a>(fd: c_int, buffer: &'a mut HeapBuffer, flags: c_int, from: &mut SockAddr) -> Result<&'a [u8], c_int> {
        let (storage, length) = from.parts();
        // SAFETY: the kernel writes at most `buffer.length` bytes to the
        // buffer and at most `length` to the storage.
        let received = unsafe { recvfrom(fd, buffer.bytes.cast(), buffer.length, flags, storage, length) };
        if received < 0 {
            return Err(natalie_runtime::ext::last_errno());
        }
        // SAFETY: the kernel initialized the first `received` bytes.
        Ok(unsafe { natalie_runtime::ext::bytes_at(buffer.bytes, received as usize) })
    }

    pub(super) fn send(fd: c_int, message: &[u8], flags: c_int, address: Option<&[u8]>) -> Result<isize, c_int> {
        let (address, address_length) = address.map_or((ptr::null(), 0), |address| (address.as_ptr(), address.len() as u32));
        // SAFETY: the kernel reads each buffer up to its length.
        let sent = unsafe { sendto(fd, message.as_ptr().cast(), message.len(), flags, address, address_length) };
        if sent < 0 {
            Err(natalie_runtime::ext::last_errno())
        } else {
            Ok(sent)
        }
    }

    /// Polls one fd, returning the number of ready fds.
    pub(super) fn poll_one(fd: c_int, events: i16, timeout: c_int) -> Result<c_int, c_int> {
        let mut target = PollFd { fd, events, revents: 0 };
        // SAFETY: `target` is one pollfd.
        errno_result(unsafe { poll(&mut target, 1, timeout) })
    }

    /// fcntl with an integer argument.
    pub(super) fn fcntl_int(fd: c_int, command: c_int, argument: c_int) -> c_int {
        // SAFETY: the commands used here take an int or ignore it.
        unsafe { fcntl(fd, command, argument) }
    }

    pub(super) fn close_fd(fd: c_int) -> Result<c_int, c_int> {
        // SAFETY: no memory is passed.
        errno_result(unsafe { close(fd) })
    }

    /// Writes the host name to `name`, leaving its last byte untouched.
    pub(super) fn host_name(name: &mut [u8]) -> Result<c_int, c_int> {
        // SAFETY: gethostname writes at most `name.len() - 1` bytes.
        errno_result(unsafe { gethostname(name.as_mut_ptr().cast(), name.len().wrapping_sub(1)) })
    }

    pub(super) fn service_port(name: Option<&CStr>, protocol: Option<&CStr>) -> Option<c_int> {
        let name = name?;
        let mut port = 0;
        // SAFETY: both strings are NUL-terminated or null.
        if unsafe { nat_socket_getservbyname(name.as_ptr(), text_ptr(protocol), &mut port) } != 0 {
            return None;
        }
        Some(port)
    }

    /// The service name for `port`, copied into `buffer`.
    pub(super) fn service_name<'a>(port: c_int, protocol: Option<&CStr>, buffer: &'a mut [u8]) -> Option<&'a CStr> {
        // SAFETY: the protocol is NUL-terminated or null, and the C side
        // writes at most `buffer.len()` bytes, NUL included.
        let status = unsafe { nat_socket_getservbyport(port, text_ptr(protocol), buffer.as_mut_ptr().cast(), buffer.len()) };
        if status != 0 {
            return None;
        }
        CStr::from_bytes_until_nul(buffer).ok()
    }

    /// A NUL-terminated copy of a String's bytes on the C heap, or no text.
    pub(super) struct CText(*mut c_char);

    impl CText {
        pub(super) const NONE: Self = CText(ptr::null_mut());

        /// None when out of memory.
        pub(super) fn copy(bytes: &[u8]) -> Option<Self> {
            // SAFETY: malloc has no preconditions.
            let copy = unsafe { malloc(bytes.len().wrapping_add(1)) }.cast::<u8>();
            if copy.is_null() {
                return None;
            }
            // SAFETY: `copy` has room for the bytes and a NUL.
            unsafe {
                ptr::copy_nonoverlapping(bytes.as_ptr(), copy, bytes.len());
                copy.add(bytes.len()).write(0);
            }
            Some(CText(copy.cast()))
        }

        pub(super) fn as_c_str(&self) -> Option<&CStr> {
            if self.0.is_null() {
                return None;
            }
            // SAFETY: `copy` NUL-terminated this allocation, which `self` owns.
            Some(unsafe { CStr::from_ptr(self.0) })
        }
    }

    impl Drop for CText {
        fn drop(&mut self) {
            // SAFETY: the pointer is null or this text's own allocation.
            unsafe { free(self.0.cast()) };
        }
    }

    /// An uninitialized buffer on the C heap.
    pub(super) struct HeapBuffer {
        bytes: *mut u8,
        length: usize,
    }

    impl HeapBuffer {
        /// None when out of memory.
        pub(super) fn new(length: usize) -> Option<Self> {
            // SAFETY: malloc has no preconditions.
            let bytes = unsafe { malloc(core::cmp::max(length, 1)) }.cast::<u8>();
            if bytes.is_null() {
                None
            } else {
                Some(Self { bytes, length })
            }
        }
    }

    impl Drop for HeapBuffer {
        fn drop(&mut self) {
            // SAFETY: `bytes` is this buffer's own allocation.
            unsafe { free(self.bytes.cast()) };
        }
    }

    /// The results of a getaddrinfo lookup.
    pub(super) struct AddrInfoList(*mut c_void);

    pub(super) struct AddrInfo<'a> {
        pub(super) address: &'a [u8],
        pub(super) family: c_int,
        pub(super) socktype: c_int,
        pub(super) protocol: c_int,
        pub(super) canonname: Option<&'a CStr>,
    }

    pub(super) struct AddrInfoIter<'a> {
        entry: *mut c_void,
        list: PhantomData<&'a AddrInfoList>,
    }

    /// Looks up `node` and `service`, or returns getaddrinfo's error code.
    pub(super) fn lookup(
        node: Option<&CStr>,
        service: Option<&CStr>,
        family: c_int,
        socktype: c_int,
        protocol: c_int,
        flags: c_int,
    ) -> Result<AddrInfoList, c_int> {
        let mut result = ptr::null_mut();
        // SAFETY: both strings are NUL-terminated or null.
        let code = unsafe { nat_socket_getaddrinfo(text_ptr(node), text_ptr(service), family, socktype, protocol, flags, &mut result) };
        if code != 0 {
            Err(code)
        } else {
            Ok(AddrInfoList(result))
        }
    }

    impl AddrInfoList {
        pub(super) fn iter(&self) -> AddrInfoIter<'_> {
            AddrInfoIter { entry: self.0, list: PhantomData }
        }
    }

    impl Drop for AddrInfoList {
        fn drop(&mut self) {
            // SAFETY: the list came from getaddrinfo and is freed once.
            unsafe { nat_socket_freeaddrinfo(self.0) };
        }
    }

    impl<'a> Iterator for AddrInfoIter<'a> {
        type Item = AddrInfo<'a>;

        fn next(&mut self) -> Option<AddrInfo<'a>> {
            if self.entry.is_null() {
                return None;
            }
            let (mut address, mut length, mut family, mut socktype, mut protocol, mut canonname) = (ptr::null(), 0, 0, 0, 0, ptr::null());
            // SAFETY: `entry` is an addrinfo in the list, which outlives 'a.
            self.entry = unsafe {
                nat_socket_addrinfo_read(self.entry, &mut address, &mut length, &mut family, &mut socktype, &mut protocol, &mut canonname)
            };
            // SAFETY: ai_addr holds ai_addrlen bytes and ai_canonname is null
            // or a C string, both owned by the list.
            let (address, canonname) = unsafe {
                (natalie_runtime::ext::bytes_at(address, length), if canonname.is_null() { None } else { Some(CStr::from_ptr(canonname)) })
            };
            Some(AddrInfo { address, family, socktype, protocol, canonname })
        }
    }

    /// The machine's network interfaces, from getifaddrs.
    pub(super) struct IfAddrsList(*mut c_void);

    pub(super) struct IfAddr<'a> {
        pub(super) name: &'a CStr,
        pub(super) flags: c_uint,
        pub(super) index: c_uint,
        pub(super) address: Option<&'a [u8]>,
        pub(super) netmask: Option<&'a [u8]>,
        pub(super) broadcast: Option<&'a [u8]>,
        pub(super) destination: Option<&'a [u8]>,
    }

    pub(super) struct IfAddrsIter<'a> {
        entry: *mut c_void,
        list: PhantomData<&'a IfAddrsList>,
    }

    pub(super) fn interfaces() -> Result<IfAddrsList, c_int> {
        let mut list = ptr::null_mut();
        // SAFETY: getifaddrs writes one pointer.
        errno_result(unsafe { getifaddrs(&mut list) })?;
        Ok(IfAddrsList(list))
    }

    impl IfAddrsList {
        pub(super) fn iter(&self) -> IfAddrsIter<'_> {
            IfAddrsIter { entry: self.0, list: PhantomData }
        }
    }

    impl Drop for IfAddrsList {
        fn drop(&mut self) {
            // SAFETY: the list came from getifaddrs and is freed once.
            unsafe { freeifaddrs(self.0) };
        }
    }

    /// An interface's AF_INET or AF_INET6 address, or None for null or any
    /// other family.
    ///
    /// # Safety
    ///
    /// `address` is null or a sockaddr from the getifaddrs list, valid for 'a.
    unsafe fn interface_address<'a>(address: *const u8) -> Option<&'a [u8]> {
        if address.is_null() {
            return None;
        }
        // SAFETY: a getifaddrs sockaddr is at least a 16-byte struct sockaddr.
        let family = unsafe { nat_socket_family(address, 16) };
        // SAFETY: no preconditions.
        let length = unsafe { nat_socket_sockaddr_length(family) };
        if length == 0 || family == AF_UNIX {
            return None;
        }
        // SAFETY: a sockaddr of this family is `length` bytes long.
        Some(unsafe { natalie_runtime::ext::bytes_at(address, length) })
    }

    impl<'a> Iterator for IfAddrsIter<'a> {
        type Item = IfAddr<'a>;

        fn next(&mut self) -> Option<IfAddr<'a>> {
            if self.entry.is_null() {
                return None;
            }
            let (mut name, mut flags, mut index) = (ptr::null(), 0, 0);
            let (mut address, mut netmask, mut broadcast, mut destination) = (ptr::null(), ptr::null(), ptr::null(), ptr::null());
            // SAFETY: `entry` is an ifaddrs in the list, which outlives 'a,
            // and its name is a C string and its addresses null or sockaddrs
            // owned by the list.
            unsafe {
                self.entry = nat_socket_ifaddrs_read(
                    self.entry,
                    &mut name,
                    &mut flags,
                    &mut index,
                    &mut address,
                    &mut netmask,
                    &mut broadcast,
                    &mut destination,
                );
                Some(IfAddr {
                    name: CStr::from_ptr(name),
                    flags,
                    index,
                    address: interface_address(address),
                    netmask: interface_address(netmask),
                    broadcast: interface_address(broadcast),
                    destination: interface_address(destination),
                })
            }
        }
    }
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
    sys::constant(which as c_int)
}

fn int(env: Env, value: Value) -> RubyResult<c_int> {
    Ok(integer_argument(env, value)? as c_int)
}

fn fd(env: Env, args: &CallArgs) -> RubyResult<c_int> {
    int(env, args.get(0))
}

fn no_memory<T>(env: Env) -> RubyResult<T> {
    natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory")
}

// A C copy of an optional String argument; no text for nil.
fn c_text(env: Env, value: Value) -> RubyResult<CText> {
    if value.is_nil() {
        return Ok(CText::NONE);
    }
    match with_string_bytes(string_argument(env, value)?, CText::copy) {
        Some(text) => Ok(text),
        None => no_memory(env),
    }
}

// The text before the first NUL in a buffer a C call filled.
fn c_text_bytes(buffer: &[u8]) -> &[u8] {
    CStr::from_bytes_until_nul(buffer).map_or(buffer, CStr::to_bytes)
}

fn check<T: Into<i64>>(env: Env, result: Result<T, c_int>) -> RubyResult<Value> {
    match result {
        Ok(value) => Ok(Value::from_fixnum(value.into())),
        Err(code) => raise_errno_code(env, code),
    }
}

fn would_block(code: c_int) -> bool {
    code == constant(Constant::Eagain) || code == constant(Constant::Ewouldblock) || code == constant(Constant::Eintr)
}

fn set_nonblock(fd: c_int) -> bool {
    let flags = sys::fcntl_int(fd, constant(Constant::FGetfl), 0);
    flags != -1 && sys::fcntl_int(fd, constant(Constant::FSetfl), flags | constant(Constant::ONonblock)) != -1
}

fn set_cloexec(fd: c_int) {
    sys::fcntl_int(fd, constant(Constant::FSetfd), constant(Constant::FdCloexec));
}

// [node, service, family, socktype, protocol, flags] => [[sockaddr, family,
// socktype, protocol, canonname], ...], or the getaddrinfo error code.
fn socket_getaddrinfo(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let node = c_text(env, args.get(0))?;
    let service = c_text(env, args.get(1))?;
    let hints = [int(env, args.get(2))?, int(env, args.get(3))?, int(env, args.get(4))?, int(env, args.get(5))?];
    let list = match sys::lookup(node.as_c_str(), service.as_c_str(), hints[0], hints[1], hints[2], hints[3]) {
        Ok(list) => list,
        Err(code) if code == constant(Constant::EaiSystem) => return raise_errno(env),
        Err(code) => return Ok(Value::from_fixnum(code as i64)),
    };
    let output = new_array(&[])?;
    for info in list.iter() {
        let canonname = match info.canonname {
            Some(name) => string_from_c_str(name)?,
            None => Value::NIL,
        };
        let item = new_array(&[
            binary_string(info.address)?,
            Value::from_fixnum(info.family as i64),
            Value::from_fixnum(info.socktype as i64),
            Value::from_fixnum(info.protocol as i64),
            canonname,
        ])?;
        send_with_arguments(env, output, c"<<", &[item])?;
    }
    Ok(output)
}

fn socket_gai_strerror(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    string_from_c_str(sys::gai_strerror_text(int(env, args.get(0))?))
}

// [sockaddr, flags] => [host, service], or the getnameinfo error code.
fn socket_getnameinfo(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let address = string_argument(env, args.get(0))?;
    let flags = int(env, args.get(1))?;
    let mut host = [0u8; HOST_SIZE];
    let mut service = [0u8; SERVICE_SIZE];
    let code = with_string_copy(address, |address| sys::name_info(address, &mut host, Some(&mut service), flags));
    if code != 0 {
        if code == constant(Constant::EaiSystem) {
            return raise_errno(env);
        }
        return Ok(Value::from_fixnum(code as i64));
    }
    new_array(&[binary_string(c_text_bytes(&host))?, binary_string(c_text_bytes(&service))?])
}

fn socket_family(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let family = with_string_bytes(string_argument(env, args.get(0))?, sys::family);
    Ok(if family < 0 { Value::NIL } else { Value::from_fixnum(family as i64) })
}

fn socket_unix_path_max(_: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    Ok(Value::from_fixnum(sys::unix_path_max() as i64))
}

fn socket_pack_unix(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    match with_string_bytes(string_argument(env, args.get(0))?, SockAddr::unix) {
        Some(address) => binary_string(address.as_bytes()),
        None => Ok(Value::NIL),
    }
}

fn socket_unpack_unix(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let mut path = [0u8; STORAGE_SIZE];
    let length = with_string_bytes(string_argument(env, args.get(0))?, |address| {
        let found = sys::unix_path(address)?;
        let slot = path.get_mut(..found.len())?;
        slot.copy_from_slice(found);
        Some(found.len())
    });
    match length {
        Some(length) => natalie_runtime::ext::utf8_string(path.get(..length).unwrap_or(&[])),
        None => Ok(Value::NIL),
    }
}

fn socket_unpack_inet(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let mut host = [0u8; 64];
    let Some((_, port)) = with_string_bytes(string_argument(env, args.get(0))?, |address| sys::unpack_inet(address, &mut host)) else {
        return Ok(Value::NIL);
    };
    let host = natalie_runtime::ext::utf8_string(c_text_bytes(&host))?;
    new_array(&[Value::from_fixnum(port as i64), host])
}

fn socket_inet_pton(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let family = int(env, args.get(0))?;
    let host = c_text(env, args.get(1))?;
    check(env, sys::parse_address(family, host.as_c_str()))
}

// [fd, peer] => the socket's own address, or its peer's when `peer` is true.
fn socket_address(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    let mut address = SockAddr::empty();
    check(env, sys::socket_address(fd, args.get(1).is_truthy(), &mut address))?;
    binary_string(address.as_bytes())
}

fn socket_getsockopt(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    let (level, name) = (int(env, args.get(1))?, int(env, args.get(2))?);
    let mut buffer = [0u8; 1024];
    let length = match sys::get_option(fd, level, name, &mut buffer) {
        Ok(length) => length,
        Err(code) => return raise_errno_code(env, code),
    };
    binary_string(buffer.get(..length).unwrap_or(&buffer))
}

fn socket_setsockopt(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    let (level, name) = (int(env, args.get(1))?, int(env, args.get(2))?);
    let data = string_argument(env, args.get(3))?;
    check(env, with_string_copy(data, |data| sys::set_option(fd, level, name, data)))
}

fn socket_shutdown(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    check(env, sys::shutdown_socket(fd, int(env, args.get(1))?))
}

// [family, type, protocol] => a new socket's fd, close-on-exec.
fn socket_open(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let (family, kind, protocol) = (int(env, args.get(0))?, int(env, args.get(1))?, int(env, args.get(2))?);
    let fd = match sys::open_socket(family, kind, protocol) {
        Ok(fd) => fd,
        Err(code) => return raise_errno_code(env, code),
    };
    set_cloexec(fd);
    Ok(Value::from_fixnum(fd as i64))
}

fn socket_pair(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let (family, kind, protocol) = (int(env, args.get(0))?, int(env, args.get(1))?, int(env, args.get(2))?);
    let mut fds = [0 as c_int; 2];
    check(env, sys::socket_pair(family, kind, protocol, &mut fds))?;
    new_array(&[Value::from_fixnum(fds[0] as i64), Value::from_fixnum(fds[1] as i64)])
}

fn socket_bind(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    let address = string_argument(env, args.get(1))?;
    check(env, with_string_copy(address, |address| sys::bind_socket(fd, address)))
}

fn socket_listen(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    check(env, sys::listen_socket(fd, int(env, args.get(1))?))
}

fn socket_error(fd: c_int) -> c_int {
    let mut value = [0u8; core::mem::size_of::<c_int>()];
    match sys::get_option(fd, constant(Constant::SolSocket), constant(Constant::SoError), &mut value) {
        Ok(_) => c_int::from_ne_bytes(value),
        Err(code) => code,
    }
}

fn wait_connected(fd: c_int, timeout: c_int) -> c_int {
    loop {
        let events = (constant(Constant::Pollin) | constant(Constant::Pollout)) as i16;
        return match sys::poll_one(fd, events, timeout) {
            Err(code) if code == constant(Constant::Eintr) => continue,
            Err(code) => code,
            Ok(0) => -1,
            Ok(_) => 0,
        };
    }
}

// [fd, sockaddr, timeout_ms, lenient] => 0 when connected, -1 when the
// timeout passed, or the errno that stopped it. `lenient` follows MRI's
// TCPSocket: the fd is made nonblocking, and errors that mean the connect
// completed after all count as success.
fn socket_connect(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    let address = string_argument(env, args.get(1))?;
    let timeout = int(env, args.get(2))?;
    let lenient = args.get(3).is_truthy();
    if lenient && !set_nonblock(fd) {
        return Ok(Value::from_fixnum(last_errno() as i64));
    }
    let Err(code) = with_string_copy(address, |address| sys::connect_socket(fd, address)) else {
        return Ok(Value::from_fixnum(0));
    };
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
        || (lenient && (result == eintr || result == eagain || result == einprogress || result == ealready || result == eisconn));
    Ok(Value::from_fixnum(if connected { 0 } else { result as i64 }))
}

// [fd, nonblock] => [fd, sockaddr] for an accepted connection, or nil when
// none is waiting.
fn socket_accept(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    let nonblock = args.get(1).is_truthy();
    let mut address = SockAddr::empty();
    let accepted = match sys::accept_socket(fd, &mut address) {
        Ok(accepted) => accepted,
        Err(code) if would_block(code) => return Ok(Value::NIL),
        Err(code) => return raise_errno_code(env, code),
    };
    set_cloexec(accepted);
    if nonblock {
        set_nonblock(accepted);
    }
    let address = binary_string(address.as_bytes())?;
    new_array(&[Value::from_fixnum(accepted as i64), address])
}

// [fd, maxlen, flags, from] => the bytes received (with the sender's
// sockaddr when `from` is true), or nil when nothing is waiting.
fn socket_recv(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    let maxlen = integer_argument(env, args.get(1))?.max(0) as usize;
    let flags = int(env, args.get(2))?;
    let from = args.get(3).is_truthy();
    let Some(mut buffer) = HeapBuffer::new(maxlen) else {
        return no_memory(env);
    };
    let mut address = SockAddr::empty();
    let flags = flags | constant(Constant::MsgDontwait);
    let data = match sys::receive(fd, &mut buffer, flags, &mut address) {
        Ok(received) => binary_string(received)?,
        Err(code) if would_block(code) => return Ok(Value::NIL),
        Err(code) => return raise_errno_code(env, code),
    };
    if !from {
        return Ok(data);
    }
    let address = binary_string(address.as_bytes())?;
    new_array(&[data, address])
}

fn socket_send(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = fd(env, &args)?;
    let message = string_argument(env, args.get(1))?;
    let flags = int(env, args.get(2))?;
    let address = if args.get(3).is_nil() { None } else { Some(string_argument(env, args.get(3))?) };
    let sent = with_string_copy(message, |message| match address {
        None => sys::send(fd, message, flags, None),
        Some(address) => with_string_copy(address, |address| sys::send(fd, message, flags, Some(address))),
    });
    match sent {
        Ok(sent) => Ok(Value::from_fixnum(sent as i64)),
        Err(code) => raise_errno_code(env, code),
    }
}

fn socket_close_fd(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    check(env, sys::close_fd(fd(env, &args)?))
}

fn socket_gethostname(env: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    let mut name = [0u8; 256];
    check(env, sys::host_name(&mut name))?;
    binary_string(c_text_bytes(&name))
}

fn interface_address(address: Option<&[u8]>) -> RubyResult<Value> {
    address.map_or(Ok(Value::NIL), binary_string)
}

// => [[name, ifindex, flags, addr, netmask, broadaddr, dstaddr], ...], with
// AF_INET/AF_INET6 sockaddrs and nil for any other address.
fn socket_getifaddrs(env: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    let list = match sys::interfaces() {
        Ok(list) => list,
        Err(code) => return raise_errno_code(env, code),
    };
    let output = new_array(&[])?;
    for interface in list.iter() {
        let item = new_array(&[
            string_from_c_str(interface.name)?,
            Value::from_fixnum(interface.index as i64),
            Value::from_fixnum(interface.flags as i64),
            interface_address(interface.address)?,
            interface_address(interface.netmask)?,
            interface_address(interface.broadcast)?,
            interface_address(interface.destination)?,
        ])?;
        send_with_arguments(env, output, c"<<", &[item])?;
    }
    Ok(output)
}

fn socket_getservbyname(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let name = c_text(env, args.get(0))?;
    let protocol = c_text(env, args.get(1))?;
    Ok(sys::service_port(name.as_c_str(), protocol.as_c_str()).map_or(Value::NIL, |port| Value::from_fixnum(port as i64)))
}

fn socket_getservbyport(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let port = int(env, args.get(0))?;
    let protocol = c_text(env, args.get(1))?;
    let mut buffer = [0u8; 256];
    sys::service_name(port, protocol.as_c_str(), &mut buffer).map_or(Ok(Value::NIL), string_from_c_str)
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

fn socket_raise_errno(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let code = int(env, args.get(0))?;
    raise_errno_code(env, code)
}

// What `socket_ipaddr` learned from a sockaddr.
enum IpAddr {
    NotInet,
    Found { family: c_int, port: c_int, lookup: c_int },
}

// [sockaddr, lookup] => [family, port, host, ip] for an AF_INET or AF_INET6
// sockaddr. With `lookup`, host is the reverse lookup of ip.
fn socket_ipaddr(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let sockaddr = string_argument(env, args.get(0))?;
    let lookup = args.get(1).is_truthy();
    let mut text = [0u8; 64];
    let mut host = [0u8; HOST_SIZE];
    let flags = constant(Constant::NiNamereqd);
    let found = with_string_copy(sockaddr, |address| {
        let Some((family, port)) = sys::unpack_inet(address, &mut text) else {
            return IpAddr::NotInet;
        };
        let lookup = if lookup { sys::name_info(address, &mut host, None, flags) } else { 0 };
        IpAddr::Found { family, port, lookup }
    });
    let IpAddr::Found { family, port, lookup: code } = found else {
        return natalie_runtime::ext::integer_error(env, c"NotImplementedError", c"IPSocket#addr only supports AF_INET and AF_INET6");
    };
    let name = if family == constant(Constant::AfInet6) { c"AF_INET6" } else { c"AF_INET" };
    let ip = natalie_runtime::ext::utf8_string(c_text_bytes(&text))?;
    let host = if lookup {
        if code != 0 {
            let message = natalie_runtime::ext::format_start(c"getnameinfo: ")?;
            let reason = string_from_c_str(sys::gai_strerror_text(code))?;
            let message = send_with_arguments(env, message, c"+", &[reason])?;
            let error = natalie_runtime::ext::top_level_constant(env, c"SocketError")?;
            return raise_message(env, error, message);
        }
        natalie_runtime::ext::utf8_string(c_text_bytes(&host))?
    } else {
        ip
    };
    new_array(&[string_from_c_str(name)?, Value::from_fixnum(port as i64), host, ip])
}

// [class, nonblock] with the listening socket as the receiver => [socket,
// sockaddr] for the next connection, or nil in nonblocking mode when none
// is waiting. A blocking accept waits with IO#wait_readable first, since
// the listening fd may block. With no class,
// the result has the new fd in place of a socket.
fn socket_accept_io(env: Env, server: Value, args: CallArgs) -> RubyResult<Value> {
    if send_with_arguments(env, server, c"closed?", &[])?.is_truthy() {
        return natalie_runtime::ext::integer_error(env, c"IOError", c"closed stream");
    }
    let fd = int(env, send_with_arguments(env, server, c"fileno", &[])?)?;
    let (klass, nonblock) = (args.get(0), args.get(1).is_truthy());
    if nonblock {
        set_nonblock(fd);
    }
    let mut address = SockAddr::empty();
    let accepted = loop {
        if !nonblock {
            send_with_arguments(env, server, c"wait_readable", &[])?;
        }
        match sys::accept_socket(fd, &mut address) {
            Ok(accepted) => break accepted,
            Err(code) if !would_block(code) => return raise_errno_code(env, code),
            Err(_) if nonblock => return Ok(Value::NIL),
            Err(_) => {}
        }
    };
    set_cloexec(accepted);
    set_nonblock(accepted);
    let sockaddr = binary_string(address.as_bytes())?;
    let fd_value = Value::from_fixnum(accepted as i64);
    if klass.is_nil() {
        return new_array(&[fd_value, sockaddr]);
    }
    let socket = send_with_arguments(env, klass, c"for_fd", &[fd_value])?;
    let basic_socket = natalie_runtime::ext::top_level_constant(env, c"BasicSocket")?;
    let lookup = send_with_arguments(env, basic_socket, c"do_not_reverse_lookup", &[])?;
    send_with_arguments(env, socket, c"do_not_reverse_lookup=", &[lookup])?;
    new_array(&[socket, sockaddr])
}

natalie_runtime::rust_call!(nat_rust_socket_raise_errno, socket_raise_errno);
natalie_runtime::rust_call!(nat_rust_socket_ipaddr, socket_ipaddr);
natalie_runtime::rust_call!(nat_rust_socket_accept_io, socket_accept_io);
