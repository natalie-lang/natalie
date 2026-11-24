#pragma once

#include "natalie/gc/cell.hpp"

namespace Natalie {

class MarkingVisitor : public Cell::Visitor {
public:
    MarkingVisitor() = default;
    NAT_MAKE_NONCOPYABLE(MarkingVisitor);

    virtual void visit(Value val) override final;
    virtual void visit(const Cell *) override final;

private:
    friend struct Collection;

    void *m_worklist { nullptr };
};

}
