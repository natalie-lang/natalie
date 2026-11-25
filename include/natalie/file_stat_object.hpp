#pragma once

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"
#include <sys/stat.h>

// major/minor macro location
#ifdef __linux__
#include <sys/sysmacros.h>
#else
#include <sys/types.h>
#endif

#if defined(__APPLE__)
#define st_atim st_atimespec
#define st_ctim st_ctimespec
#define st_mtim st_mtimespec
#endif

namespace Natalie {

class FileStatObject : public Object {
public:
    static FileStatObject *create() {
        return new FileStatObject();
    }

    static FileStatObject *create(ClassObject *klass) {
        return new FileStatObject(klass);
    }

    static FileStatObject *create(struct stat status) {
        return new FileStatObject(status);
    }

    static FileStatObject *create(const FileStatObject &other) {
        return new FileStatObject(other);
    }

    Value initialize(Env *, Value);
    Value field(Env *, Value) const;
    struct stat *buffer() { return &fstatus; }

private:
    FileStatObject()
        : Object { Object::Type::FileStat,
            GlobalEnv::the()->Object()->const_fetch("File"_s).as_class()->const_fetch("Stat"_s).as_class() } { }

    FileStatObject(ClassObject *klass)
        : Object { Object::Type::FileStat, klass } { }

    FileStatObject(struct stat status)
        : Object { Object::Type::FileStat,
            GlobalEnv::the()->Object()->const_fetch("File"_s).as_class()->const_fetch("Stat"_s).as_class() } {
        fstatus = status;
    }

    FileStatObject(const FileStatObject &other)
        : Object { other }
        , fstatus { other.fstatus } { }

    struct stat fstatus;
};

}
