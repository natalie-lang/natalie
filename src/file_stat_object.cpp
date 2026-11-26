#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"

namespace Natalie {

// The raw stat fields, in the order src/file.rb reads them. Birth time is
// nil where the platform doesn't record it.
Value FileStatObject::field(nat_int_t index) const {
    switch (index) {
    case 0:
        return Value::integer(fstatus.st_mode);
    case 1:
        return Value::integer(fstatus.st_uid);
    case 2:
        return Value::integer(fstatus.st_gid);
    case 3:
        return Value::integer(fstatus.st_size);
    case 4:
        return Value::integer(fstatus.st_dev);
    case 5:
        return Value::integer(major(fstatus.st_dev));
    case 6:
        return Value::integer(minor(fstatus.st_dev));
    case 7:
        return Value::integer(fstatus.st_rdev);
    case 8:
        return Value::integer(major(fstatus.st_rdev));
    case 9:
        return Value::integer(minor(fstatus.st_rdev));
    case 10:
        return Value::integer(fstatus.st_ino);
    case 11:
        return Value::integer(fstatus.st_nlink);
    case 12:
        return Value::integer(fstatus.st_blksize);
    case 13:
        return Value::integer(fstatus.st_blocks);
    case 14:
        return Value::integer(fstatus.st_atim.tv_sec);
    case 15:
        return Value::integer(fstatus.st_atim.tv_nsec);
    case 16:
        return Value::integer(fstatus.st_mtim.tv_sec);
    case 17:
        return Value::integer(fstatus.st_mtim.tv_nsec);
    case 18:
        return Value::integer(fstatus.st_ctim.tv_sec);
    case 19:
        return Value::integer(fstatus.st_ctim.tv_nsec);
#if defined(__FreeBSD__) or defined(__NetBSD__) or defined(__APPLE__)
    case 20:
        return Value::integer(fstatus.st_birthtimespec.tv_sec);
    case 21:
        return Value::integer(fstatus.st_birthtimespec.tv_nsec);
#endif
    default:
        return Value::nil();
    }
}

extern "C" Rust::Status nat_rust_create_file_stat(std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(FileStatObject::create()); }, native_exception, payload);
}

extern "C" struct stat *nat_rust_file_stat_buffer(FileStatObject *stat) noexcept {
    return stat->buffer();
}

extern "C" uint64_t nat_rust_stat_field(FileStatObject *stat, int64_t index) noexcept {
    return nat_llvm_pack(stat->field(index));
}

}
