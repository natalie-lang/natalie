#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Cell *nat_rust_constant_name(const void *) noexcept;
extern "C" bool nat_rust_constant_value(const void *, uint64_t *) noexcept;
extern "C" bool nat_rust_constant_is_deprecated(const void *) noexcept;

SymbolObject *Constant::name() const {
    return static_cast<SymbolObject *>(nat_rust_constant_name(m_data));
}

Optional<Value> Constant::value() const {
    uint64_t bits = NIL_VALUE;
    if (!nat_rust_constant_value(m_data, &bits))
        return {};
    return nat_llvm_unpack(bits);
}

TM::String Constant::dbg_inspect(int) const {
    auto symbol = name();
    return TM::String::format("<Constant {h} name={}>", this, symbol ? symbol->string() : "null");
}

}
