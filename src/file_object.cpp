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

extern "C" Rust::Status nat_rust_file_initialize(Env *, uint64_t, const Args *, const Rust::Keyword *, Block *, std::exception_ptr *, uint64_t *) noexcept;

Value FileObject::initialize(Env *env, Args &&args, Block *block) {
    auto kwargs = args.pop_keyword_hash();
    const Rust::Keyword keywords[] = { Rust::Keyword { nat_llvm_pack(kwargs ? Value(kwargs) : Value::nil()), kwargs != nullptr } };
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_file_initialize(env, nat_llvm_pack(this), &args, keywords, block, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return this;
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

extern "C" Rust::Status nat_rust_file_expand_path_operation(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value FileObject::expand_path(Env *env, Value path, Optional<Value> dir_arg) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_file_expand_path_operation(env, nat_llvm_pack(path), nat_llvm_pack(dir_arg.value_or(Value::nil())), &native_exception, &payload);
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
