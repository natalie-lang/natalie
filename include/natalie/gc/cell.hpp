#pragma once

#include <assert.h>
#include <setjmp.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "natalie/forward.hpp"
#include "natalie/macros.hpp"
#include "tm/string.hpp"

namespace Natalie {

// The concrete class of a heap cell. Objects are all `Object`; their
// ObjectType picks the class.
enum class CellKind : uint8_t {
    Object,
    Backtrace,
    Block,
    Constant,
    Env,
    GlobalEnv,
    GlobalVariableInfo,
    HashKey,
    LexicalScope,
    LocalVariables,
    Method,
    ThrowCatchException,
};

// Cells aren't polymorphic: the collector finds each cell's destructor,
// children, and debug text through its kind (see cell_dispatch.cpp), so the
// layout has no vtable pointer.
class Cell {
    friend struct ObjectLayout;

public:
    explicit Cell(CellKind kind)
        : m_kind { kind } { }

    ~Cell() { }

    void *operator new(size_t size);
    void *operator new(size_t size, void *cell) { return cell; }
    void operator delete(void *ptr);

    // Marks cells reachable during a collection. Its layout matches
    // `Visitor` in src/gc.rs: Rust receives a pointer to it.
    class Visitor {
    public:
        explicit Visitor(void *worklist)
            : m_worklist { worklist } { }
        NAT_MAKE_NONCOPYABLE(Visitor);

        void visit(Value);
        void visit(const Cell *);

    private:
        void *m_worklist;
    };

    CellKind cell_kind() const { return m_kind; }

    void visit_children(Visitor &) const {
    }

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<Cell {h} size={}>", this, sizeof(*this));
    }

    bool is_collectible() {
        return true;
    }

    bool is_large() {
        return false;
    }

private:
    CellKind m_kind;
    // The collector's mark for a cell outside the heap (STACK_MARK_OFFSET in
    // src/gc.rs).
    [[maybe_unused]] mutable bool m_stack_marked { false };
};

void cell_visit_children(const Cell *, Cell::Visitor &);
void cell_destroy(Cell *);
bool cell_is_collectible(Cell *);
bool cell_is_large(Cell *);
TM::String cell_dbg_inspect(const Cell *, int indent = 0);

}
