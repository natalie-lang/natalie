#pragma once

#include "natalie/gc.hpp"
#include <cstddef>

namespace Natalie {

class LexicalScope;

class LexicalScope : public Cell {
    friend struct ObjectLayout;

public:
    LexicalScope(LexicalScope *parent, ModuleObject *module);
    ~LexicalScope();

    LexicalScope(const LexicalScope &);
    LexicalScope &operator=(const LexicalScope &);

    LexicalScope *parent() const;
    ModuleObject *module() const;

    void visit_children(Visitor &visitor) const;

private:
    // Capacity and alignment are checked by LexicalScopeData in Rust.
    alignas(void *) std::byte m_data[2 * sizeof(void *)];
};
}
