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
    ~Constant() override;

    Constant(const Constant &) = delete;
    Constant &operator=(const Constant &) = delete;

    SymbolObject *name() const;
    Optional<Value> value() const;

    bool is_private() const;

    bool is_deprecated() const;

    MethodFnPtr autoload_fn() const { return m_autoload_fn; }
    void set_autoload_fn(MethodFnPtr fn) { m_autoload_fn = fn; }

    bool needs_load() const;
    StringObject *autoload_path() const;
    void autoload(Env *, Value, ModuleObject *);
    Rust::Status autoload_checked(Env *, Value, ModuleObject *, std::exception_ptr *, uint64_t *) noexcept;

    virtual void visit_children(Visitor &visitor) const override;

    virtual TM::String dbg_inspect(int indent = 0) const override;

private:
    friend void *nat_rust_constant_data(Constant *) noexcept;
    // Capacity and alignment are checked by ConstantData in src/constant.rs.
    alignas(8) std::byte m_data[40];
    MethodFnPtr m_autoload_fn { nullptr };
};
}
