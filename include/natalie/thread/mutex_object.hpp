#pragma once

#include <pthread.h>

#include "natalie/fiber_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"
#include "natalie/thread_object.hpp"

namespace Natalie {

// Keep in sync with MutexState in src/thread_object.rs.
struct MutexState {
    pthread_mutex_t *lock { nullptr };
    ThreadObject *thread { nullptr };
    FiberObject *fiber { nullptr };
};

class Thread::MutexObject : public Object {
    friend struct Natalie::ObjectLayout;

public:
    MutexObject()
        : Object { Object::Type::ThreadMutex, GlobalEnv::the()->Object()->const_fetch("Thread"_s).as_class()->const_fetch("Mutex"_s).as_class() } { }

    MutexObject(ClassObject *klass)
        : Object { Object::Type::ThreadMutex, klass } { }

    MutexState *state() { return &m_state; }

    void record_owner();
    void release();
    void unlock_without_checks() { pthread_mutex_unlock(&m_mutex); }

    void visit_children(Visitor &) const;

private:
    pthread_mutex_t m_mutex = PTHREAD_MUTEX_INITIALIZER;
    MutexState m_state { &m_mutex, nullptr, nullptr };
};

}
