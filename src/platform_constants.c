// Integer constants whose values come from system headers, for the Rust
// startup code that defines File::Constants and IO's SEEK_* constants, and
// the stdio setup it needs.
#ifdef __linux__
#define _GNU_SOURCE
#endif
#include <fcntl.h>
#include <stddef.h>
#include <stdio.h>
#include <sys/file.h>
#include <unistd.h>

struct nat_integer_constant {
    const char *name;
    long long value;
};

// MRI's fnmatch flags, which differ from the system's fnmatch.h.
#define NAT_FNM_NOESCAPE 0x01
#define NAT_FNM_PATHNAME 0x02
#define NAT_FNM_DOTMATCH 0x04
#define NAT_FNM_CASEFOLD 0x08
#define NAT_FNM_EXTGLOB 0x10

const struct nat_integer_constant nat_file_constants[] = {
    { "APPEND", O_APPEND },
#ifdef O_BINARY
    { "BINARY", O_BINARY },
#else
    { "BINARY", 0 },
#endif
    { "RDONLY", O_RDONLY },
    { "WRONLY", O_WRONLY },
    { "TRUNC", O_TRUNC },
    { "CREAT", O_CREAT },
    { "DSYNC", O_DSYNC },
    { "EXCL", O_EXCL },
    { "NOCTTY", O_NOCTTY },
    { "NOFOLLOW", O_NOFOLLOW },
    { "NONBLOCK", O_NONBLOCK },
    { "RDWR", O_RDWR },
    { "SYNC", O_SYNC },
    { "LOCK_EX", LOCK_EX },
    { "LOCK_NB", LOCK_NB },
    { "LOCK_SH", LOCK_SH },
    { "LOCK_UN", LOCK_UN },
    { "FNM_NOESCAPE", NAT_FNM_NOESCAPE },
    { "FNM_PATHNAME", NAT_FNM_PATHNAME },
    { "FNM_DOTMATCH", NAT_FNM_DOTMATCH },
    { "FNM_CASEFOLD", NAT_FNM_CASEFOLD },
    { "FNM_EXTGLOB", NAT_FNM_EXTGLOB },
    { "FNM_SYSCASE", 0 },
    { "FNM_SHORTNAME", 0 },
    // Windows only.
    { "SHARE_DELETE", 0 },
    { NULL, 0 },
};

const struct nat_integer_constant nat_io_constants[] = {
    { "SEEK_SET", SEEK_SET },
    { "SEEK_CUR", SEEK_CUR },
    { "SEEK_END", SEEK_END },
    { "SEEK_DATA", SEEK_DATA },
    { "SEEK_HOLE", SEEK_HOLE },
    { "READABLE", 1 },
    { "PRIORITY", 2 },
    { "WRITABLE", 4 },
    { NULL, 0 },
};

// Ruby flushes standard output at each newline.
void nat_line_buffer_stdout(void) {
    setvbuf(stdout, NULL, _IOLBF, 1024);
}
