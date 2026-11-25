#include "natalie.hpp"

namespace Natalie {

Value FileStatObject::initialize(Env *env, Value path) {
    if (!path.is_string() && path.respond_to(env, "to_path"_s))
        path = path.send(env, "to_path"_s, { path });

    path.assert_type(env, Object::Type::String, "String");
    if (::stat(path.as_string()->c_str(), &fstatus) != 0)
        env->raise_errno();
    return this;
}

// The raw stat fields, in the order src/file.rb reads them. Birth time is
// nil where the platform doesn't record it.
Value FileStatObject::field(Env *env, Value index) const {
    switch (IntegerMethods::convert_to_nat_int_t(env, index)) {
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

}
