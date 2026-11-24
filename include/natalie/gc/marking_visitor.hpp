#pragma once

#include "natalie/gc/cell.hpp"

namespace Natalie {

class MarkingVisitor : public Cell::Visitor {
public:
    MarkingVisitor() = default;
    ~MarkingVisitor();
    NAT_MAKE_NONCOPYABLE(MarkingVisitor);

    virtual void visit(Value val) override final;
    virtual void visit(const Cell *) override final;

private:
    friend class Heap;

    // Keep this C ABI layout in sync with MarkStack in src/gc.rs.
    struct {
        const Cell **cells { nullptr };
        size_t length { 0 };
        size_t capacity { 0 };
    } m_stack;
};

}
