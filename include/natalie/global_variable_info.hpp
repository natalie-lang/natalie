#pragma once

#include <cstddef>

#include "natalie/forward.hpp"
#include "natalie/gc.hpp"
#include "natalie/value.hpp"
#include "tm/optional.hpp"

namespace Natalie {
class GlobalVariableInfo;
extern "C" void *nat_rust_global_data(GlobalVariableInfo *) noexcept;

class GlobalVariableInfo : public Cell {
public:
    using read_hook_t = Optional<Value> (*)(Env *, GlobalVariableInfo &);
    using write_hook_t = Value (*)(Env *, Value, GlobalVariableInfo &);

    GlobalVariableInfo(SymbolObject *name, Optional<Value> value, bool readonly);
    GlobalVariableInfo(const GlobalVariableInfo &) = delete;
    GlobalVariableInfo &operator=(const GlobalVariableInfo &) = delete;

    void cache_value(Value);
    bool is_readonly() const;
    const String &name() const;

    void set_read_hook(read_hook_t);
    void set_write_hook(write_hook_t);

    virtual void visit_children(Visitor &visitor) const override final;

    virtual TM::String dbg_inspect(int indent = 0) const override;

private:
    friend void *nat_rust_global_data(GlobalVariableInfo *) noexcept;
    // Capacity and alignment are checked by GlobalVariableData in Rust.
    alignas(8) std::byte m_data[48];
};

}
