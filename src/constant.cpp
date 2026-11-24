#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_constant(void *, Cell *, uint64_t) noexcept;
extern "C" void nat_rust_init_autoload(void *, Cell *, Cell *, Cell *, uintptr_t) noexcept;
extern "C" void nat_rust_drop_constant(void *) noexcept;
extern "C" Cell *nat_rust_constant_name(const void *) noexcept;
extern "C" bool nat_rust_constant_value(const void *, uint64_t *) noexcept;
extern "C" bool nat_rust_constant_is_private(const void *) noexcept;
extern "C" bool nat_rust_constant_is_deprecated(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_constant(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

Constant::Constant(SymbolObject *name, Value value) {
    nat_rust_init_constant(m_data, name, nat_llvm_pack(value));
}

Constant::Constant(SymbolObject *name, MethodFnPtr fn, StringObject *path) {
    nat_rust_init_autoload(m_data, name, nullptr, path, reinterpret_cast<uintptr_t>(fn));
}

Constant::Constant(SymbolObject *name, Block *block, StringObject *path) {
    nat_rust_init_autoload(m_data, name, block, path, 0);
}

Constant::~Constant() {
    nat_rust_drop_constant(m_data);
}

SymbolObject *Constant::name() const {
    return static_cast<SymbolObject *>(nat_rust_constant_name(m_data));
}

Optional<Value> Constant::value() const {
    uint64_t bits = NIL_VALUE;
    if (!nat_rust_constant_value(m_data, &bits))
        return {};
    return nat_llvm_unpack(bits);
}

bool Constant::is_private() const {
    return nat_rust_constant_is_private(m_data);
}

extern "C" void *nat_rust_constant_data(Constant *constant) noexcept {
    return constant->m_data;
}

bool Constant::is_deprecated() const {
    return nat_rust_constant_is_deprecated(m_data);
}

extern "C" bool nat_rust_update_autoload_registration(Rust::Constants **, SymbolObject *, Constant *, bool restore) noexcept;

extern "C" Rust::Status nat_rust_update_autoload_table(ModuleObject *owner, SymbolObject *name, Constant *constant, bool restore, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return nat_rust_update_autoload_registration(&owner->constants_table(), name, constant, restore) ? 1 : 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_run_autoload_block(Env *env, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        return block->run_checked(env, {}, nullptr, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_call_native_autoload(Env *env, uint64_t self, uintptr_t function, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto fn = reinterpret_cast<MethodFnPtr>(function);
        fn(env, nat_llvm_unpack(self), {}, nullptr);
        return NIL_VALUE;
    },
        native_exception, payload);
}

void Constant::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_trace_constant(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

TM::String Constant::dbg_inspect(int) const {
    auto symbol = name();
    return TM::String::format("<Constant {h} name={}>", this, symbol ? symbol->string() : "null");
}

}
