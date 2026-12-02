// Flat views of the platform's passwd, group, and utsname records for the
// Rust side of Etc, so Rust never depends on their per-platform layouts.
#define _GNU_SOURCE
#include <grp.h>
#include <limits.h>
#include <pwd.h>
#include <stddef.h>
#include <stdlib.h>
#include <sys/types.h>
#include <sys/utsname.h>
#include <unistd.h>

struct nat_etc_passwd {
    const char *name;
    const char *passwd;
    const char *gecos;
    const char *dir;
    const char *shell;
    long long uid;
    long long gid;
};

struct nat_etc_group {
    const char *name;
    const char *passwd;
    char **members;
    long long gid;
};

static int copy_passwd(const struct passwd *source, struct nat_etc_passwd *target) {
    if (!source)
        return 0;
    target->name = source->pw_name;
    target->passwd = source->pw_passwd;
    target->gecos = source->pw_gecos;
    target->dir = source->pw_dir;
    target->shell = source->pw_shell;
    target->uid = source->pw_uid;
    target->gid = source->pw_gid;
    return 1;
}

static int copy_group(const struct group *source, struct nat_etc_group *target) {
    if (!source)
        return 0;
    target->name = source->gr_name;
    target->passwd = source->gr_passwd;
    target->members = source->gr_mem;
    target->gid = source->gr_gid;
    return 1;
}

int nat_etc_getpwnam(const char *name, struct nat_etc_passwd *result) {
    return copy_passwd(getpwnam(name), result);
}

int nat_etc_getpwuid(long long uid, struct nat_etc_passwd *result) {
    return copy_passwd(getpwuid((uid_t)uid), result);
}

int nat_etc_getpwent(struct nat_etc_passwd *result) {
    return copy_passwd(getpwent(), result);
}

int nat_etc_getgrnam(const char *name, struct nat_etc_group *result) {
    return copy_group(getgrnam(name), result);
}

int nat_etc_getgrgid(long long gid, struct nat_etc_group *result) {
    return copy_group(getgrgid((gid_t)gid), result);
}

int nat_etc_getgrent(struct nat_etc_group *result) {
    return copy_group(getgrent(), result);
}

void nat_etc_setpwent(void) { setpwent(); }
void nat_etc_endpwent(void) { endpwent(); }
void nat_etc_setgrent(void) { setgrent(); }
void nat_etc_endgrent(void) { endgrent(); }

long long nat_etc_current_uid(void) { return getuid(); }
long long nat_etc_current_gid(void) { return getgid(); }

// Copies one uname field into buffer; field is 0..4 for sysname, nodename,
// release, version, and machine. Returns -1 when uname fails.
int nat_etc_uname_field(int field, char *buffer, size_t size) {
    struct utsname info;
    if (uname(&info) < 0)
        return -1;
    const char *source = field == 0 ? info.sysname
        : field == 1                ? info.nodename
        : field == 2                ? info.release
        : field == 3                ? info.version
                                    : info.machine;
    size_t index = 0;
    for (; index + 1 < size && source[index]; index++)
        buffer[index] = source[index];
    buffer[index] = '\0';
    return 0;
}

long nat_etc_nprocessors(void) { return sysconf(_SC_NPROCESSORS_ONLN); }

// Writes the per-user temporary directory on Darwin; elsewhere returns 0 so
// the caller falls back to /tmp. Returns confstr's length, which counts the
// terminating NUL.
// NOLINTNEXTLINE(readability-non-const-parameter)
size_t nat_etc_user_temp_dir(char *buffer, size_t size) {
#ifdef _CS_DARWIN_USER_TEMP_DIR
    return confstr(_CS_DARWIN_USER_TEMP_DIR, buffer, size);
#else
    (void)buffer;
    (void)size;
    return 0;
#endif
}
