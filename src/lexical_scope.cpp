#include "natalie.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_lexical_scope(void *, LexicalScope *, ModuleObject *) noexcept;
extern "C" void nat_rust_copy_lexical_scope(void *, const void *) noexcept;
extern "C" void nat_rust_drop_lexical_scope(void *) noexcept;
extern "C" LexicalScope *nat_rust_lexical_scope_links(const void *, ModuleObject **) noexcept;
extern "C" Rust::Status nat_rust_trace_lexical_scope(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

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

LexicalScope::~LexicalScope() {
    nat_rust_drop_lexical_scope(m_data);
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

extern "C" const void *nat_rust_lexical_scope_data(const LexicalScope *scope) noexcept {
    return scope->m_data;
}

void LexicalScope::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_lexical_scope(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}
}
