// Platform constants from C headers, defined on Ruby modules by Rust
// (nat_rust_define_process_constants and friends).
#define _GNU_SOURCE
#include <fcntl.h>
#include <stddef.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

struct nat_platform_constant {
    const char *name;
    unsigned long long bits;
    int is_unsigned;
};

const struct nat_platform_constant nat_process_constants[] = {
#ifdef CLOCK_BOOTTIME
    { "CLOCK_BOOTTIME", (unsigned long long)CLOCK_BOOTTIME, 0 },
#endif
#ifdef CLOCK_BOOTTIME_ALARM
    { "CLOCK_BOOTTIME_ALARM", (unsigned long long)CLOCK_BOOTTIME_ALARM, 0 },
#endif
#ifdef CLOCK_MONOTONIC
    { "CLOCK_MONOTONIC", (unsigned long long)CLOCK_MONOTONIC, 0 },
#endif
#ifdef CLOCK_MONOTONIC_COARSE
    { "CLOCK_MONOTONIC_COARSE", (unsigned long long)CLOCK_MONOTONIC_COARSE, 0 },
#endif
#ifdef CLOCK_MONOTONIC_FAST
    { "CLOCK_MONOTONIC_FAST", (unsigned long long)CLOCK_MONOTONIC_FAST, 0 },
#endif
#ifdef CLOCK_MONOTONIC_PRECISE
    { "CLOCK_MONOTONIC_PRECISE", (unsigned long long)CLOCK_MONOTONIC_PRECISE, 0 },
#endif
#ifdef CLOCK_MONOTONIC_RAW
    { "CLOCK_MONOTONIC_RAW", (unsigned long long)CLOCK_MONOTONIC_RAW, 0 },
#endif
#ifdef CLOCK_MONOTONIC_RAW_APPROX
    { "CLOCK_MONOTONIC_RAW_APPROX", (unsigned long long)CLOCK_MONOTONIC_RAW_APPROX, 0 },
#endif
#ifdef CLOCK_PROCESS_CPUTIME_ID
    { "CLOCK_PROCESS_CPUTIME_ID", (unsigned long long)CLOCK_PROCESS_CPUTIME_ID, 0 },
#endif
#ifdef CLOCK_PROF
    { "CLOCK_PROF", (unsigned long long)CLOCK_PROF, 0 },
#endif
#ifdef CLOCK_REALTIME
    { "CLOCK_REALTIME", (unsigned long long)CLOCK_REALTIME, 0 },
#endif
#ifdef CLOCK_REALTIME_ALARM
    { "CLOCK_REALTIME_ALARM", (unsigned long long)CLOCK_REALTIME_ALARM, 0 },
#endif
#ifdef CLOCK_REALTIME_COARSE
    { "CLOCK_REALTIME_COARSE", (unsigned long long)CLOCK_REALTIME_COARSE, 0 },
#endif
#ifdef CLOCK_REALTIME_FAST
    { "CLOCK_REALTIME_FAST", (unsigned long long)CLOCK_REALTIME_FAST, 0 },
#endif
#ifdef CLOCK_REALTIME_PRECISE
    { "CLOCK_REALTIME_PRECISE", (unsigned long long)CLOCK_REALTIME_PRECISE, 0 },
#endif
#ifdef CLOCK_SECOND
    { "CLOCK_SECOND", (unsigned long long)CLOCK_SECOND, 0 },
#endif
#ifdef CLOCK_TAI
    { "CLOCK_TAI", (unsigned long long)CLOCK_TAI, 0 },
#endif
#ifdef CLOCK_THREAD_CPUTIME_ID
    { "CLOCK_THREAD_CPUTIME_ID", (unsigned long long)CLOCK_THREAD_CPUTIME_ID, 0 },
#endif
#ifdef CLOCK_UPTIME
    { "CLOCK_UPTIME", (unsigned long long)CLOCK_UPTIME, 0 },
#endif
#ifdef CLOCK_UPTIME_FAST
    { "CLOCK_UPTIME_FAST", (unsigned long long)CLOCK_UPTIME_FAST, 0 },
#endif
#ifdef CLOCK_UPTIME_PRECISE
    { "CLOCK_UPTIME_PRECISE", (unsigned long long)CLOCK_UPTIME_PRECISE, 0 },
#endif
#ifdef CLOCK_UPTIME_RAW
    { "CLOCK_UPTIME_RAW", (unsigned long long)CLOCK_UPTIME_RAW, 0 },
#endif
#ifdef CLOCK_UPTIME_RAW_APPROX
    { "CLOCK_UPTIME_RAW_APPROX", (unsigned long long)CLOCK_UPTIME_RAW_APPROX, 0 },
#endif
#ifdef CLOCK_VIRTUAL
    { "CLOCK_VIRTUAL", (unsigned long long)CLOCK_VIRTUAL, 0 },
#endif
#ifdef PRIO_PGRP
    { "PRIO_PGRP", (unsigned long long)PRIO_PGRP, 0 },
#endif
#ifdef PRIO_PROCESS
    { "PRIO_PROCESS", (unsigned long long)PRIO_PROCESS, 0 },
#endif
#ifdef PRIO_USER
    { "PRIO_USER", (unsigned long long)PRIO_USER, 0 },
#endif
#ifdef RLIMIT_AS
    { "RLIMIT_AS", (unsigned long long)RLIMIT_AS, 0 },
#endif
#ifdef RLIMIT_CORE
    { "RLIMIT_CORE", (unsigned long long)RLIMIT_CORE, 0 },
#endif
#ifdef RLIMIT_CPU
    { "RLIMIT_CPU", (unsigned long long)RLIMIT_CPU, 0 },
#endif
#ifdef RLIMIT_DATA
    { "RLIMIT_DATA", (unsigned long long)RLIMIT_DATA, 0 },
#endif
#ifdef RLIMIT_FSIZE
    { "RLIMIT_FSIZE", (unsigned long long)RLIMIT_FSIZE, 0 },
#endif
#ifdef RLIMIT_MEMLOCK
    { "RLIMIT_MEMLOCK", (unsigned long long)RLIMIT_MEMLOCK, 0 },
#endif
#ifdef RLIMIT_MSGQUEUE
    { "RLIMIT_MSGQUEUE", (unsigned long long)RLIMIT_MSGQUEUE, 0 },
#endif
#ifdef RLIMIT_NICE
    { "RLIMIT_NICE", (unsigned long long)RLIMIT_NICE, 0 },
#endif
#ifdef RLIMIT_NOFILE
    { "RLIMIT_NOFILE", (unsigned long long)RLIMIT_NOFILE, 0 },
#endif
#ifdef RLIMIT_NPROC
    { "RLIMIT_NPROC", (unsigned long long)RLIMIT_NPROC, 0 },
#endif
#ifdef RLIMIT_NPTS
    { "RLIMIT_NPTS", (unsigned long long)RLIMIT_NPTS, 0 },
#endif
#ifdef RLIMIT_RSS
    { "RLIMIT_RSS", (unsigned long long)RLIMIT_RSS, 0 },
#endif
#ifdef RLIMIT_RTPRIO
    { "RLIMIT_RTPRIO", (unsigned long long)RLIMIT_RTPRIO, 0 },
#endif
#ifdef RLIMIT_RTTIME
    { "RLIMIT_RTTIME", (unsigned long long)RLIMIT_RTTIME, 0 },
#endif
#ifdef RLIMIT_SBSIZE
    { "RLIMIT_SBSIZE", (unsigned long long)RLIMIT_SBSIZE, 0 },
#endif
#ifdef RLIMIT_SIGPENDING
    { "RLIMIT_SIGPENDING", (unsigned long long)RLIMIT_SIGPENDING, 0 },
#endif
#ifdef RLIMIT_STACK
    { "RLIMIT_STACK", (unsigned long long)RLIMIT_STACK, 0 },
#endif
#ifdef RLIM_INFINITY
    { "RLIM_INFINITY", (unsigned long long)RLIM_INFINITY, 1 },
#endif
#ifdef RLIM_SAVED_CUR
    { "RLIM_SAVED_CUR", (unsigned long long)RLIM_SAVED_CUR, 1 },
#endif
#ifdef RLIM_SAVED_MAX
    { "RLIM_SAVED_MAX", (unsigned long long)RLIM_SAVED_MAX, 1 },
#endif
#ifdef WNOHANG
    { "WNOHANG", (unsigned long long)WNOHANG, 0 },
#endif
#ifdef WUNTRACED
    { "WUNTRACED", (unsigned long long)WUNTRACED, 0 },
#endif
    { NULL, 0, 0 },
};

