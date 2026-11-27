#include "natalie.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_lexical_scope(void *, LexicalScope *, ModuleObject *) noexcept;
extern "C" void nat_rust_copy_lexical_scope(void *, const void *) noexcept;
extern "C" LexicalScope *nat_rust_lexical_scope_links(const void *, ModuleObject **) noexcept;

LexicalScope::LexicalScope(LexicalScope *parent, ModuleObject *module)
    : Cell { CellKind::LexicalScope } {
    nat_rust_init_lexical_scope(m_data, parent, module);
}

LexicalScope::LexicalScope(const LexicalScope &other)
    : Cell { other } {
    nat_rust_copy_lexical_scope(m_data, other.m_data);
}

LexicalScope &LexicalScope::operator=(const LexicalScope &other) {
    Cell::operator=(other);
    nat_rust_copy_lexical_scope(m_data, other.m_data);
    return *this;
}

LexicalScope *LexicalScope::parent() const {
    ModuleObject *module;
    return nat_rust_lexical_scope_links(m_data, &module);
}

ModuleObject *LexicalScope::module() const {
    ModuleObject *module;
    nat_rust_lexical_scope_links(m_data, &module);
    return module;
}

}
