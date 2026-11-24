#pragma once

#include <cstddef>

#include "natalie/forward.hpp"
#include "natalie/gc.hpp"
#include "natalie/value.hpp"
#include "tm/optional.hpp"

namespace Natalie {
class GlobalVariableInfo;
extern "C" void *nat_rust_global_data(GlobalVariableInfo *) noexcept;

namespace Rust {
    // Keep this in sync with ReadHook in src/global_variable_info/read_hooks.rs.
    enum class ReadGlobalHook : uint8_t {
        None,
        ProcessId,
        LastException,
        ExceptionBacktrace,
        LastMatch,
        PreMatch,
        PostMatch,
        LastCapture,
        WholeMatch,
    };

    // Keep this in sync with WriteHook in src/global_variable_info/write_hooks.rs.
    enum class WriteGlobalHook : uint8_t {
        None,
        StringOrNil,
        DeprecatedString,
        Deprecated,
        ToInteger,
        LastMatch,
        Stdout,
        Verbose,
        ExceptionBacktrace,
    };
}

class GlobalVariableInfo : public Cell {
public:
    GlobalVariableInfo(SymbolObject *name, Optional<Value> value, bool readonly);
    GlobalVariableInfo(const GlobalVariableInfo &) = delete;
    GlobalVariableInfo &operator=(const GlobalVariableInfo &) = delete;

    bool is_readonly() const;

    void set_read_hook(Rust::ReadGlobalHook);
    void set_write_hook(Rust::WriteGlobalHook);

    virtual void visit_children(Visitor &visitor) const override final;

    virtual TM::String dbg_inspect(int indent = 0) const override;

private:
    friend void *nat_rust_global_data(GlobalVariableInfo *) noexcept;
    // Capacity and alignment are checked by GlobalVariableData in Rust.
    alignas(8) std::byte m_data[32];
};

}
