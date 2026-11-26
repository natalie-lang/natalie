#pragma once

#include <assert.h>
#include <dirent.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/types.h>

#include "natalie/forward.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/object.hpp"
#include "natalie/regexp_object.hpp"
#include "natalie/string_object.hpp"
#include "natalie/symbol_object.hpp"
#include "tm/defer.hpp"

namespace Natalie {

class DirObject : public Object {
    friend struct ObjectLayout;

public:
    static DirObject *create() {
        return new DirObject();
    }

    static DirObject *create(ClassObject *klass) {
        return new DirObject(klass);
    }

    static DirObject *create(const DirObject &other) {
        return new DirObject(other);
    }

    ~DirObject();

    void visit_children(Visitor &visitor) const {
        Object::visit_children(visitor);
        visitor.visit(m_path);
        visitor.visit(m_encoding);
    }

    DIR **handle_slot() { return &m_dir; }
    StringObject *path() const { return m_path; }
    EncodingObject *encoding() const { return m_encoding; }
    void set_state(StringObject *path, EncodingObject *encoding) {
        m_path = path;
        m_encoding = encoding;
    }

private:
    DirObject()
        : Object { Object::Type::Dir, GlobalEnv::the()->Object()->const_fetch("Dir"_s).as_class() } { }

    DirObject(ClassObject *klass)
        : Object { Object::Type::Dir, klass } { }

    DirObject(const DirObject &other)
        : Object { other }
        , m_path { other.m_path }
        , m_encoding { other.m_encoding } { }

    DIR *m_dir { nullptr };
    StringObject *m_path { nullptr };
    EncodingObject *m_encoding { nullptr };
};

}
