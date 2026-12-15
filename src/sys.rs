// C library functions the runtime calls. Functions declared `safe` take and
// return plain values, so calling them can't violate memory safety; the
// wrappers below cover calls that pass pointers or are variadic.

use core::ffi::{c_int, c_long};

pub(crate) type Pid = c_int;

unsafe extern "C" {
    pub(crate) safe fn acos(x: f64) -> f64;
    pub(crate) safe fn acosh(x: f64) -> f64;
    pub(crate) safe fn asin(x: f64) -> f64;
    pub(crate) safe fn asinh(x: f64) -> f64;
    pub(crate) safe fn atan(x: f64) -> f64;
    pub(crate) safe fn atan2(y: f64, x: f64) -> f64;
    pub(crate) safe fn atanh(x: f64) -> f64;
    pub(crate) safe fn cbrt(x: f64) -> f64;
    pub(crate) safe fn ceil(x: f64) -> f64;
    pub(crate) safe fn cos(x: f64) -> f64;
    pub(crate) safe fn cosh(x: f64) -> f64;
    pub(crate) safe fn erf(x: f64) -> f64;
    pub(crate) safe fn erfc(x: f64) -> f64;
    pub(crate) safe fn exp(x: f64) -> f64;
    pub(crate) safe fn expm1(x: f64) -> f64;
    pub(crate) safe fn floor(x: f64) -> f64;
    pub(crate) safe fn ldexp(x: f64, exponent: c_int) -> f64;
    pub(crate) safe fn log(x: f64) -> f64;
    pub(crate) safe fn log10(x: f64) -> f64;
    pub(crate) safe fn log1p(x: f64) -> f64;
    pub(crate) safe fn log2(x: f64) -> f64;
    pub(crate) safe fn pow(base: f64, exponent: f64) -> f64;
    pub(crate) safe fn round(x: f64) -> f64;
    pub(crate) safe fn sin(x: f64) -> f64;
    pub(crate) safe fn sinh(x: f64) -> f64;
    pub(crate) safe fn sqrt(x: f64) -> f64;
    pub(crate) safe fn tan(x: f64) -> f64;
    pub(crate) safe fn tanh(x: f64) -> f64;
    pub(crate) safe fn tgamma(x: f64) -> f64;
    pub(crate) safe fn trunc(x: f64) -> f64;

    pub(crate) safe fn getpid() -> Pid;
    pub(crate) safe fn getppid() -> Pid;
    pub(crate) safe fn getuid() -> u32;
    pub(crate) safe fn geteuid() -> u32;
    pub(crate) safe fn getgid() -> u32;
    pub(crate) safe fn getegid() -> u32;
    pub(crate) safe fn getpgrp() -> Pid;
    pub(crate) safe fn getpgid(pid: Pid) -> Pid;
    pub(crate) safe fn setpgid(pid: Pid, group: Pid) -> c_int;
    pub(crate) safe fn getsid(pid: Pid) -> Pid;
    pub(crate) safe fn setsid() -> Pid;
    pub(crate) safe fn kill(pid: Pid, signal: c_int) -> c_int;
    pub(crate) safe fn killpg(group: Pid, signal: c_int) -> c_int;
    pub(crate) safe fn sched_yield() -> c_int;
    pub(crate) safe fn sysconf(name: c_int) -> c_long;

    pub(crate) safe fn close(fd: c_int) -> c_int;
    pub(crate) safe fn dup(fd: c_int) -> c_int;
    pub(crate) safe fn dup2(fd: c_int, target: c_int) -> c_int;
    pub(crate) safe fn fsync(fd: c_int) -> c_int;
    #[cfg(not(target_os = "macos"))]
    pub(crate) safe fn fdatasync(fd: c_int) -> c_int;
    pub(crate) safe fn isatty(fd: c_int) -> c_int;
    pub(crate) safe fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;

    #[link_name = "fcntl"]
    fn fcntl_variadic(fd: c_int, command: c_int, ...) -> c_int;
    fn frexp(x: f64, exponent: *mut c_int) -> f64;
    fn lgamma_r(x: f64, sign: *mut c_int) -> f64;
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut c_int;
}

/// `fcntl` for commands whose argument is an integer (or ignored).
pub(crate) fn fcntl(fd: c_int, command: c_int, argument: c_int) -> c_int {
    unsafe { fcntl_variadic(fd, command, argument) }
}

/// The calling thread's `errno`.
pub(crate) fn errno() -> c_int {
    unsafe { *errno_location() }
}

pub(crate) fn set_errno(value: c_int) {
    unsafe { *errno_location() = value };
}

