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

    static void build_constants(Env *env, ModuleObject *);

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
