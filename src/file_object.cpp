#include "natalie.hpp"

#include "natalie/ioutil.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <pwd.h>

#include <errno.h>
#include <fcntl.h>
#include <filesystem>
// #include <fnmatch.h> // use ruby defined values instead of os-defined
#include <sys/file.h>
#include <sys/param.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <unistd.h>
#include <utime.h>

namespace Natalie {

Value FileObject::initialize(Env *env, Args &&args, Block *block) {
    auto kwargs = args.pop_keyword_hash();
    args.ensure_argc_between(env, 1, 3);
    auto filename = args.at(0);
    auto flags_obj = args.at(1, Value::nil());
    auto perm = args.at(2, Value::nil());
    const ioutil::flags_struct flags { env, flags_obj, kwargs };
    const auto modenum = ioutil::perm_to_mode(env, perm);

    if (filename.is_integer()) { // passing in a number uses fd number
        int fileno = IntegerMethods::convert_to_int(env, filename);
        String flags_str = String('r');
        if (!flags_obj.is_nil()) {
            flags_obj.assert_type(env, Object::Type::String, "String");
            flags_str = flags_obj.as_string()->string();
        }
        // NATFIXME: Rewrite fdopen to use fcntl(fileno, F_GETFL), parse flags and match
        FILE *fptr = ::fdopen(fileno, flags_str.c_str());
        if (fptr == nullptr) env->raise_errno();
        set_fileno(fileno); // NOLINT: We should close fptr without closing the fileno
    } else {
        filename = ioutil::convert_using_to_path(env, filename);
        int fileno = ::open(filename.as_string()->c_str(), flags.flags(), modenum);
        if (fileno == -1) env->raise_errno();
        set_fileno(fileno);
        set_path(filename.as_string());
    }
    set_fmode(fmode_from_oflags(flags.flags()));
    set_encoding(env, flags.external_encoding(), flags.internal_encoding());
    if (block)
        env->warn("File::new() does not take block; use File::open() instead");
    return this;
}

Value FileObject::absolute_path(Env *env, Value path, Optional<Value> dir_arg) {
    path = ioutil::convert_using_to_path(env, path);
    if (path.as_string()->start_with(env, { StringObject::create("/") }))
        return path;
    if ((!dir_arg || dir_arg->is_nil()) && path.as_string()->eq(env, StringObject::create("~")))
        return path;

    auto File = GlobalEnv::the()->Object()->const_fetch("File"_s);
    auto dir = dir_arg && !dir_arg->is_nil() ? dir_arg.value() : GlobalEnv::the()->Object()->const_fetch("Dir"_s).send(env, "pwd"_s);
    return File.send(env, "join"_s, { dir, path });
}

// Returns HOME or the passwd entry for the current user when the name is
// empty. The result stays valid until the next passwd lookup.
extern "C" const char *nat_rust_home_directory(const char *user, size_t length, bool *found) noexcept {
    *found = true;
    if (length == 0) {
        if (auto home = getenv("HOME"))
            return home;
        auto pw = getpwuid(getuid());
        return pw ? pw->pw_dir : "~";
    }
    String name(user, length);
    auto pw = getpwnam(name.c_str());
    if (!pw) {
        *found = false;
        return nullptr;
    }
    return pw->pw_dir;
}

extern "C" Rust::Status nat_rust_expand_path(Env *, StringObject *, StringObject *, std::exception_ptr *, uint64_t *) noexcept;

Value FileObject::expand_path(Env *env, Value path, Optional<Value> dir_arg) {
    auto *path_string = ioutil::convert_using_to_path(env, path);
    StringObject *directory = nullptr;
    if (dir_arg && !dir_arg->is_nil())
        directory = ioutil::convert_using_to_path(env, dir_arg.value());

    auto default_external = EncodingObject::default_external();
    auto target_encoding = path_string->encoding();
    if (!default_external->is_compatible_with(target_encoding))
        target_encoding->raise_compatibility_error(env, default_external);

    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_expand_path(env, path_string, directory, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// MRI defines these constants differently than the OS does in fnmatch.h
#define FNM_NOESCAPE 0x01
#define FNM_PATHNAME 0x02
#define FNM_DOTMATCH 0x04
#define FNM_CASEFOLD 0x08
#define FNM_EXTGLOB 0x10
#define FNM_SYSCASE 0
#define FNM_SHORTNAME 0

void FileObject::build_constants(Env *env, ModuleObject *fcmodule) {
    fcmodule->const_set("APPEND"_s, Value::integer(O_APPEND));
    fcmodule->const_set("RDONLY"_s, Value::integer(O_RDONLY));
    fcmodule->const_set("WRONLY"_s, Value::integer(O_WRONLY));
    fcmodule->const_set("TRUNC"_s, Value::integer(O_TRUNC));
    fcmodule->const_set("CREAT"_s, Value::integer(O_CREAT));
    fcmodule->const_set("DSYNC"_s, Value::integer(O_DSYNC));
    fcmodule->const_set("EXCL"_s, Value::integer(O_EXCL));
    fcmodule->const_set("NOCTTY"_s, Value::integer(O_NOCTTY));
    fcmodule->const_set("NOFOLLOW"_s, Value::integer(O_NOFOLLOW));
    fcmodule->const_set("NONBLOCK"_s, Value::integer(O_NONBLOCK));
    fcmodule->const_set("RDWR"_s, Value::integer(O_RDWR));
    fcmodule->const_set("SYNC"_s, Value::integer(O_SYNC));
    fcmodule->const_set("LOCK_EX"_s, Value::integer(LOCK_EX));
    fcmodule->const_set("LOCK_NB"_s, Value::integer(LOCK_NB));
    fcmodule->const_set("LOCK_SH"_s, Value::integer(LOCK_SH));
    fcmodule->const_set("LOCK_UN"_s, Value::integer(LOCK_UN));
    fcmodule->const_set("FNM_NOESCAPE"_s, Value::integer(FNM_NOESCAPE));
    fcmodule->const_set("FNM_PATHNAME"_s, Value::integer(FNM_PATHNAME));
    fcmodule->const_set("FNM_DOTMATCH"_s, Value::integer(FNM_DOTMATCH));
    fcmodule->const_set("FNM_CASEFOLD"_s, Value::integer(FNM_CASEFOLD));
    fcmodule->const_set("FNM_EXTGLOB"_s, Value::integer(FNM_EXTGLOB));
    fcmodule->const_set("FNM_SYSCASE"_s, Value::integer(FNM_SYSCASE));
    fcmodule->const_set("FNM_SHORTNAME"_s, Value::integer(FNM_SHORTNAME));
    fcmodule->const_set("SHARE_DELETE"_s, Value::integer(0)); // Windows only
    Value null_file = StringObject::create("/dev/null", Encoding::US_ASCII);
    null_file->freeze();
    fcmodule->const_set("NULL"_s, null_file);
}

}
