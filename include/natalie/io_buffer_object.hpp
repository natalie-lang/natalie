#pragma once

#include "natalie/forward.hpp"
#include "natalie/object.hpp"

namespace Natalie {

// Keep this layout in sync with BufferState in io_buffer_object.rs.
struct IoBufferState {
    void *base { nullptr };
    size_t size { 0 };
    uint32_t flags { 0 };
    Object *source { nullptr };
};

extern "C" void nat_rust_io_buffer_release(IoBufferState *) noexcept;

class IoBufferObject : public Object {
public:
    static IoBufferObject *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new IoBufferObject(klass);
    }

    virtual ~IoBufferObject() override { nat_rust_io_buffer_release(&m_state); }

    IoBufferState *state() { return &m_state; }

    virtual void visit_children(Visitor &visitor) const override {
        Object::visit_children(visitor);
        visitor.visit(m_state.source);
    }

private:
    IoBufferObject(ClassObject *klass)
        : Object { Object::Type::IoBuffer, klass } { }

    IoBufferState m_state;
};

}