const struct nat_platform_constant nat_fcntl_constants[] = {
#ifdef FD_CLOEXEC
    { "FD_CLOEXEC", (unsigned long long)FD_CLOEXEC, 0 },
#endif
#ifdef F_DUPFD
    { "F_DUPFD", (unsigned long long)F_DUPFD, 0 },
#endif
#ifdef F_GETFD
    { "F_GETFD", (unsigned long long)F_GETFD, 0 },
#endif
#ifdef F_GETFL
    { "F_GETFL", (unsigned long long)F_GETFL, 0 },
#endif
#ifdef F_GETLK
    { "F_GETLK", (unsigned long long)F_GETLK, 0 },
#endif
#ifdef F_GETPIPE_SZ
    { "F_GETPIPE_SZ", (unsigned long long)F_GETPIPE_SZ, 0 },
#endif
#ifdef F_RDLCK
    { "F_RDLCK", (unsigned long long)F_RDLCK, 0 },
#endif
#ifdef F_SETFD
    { "F_SETFD", (unsigned long long)F_SETFD, 0 },
#endif
#ifdef F_SETFL
    { "F_SETFL", (unsigned long long)F_SETFL, 0 },
#endif
#ifdef F_SETLK
    { "F_SETLK", (unsigned long long)F_SETLK, 0 },
#endif
#ifdef F_SETLKW
    { "F_SETLKW", (unsigned long long)F_SETLKW, 0 },
#endif
#ifdef F_SETPIPE_SZ
    { "F_SETPIPE_SZ", (unsigned long long)F_SETPIPE_SZ, 0 },
#endif
#ifdef F_UNLCK
    { "F_UNLCK", (unsigned long long)F_UNLCK, 0 },
#endif
#ifdef F_WRLCK
    { "F_WRLCK", (unsigned long long)F_WRLCK, 0 },
#endif
#ifdef O_ACCMODE
    { "O_ACCMODE", (unsigned long long)O_ACCMODE, 0 },
#endif
#ifdef O_APPEND
    { "O_APPEND", (unsigned long long)O_APPEND, 0 },
#endif
#ifdef O_CREAT
    { "O_CREAT", (unsigned long long)O_CREAT, 0 },
#endif
#ifdef O_EXCL
    { "O_EXCL", (unsigned long long)O_EXCL, 0 },
#endif
#ifdef O_NDELAY
    { "O_NDELAY", (unsigned long long)O_NDELAY, 0 },
#endif
#ifdef O_NOCTTY
    { "O_NOCTTY", (unsigned long long)O_NOCTTY, 0 },
#endif
#ifdef O_NONBLOCK
    { "O_NONBLOCK", (unsigned long long)O_NONBLOCK, 0 },
#endif
#ifdef O_RDONLY
    { "O_RDONLY", (unsigned long long)O_RDONLY, 0 },
#endif
#ifdef O_RDWR
    { "O_RDWR", (unsigned long long)O_RDWR, 0 },
#endif
#ifdef O_TRUNC
    { "O_TRUNC", (unsigned long long)O_TRUNC, 0 },
#endif
#ifdef O_WRONLY
    { "O_WRONLY", (unsigned long long)O_WRONLY, 0 },
#endif
    { NULL, 0, 0 },
};

