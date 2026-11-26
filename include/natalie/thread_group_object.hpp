#pragma once

#include <mutex>

#include "natalie/array_object.hpp"
#include "natalie/class_object.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"
#include "natalie/thread_object.hpp"

namespace Natalie {

class ThreadGroupObject : public Object {
    friend struct ObjectLayout;

public:
    ThreadGroupObject()
        : Object { Object::Type::ThreadGroup, GlobalEnv::the()->Object()->const_fetch("ThreadGroup"_s).as_class() } { }

    ThreadGroupObject(ClassObject *klass)
        : Object { Object::Type::ThreadGroup, klass } { }

    ThreadGroupObject(ClassObject *klass, Block *block)
        : Object { Object::Type::ThreadGroup, klass } { }

    Value add(Env *, Value);

    static void initialize_default();
    static ThreadGroupObject *get_default() { return m_default; }

    void visit_children(Visitor &) const;

    // Shared with ThreadGroupState in src/thread_group_object.rs.
    struct State {
        uint64_t threads;
        bool enclosed;
    };

    State *state() { return &m_state; }

private:
    static inline ThreadGroupObject *m_default { nullptr };
    State m_state { NIL_VALUE, false };
};

}
