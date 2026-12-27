// Read the platform's dirent layout without duplicating offsets in Rust.
#include <dirent.h>
#include <fcntl.h>
#include <stddef.h>
#include <sys/stat.h>

static const char *entry_type(DIR *dir, const struct dirent *entry) {
    unsigned char type = entry->d_type;
    if (type == DT_UNKNOWN) {
        struct stat status;
        int fd = dirfd(dir);
        if (fd >= 0 && fstatat(fd, entry->d_name, &status, AT_SYMLINK_NOFOLLOW) == 0)
            type = IFTODT(status.st_mode);
    }
    switch (type) {
    case DT_REG:
        return "file";
    case DT_DIR:
        return "directory";
    case DT_LNK:
        return "link";
    case DT_FIFO:
        return "fifo";
    case DT_BLK:
        return "blockSpecial";
    case DT_CHR:
        return "characterSpecial";
    case DT_SOCK:
        return "socket";
    default:
        return "unknown";
    }
}

const char *nat_dir_read(DIR *dir, const char **type) {
    struct dirent *entry = readdir(dir);
    if (!entry)
        return NULL;
    if (type)
        *type = entry_type(dir, entry);
    return entry->d_name;
}
