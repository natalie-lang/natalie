#include "natalie.hpp"

namespace Natalie::Thread {

void MutexObject::record_owner() {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    m_state.thread = ThreadObject::current();
    m_state.thread->add_mutex(this);
    m_state.fiber = FiberObject::current();
}

void MutexObject::release() {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    pthread_mutex_unlock(&m_mutex);
    if (m_state.thread)
        m_state.thread->remove_mutex(this);
    m_state.thread = nullptr;
    m_state.fiber = nullptr;
}

void MutexObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    visitor.visit(m_state.thread);
    visitor.visit(m_state.fiber);
}

}

namespace Natalie {

extern "C" MutexState *nat_rust_mutex_state(Thread::MutexObject *mutex) noexcept {
    return mutex->state();
}

extern "C" void nat_rust_mutex_record_owner(Thread::MutexObject *mutex) noexcept {
    mutex->record_owner();
}

extern "C" void nat_rust_mutex_release(Thread::MutexObject *mutex) noexcept {
    mutex->release();
}

extern "C" FiberObject *nat_rust_fiber_current() noexcept {
    return FiberObject::current();
}

}
