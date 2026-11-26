// Reads struct stat for src/file_object.rs, whose layout and device-number
// macros differ by platform.

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/stat.h>
#include <sys/types.h>

#ifdef __linux__
#include <sys/sysmacros.h>
#endif

#if defined(__APPLE__)
#define st_atim st_atimespec
#define st_ctim st_ctimespec
#define st_mtim st_mtimespec
#endif

size_t nat_file_stat_size(void) {
    return sizeof(struct stat);
}

// The raw stat fields, in the order src/file.rb reads them. Returns false
// for a field the platform doesn't record, such as birth time on Linux.
bool nat_file_stat_field(const struct stat *status, int index, int64_t *value) {
    switch (index) {
    case 0:
        *value = status->st_mode;
        return true;
    case 1:
        *value = status->st_uid;
        return true;
    case 2:
        *value = status->st_gid;
        return true;
    case 3:
        *value = status->st_size;
        return true;
    case 4:
        *value = status->st_dev;
        return true;
    case 5:
        *value = major(status->st_dev);
        return true;
    case 6:
        *value = minor(status->st_dev);
        return true;
    case 7:
        *value = status->st_rdev;
        return true;
    case 8:
        *value = major(status->st_rdev);
        return true;
    case 9:
        *value = minor(status->st_rdev);
        return true;
    case 10:
        *value = (int64_t)status->st_ino;
        return true;
    case 11:
        *value = status->st_nlink;
        return true;
    case 12:
        *value = status->st_blksize;
        return true;
    case 13:
        *value = status->st_blocks;
        return true;
    case 14:
        *value = status->st_atim.tv_sec;
        return true;
    case 15:
        *value = status->st_atim.tv_nsec;
        return true;
    case 16:
        *value = status->st_mtim.tv_sec;
        return true;
    case 17:
        *value = status->st_mtim.tv_nsec;
        return true;
    case 18:
        *value = status->st_ctim.tv_sec;
        return true;
    case 19:
        *value = status->st_ctim.tv_nsec;
        return true;
#if defined(__FreeBSD__) || defined(__NetBSD__) || defined(__APPLE__)
    case 20:
        *value = status->st_birthtimespec.tv_sec;
        return true;
    case 21:
        *value = status->st_birthtimespec.tv_nsec;
        return true;
#endif
    default:
        return false;
    }
}