/// The significand and binary exponent of `x`.
pub(crate) fn frexp_parts(x: f64) -> (f64, c_int) {
    let mut exponent = 0;
    let significand = unsafe { frexp(x, &mut exponent) };
    (significand, exponent)
}

/// `log(|Γ(x)|)` and the sign of `Γ(x)`.
pub(crate) fn log_gamma(x: f64) -> (f64, c_int) {
    let mut sign = 1;
    let value = unsafe { lgamma_r(x, &mut sign) };
    (value, sign)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Timespec {
    pub(crate) seconds: i64,
    pub(crate) nanoseconds: c_long,
}

unsafe extern "C" {
    #[link_name = "clock_gettime"]
    fn clock_gettime_raw(clock: c_int, time: *mut Timespec) -> c_int;
    #[link_name = "nanosleep"]
    fn nanosleep_raw(request: *const Timespec, remaining: *mut Timespec) -> c_int;
    #[link_name = "pipe"]
    fn pipe_raw(descriptors: *mut c_int) -> c_int;
    #[link_name = "getcwd"]
    fn getcwd_raw(buffer: *mut core::ffi::c_char, size: usize) -> *mut core::ffi::c_char;
    #[link_name = "getenv"]
    fn getenv_raw(name: *const core::ffi::c_char) -> *const core::ffi::c_char;
    #[link_name = "write"]
    fn write_raw(fd: c_int, buffer: *const core::ffi::c_void, count: usize) -> isize;
    #[link_name = "read"]
    fn read_raw(fd: c_int, buffer: *mut core::ffi::c_void, count: usize) -> isize;
    #[link_name = "pread"]
    fn pread_raw(fd: c_int, buffer: *mut core::ffi::c_void, count: usize, offset: i64) -> isize;
    #[link_name = "memmem"]
    fn memmem_raw(
        haystack: *const core::ffi::c_void,
        haystack_len: usize,
        needle: *const core::ffi::c_void,
        needle_len: usize,
    ) -> *const u8;
    #[link_name = "pwrite"]
    fn pwrite_raw(fd: c_int, buffer: *const core::ffi::c_void, count: usize, offset: i64) -> isize;
}

/// The time on `clock`, or None (with errno set) for an unknown clock.
pub(crate) fn clock_gettime(clock: c_int) -> Option<Timespec> {
    let mut time = Timespec::default();
    (unsafe { clock_gettime_raw(clock, &mut time) } == 0).then_some(time)
}

pub(crate) fn nanosleep(request: &Timespec) -> c_int {
    unsafe { nanosleep_raw(request, core::ptr::null_mut()) }
}

/// A new pipe's read and write ends, or None with errno set.
pub(crate) fn pipe() -> Option<[c_int; 2]> {
    let mut descriptors = [-1; 2];
    (unsafe { pipe_raw(descriptors.as_mut_ptr()) } == 0).then_some(descriptors)
}

/// Returns the working directory without its NUL terminator, or None
/// with errno set if the buffer is too small or the directory is unreadable.
pub(crate) fn getcwd(buffer: &mut [u8]) -> Option<&[u8]> {
    if unsafe { getcwd_raw(buffer.as_mut_ptr().cast(), buffer.len()) }.is_null() {
        return None;
    }
    Some(core::ffi::CStr::from_bytes_until_nul(buffer).ok()?.to_bytes())
}

/// The environment variable's value, or null. The string is owned by the C
/// library and changes when the environment does.
pub(crate) fn getenv(name: &core::ffi::CStr) -> *const core::ffi::c_char {
    unsafe { getenv_raw(name.as_ptr()) }
}

pub(crate) fn write_bytes(fd: c_int, bytes: &[u8]) -> isize {
    unsafe { write_raw(fd, bytes.as_ptr().cast(), bytes.len()) }
}

pub(crate) fn read_bytes(fd: c_int, buffer: &mut [u8]) -> isize {
    unsafe { read_raw(fd, buffer.as_mut_ptr().cast(), buffer.len()) }
}

/// The offset of the first `needle` in `haystack`.
pub(crate) fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let found = unsafe { memmem_raw(haystack.as_ptr().cast(), haystack.len(), needle.as_ptr().cast(), needle.len()) };
    (!found.is_null()).then(|| (found as usize).wrapping_sub(haystack.as_ptr() as usize))
}

pub(crate) fn pread_bytes(fd: c_int, buffer: &mut [u8], offset: i64) -> isize {
    unsafe { pread_raw(fd, buffer.as_mut_ptr().cast(), buffer.len(), offset) }
}

pub(crate) fn pwrite_bytes(fd: c_int, bytes: &[u8], offset: i64) -> isize {
    unsafe { pwrite_raw(fd, bytes.as_ptr().cast(), bytes.len(), offset) }
}
