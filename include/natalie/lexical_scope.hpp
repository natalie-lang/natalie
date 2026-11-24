#pragma once

#include "natalie/gc.hpp"
#include <cstddef>

namespace Natalie {

class LexicalScope;
extern "C" const void *nat_rust_lexical_scope_data(const LexicalScope *) noexcept;

class LexicalScope : public Cell {
public:
    LexicalScope(LexicalScope *parent, ModuleObject *module);
    ~LexicalScope() override;

    LexicalScope(const LexicalScope &);
    LexicalScope &operator=(const LexicalScope &);

    LexicalScope *parent() const;
    ModuleObject *module() const;

    virtual void visit_children(Visitor &visitor) const override final;

private:
    friend const void *nat_rust_lexical_scope_data(const LexicalScope *) noexcept;

    // Capacity and alignment are checked by LexicalScopeData in Rust.
    alignas(void *) std::byte m_data[2 * sizeof(void *)];
};
}