const struct nat_platform_constant nat_etc_constants[] = {
#ifdef _CS_PATH
    { "CS_PATH", (unsigned long long)_CS_PATH, 0 },
#endif
#ifdef _SC_ARG_MAX
    { "SC_ARG_MAX", (unsigned long long)_SC_ARG_MAX, 0 },
#endif
#ifdef _SC_CHILD_MAX
    { "SC_CHILD_MAX", (unsigned long long)_SC_CHILD_MAX, 0 },
#endif
#ifdef _SC_HOST_NAME_MAX
    { "SC_HOST_NAME_MAX", (unsigned long long)_SC_HOST_NAME_MAX, 0 },
#endif
#ifdef _SC_LOGIN_NAME_MAX
    { "SC_LOGIN_NAME_MAX", (unsigned long long)_SC_LOGIN_NAME_MAX, 0 },
#endif
#ifdef _SC_NGROUPS_MAX
    { "SC_NGROUPS_MAX", (unsigned long long)_SC_NGROUPS_MAX, 0 },
#endif
#ifdef _SC_CLK_TCK
    { "SC_CLK_TCK", (unsigned long long)_SC_CLK_TCK, 0 },
#endif
#ifdef _SC_OPEN_MAX
    { "SC_OPEN_MAX", (unsigned long long)_SC_OPEN_MAX, 0 },
#endif
#ifdef _SC_PAGESIZE
    { "SC_PAGESIZE", (unsigned long long)_SC_PAGESIZE, 0 },
#endif
#ifdef _SC_PAGE_SIZE
    { "SC_PAGE_SIZE", (unsigned long long)_SC_PAGE_SIZE, 0 },
#endif
#ifdef _SC_RE_DUP_MAX
    { "SC_RE_DUP_MAX", (unsigned long long)_SC_RE_DUP_MAX, 0 },
#endif
#ifdef _SC_STREAM_MAX
    { "SC_STREAM_MAX", (unsigned long long)_SC_STREAM_MAX, 0 },
#endif
#ifdef _SC_SYMLOOP_MAX
    { "SC_SYMLOOP_MAX", (unsigned long long)_SC_SYMLOOP_MAX, 0 },
#endif
#ifdef _SC_TTY_NAME_MAX
    { "SC_TTY_NAME_MAX", (unsigned long long)_SC_TTY_NAME_MAX, 0 },
#endif
#ifdef _SC_TZNAME_MAX
    { "SC_TZNAME_MAX", (unsigned long long)_SC_TZNAME_MAX, 0 },
#endif
#ifdef _SC_VERSION
    { "SC_VERSION", (unsigned long long)_SC_VERSION, 0 },
#endif
    { NULL, 0, 0 },
};
