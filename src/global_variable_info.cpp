#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

using Rust::ReadGlobalHook;
using Rust::Status;
using Rust::WriteGlobalHook;

extern "C" void nat_rust_init_global_data(void *, SymbolObject *, uint64_t, bool, bool) noexcept;
extern "C" bool nat_rust_global_is_readonly(const void *) noexcept;
extern "C" bool nat_rust_global_stored_value(const void *, uint64_t *) noexcept;
extern "C" void nat_rust_install_global_read_hook(void *, ReadGlobalHook) noexcept;
extern "C" void nat_rust_install_global_write_hook(void *, WriteGlobalHook) noexcept;

GlobalVariableInfo::GlobalVariableInfo(SymbolObject *name, Optional<Value> value, bool readonly)
    : Cell { CellKind::GlobalVariableInfo } {
    nat_rust_init_global_data(m_data, name, nat_llvm_pack(value.value_or(Value::nil())), value.has_value(), readonly);
}

bool GlobalVariableInfo::is_readonly() const {
    return nat_rust_global_is_readonly(m_data);
}

void GlobalVariableInfo::set_read_hook(ReadGlobalHook hook) {
    nat_rust_install_global_read_hook(m_data, hook);
}

void GlobalVariableInfo::set_write_hook(WriteGlobalHook hook) {
    nat_rust_install_global_write_hook(m_data, hook);
}

String GlobalVariableInfo::dbg_inspect(int) const {
    uint64_t value = 0;
    auto present = nat_rust_global_stored_value(m_data, &value);
    return String::format("<GlobalVariableInfo {h} value={}>", this, present ? nat_llvm_unpack(value).dbg_inspect() : "none");
}

}
