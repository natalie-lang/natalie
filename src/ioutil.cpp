#include "natalie/ioutil.hpp"
#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"

namespace Natalie {

namespace ioutil {
    // If the `path` is not a string, but has #to_path, then
    // execute #to_path.  Otherwise if it has #to_str, then
    // execute #to_str.  Make sure the path or to_path result is a String
    // before continuing.
    // This is common to many functions in FileObject and DirObject
    StringObject *convert_using_to_path(Env *env, Value path) {
        if (!path.is_string() && path.respond_to(env, "to_path"_s))
            path = path.send(env, "to_path"_s);
        if (!path.is_string() && path.respond_to(env, "to_str"_s))
            path = path.to_str(env);
        path.assert_type(env, Object::Type::String, "String");
        return path.as_string();
    }

    // accepts io or io-like object for fstat
    // accepts path or string like object for stat
    int object_stat(Env *env, Value io, struct stat *sb) {
        if (io.is_io() || io.respond_to(env, "to_io"_s)) {
            auto file_desc = io.to_io(env)->fileno();
            return ::fstat(file_desc, sb);
        }

        io = convert_using_to_path(env, io);
        return ::stat(io.as_string()->c_str(), sb);
    }

    extern "C" Rust::Status nat_rust_parse_open_options(Env *, uint64_t, uint64_t, OpenOptions *, std::exception_ptr *, uint64_t *) noexcept;

    flags_struct::flags_struct(Env *env, Value flags_obj, HashObject *kwargs) {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto kwargs_value = kwargs ? Value(kwargs) : Value::nil();
        auto status = nat_rust_parse_open_options(env, nat_llvm_pack(flags_obj), nat_llvm_pack(kwargs_value), &m_options, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
    }

    mode_t perm_to_mode(Env *env, Value perm) {
        if (!perm.is_nil())
            return IntegerMethods::convert_to_int(env, perm);
        else
            return S_IRUSR | S_IWUSR | S_IRGRP | S_IWGRP | S_IROTH | S_IWOTH; // 0660 default
    }
}

}
