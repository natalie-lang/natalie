#pragma once

#include "natalie/gc/cell.hpp"

namespace Natalie {

// Pushes each visited cell onto the collector's mark worklist (src/gc.rs).
class MarkingVisitor : public Cell::Visitor {
public:
    MarkingVisitor() = default;
    NAT_MAKE_NONCOPYABLE(MarkingVisitor);

    virtual void visit(Value val) override final;
    virtual void visit(const Cell *) override final;

    void *m_worklist { nullptr };
};

}
