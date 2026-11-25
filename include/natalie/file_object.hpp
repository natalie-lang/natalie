#pragma once

#include <assert.h>
#include <fcntl.h>
#include <sys/stat.h>

#include "natalie/forward.hpp"
#include "natalie/io_object.hpp"
#include "natalie/string_object.hpp"
#include "natalie/symbol_object.hpp"

namespace Natalie {

class FileObject : public IoObject {
public:
    static FileObject *create() {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FileObject();
    }

    static FileObject *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FileObject(klass);
    }

    Value initialize(Env *, Args &&, Block *);

    static Value absolute_path(Env *env, Value path, Optional<Value> dir = {});
    static Value expand_path(Env *env, Value path, Optional<Value> dir = {});
    static void unlink(Env *env, Value path);
    static Value unlink(Env *env, Args &&args);

    static void build_constants(Env *env, ModuleObject *);

    static bool is_absolute_path(Env *env, Value path);
    static bool is_executable(Env *env, Value path);
    static bool is_executable_real(Env *env, Value path);
    static bool is_readable(Env *env, Value path);
    static bool is_readable_real(Env *env, Value path);
    static bool is_writable(Env *env, Value path);
    static bool is_writable_real(Env *env, Value path);

    static Value utime(Env *env, Args &&args);

    static Value umask(Env *env, Optional<Value> mask);
    static Value readlink(Env *, Value);
    static Value realpath(Env *, Value, Optional<Value>);

    static nat_int_t link(Env *env, Value from, Value to);
    static nat_int_t rename(Env *env, Value from, Value to);
    static nat_int_t symlink(Env *env, Value from, Value to);
    static nat_int_t mkfifo(Env *env, Value path, Optional<Value> mode);

    static Value chmod(Env *env, Args &&args);
    static Value chown(Env *env, Args &&args);
    Value chmod(Env *env, Value mode);
    Value chown(Env *env, Value uid, Value gid);

    static Value lutime(Env *, Args &&);

    Value flock(Env *, Value);
    Value lstat(Env *env) const; // instance method

    static int truncate(Env *env, Value path, Value size);
    int truncate(Env *env, Value size) const; // instance method

    static StringObject *path(Env *env, Value path); // path class method

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<FileObject {h} fileno={}>", this, fileno());
    }

    IoObject *as_io() { return static_cast<IoObject *>(this); }

private:
    FileObject()
        : FileObject { GlobalEnv::the()->Object()->const_fetch("File"_s).as_class() } { }

    FileObject(ClassObject *klass)
        : IoObject { Object::Type::File, klass } { }
};

}
