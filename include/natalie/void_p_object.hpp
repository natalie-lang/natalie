#pragma once

#include <assert.h>
#include <functional>

#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"

namespace Natalie {

class VoidPObject : public Object {
public:
    static VoidPObject *create(void *ptr) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new VoidPObject { ptr };
    }

    static VoidPObject *create(void *ptr, std::function<void(VoidPObject *)> cleanup_fn) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new VoidPObject { ptr, cleanup_fn };
    }

    static VoidPObject *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new VoidPObject { klass };
    }

    using CleanupFnPtr = std::function<void(VoidPObject *)>;

    ~VoidPObject() {
        // FIXME: Allocating an object here can cause the GC to deadlock,
        // since an allocation can trigger a second nested GC, which cannot
        // work. We may need to disable the GC inside the destructor here,
        // or teach the GC to recognize and ignore a nested collection.
        if (m_cleanup_fn)
            m_cleanup_fn.value()(this);
    }

    void *void_ptr() { return m_void_ptr; }
    void set_void_ptr(void *ptr) { m_void_ptr = ptr; }

    Optional<CleanupFnPtr> cleanup_fn() { return m_cleanup_fn; }

    // Traces Ruby values that the native pointer refers to.
    using VisitFnPtr = std::function<void(const VoidPObject *, Visitor &)>;
    void set_visit_fn(VisitFnPtr visit_fn) { m_visit_fn = visit_fn; }

    void visit_children(Visitor &visitor) const {
        Object::visit_children(visitor);
        if (m_visit_fn)
            m_visit_fn.value()(this, visitor);
    }
    void set_cleanup_fn(CleanupFnPtr cleanup_fn) { m_cleanup_fn = cleanup_fn; }

private:
    VoidPObject(ClassObject *klass)
        : Object { Object::Type::VoidP, klass } { }

    VoidPObject(void *ptr)
        : Object { Object::Type::VoidP, GlobalEnv::the()->Object() }
        , m_void_ptr { ptr } { }

    VoidPObject(void *ptr, CleanupFnPtr cleanup_fn)
        : Object { Object::Type::VoidP, GlobalEnv::the()->Object() }
        , m_void_ptr { ptr }
        , m_cleanup_fn { cleanup_fn } { }

    void *m_void_ptr { nullptr };
    Optional<CleanupFnPtr> m_cleanup_fn;
    Optional<VisitFnPtr> m_visit_fn;
};

}
