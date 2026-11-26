#pragma once
#include "natalie/forward.hpp"
#include "natalie/value.hpp"
#include <cstddef>

namespace Natalie {
class Constant;
extern "C" void *nat_rust_constant_data(Constant *) noexcept;

class Constant : public Cell {
public:
    Constant(SymbolObject *, Value);
    Constant(SymbolObject *, MethodFnPtr, StringObject *);
    Constant(SymbolObject *, Block *, StringObject *);
    ~Constant();

    Constant(const Constant &) = delete;
    Constant &operator=(const Constant &) = delete;

    SymbolObject *name() const;
    Optional<Value> value() const;

    bool is_deprecated() const;

    void visit_children(Visitor &visitor) const;

    TM::String dbg_inspect(int indent = 0) const;

private:
    friend void *nat_rust_constant_data(Constant *) noexcept;
    // Capacity and alignment are checked by ConstantData in src/constant.rs.
    alignas(8) std::byte m_data[64];
};
}
