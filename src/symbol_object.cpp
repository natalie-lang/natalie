#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "tm/owned_ptr.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_intern_symbol(const char *, size_t, EncodingObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_all_symbols(std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_visit_symbols(Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

SymbolObject *SymbolObject::intern(const char *name, size_t length, EncodingObject *encoding) {
    assert(name);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_intern_symbol(name, length, encoding, &native_exception, &payload);
    return reinterpret_cast<SymbolObject *>(Rust::unwrap(status, payload, native_exception));
}

SymbolObject *SymbolObject::intern(const String &name, EncodingObject *encoding) {
    return intern(name.c_str(), name.size(), encoding);
}

void SymbolObject::visit_all_symbols(Visitor &visitor) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_visit_symbols(&visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" Rust::Status nat_rust_symbol_to_s(const SymbolObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_symbol_inspect(Env *, const SymbolObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_symbol_name(const SymbolObject *, StringObject **, std::exception_ptr *, uint64_t *) noexcept;
extern "C" uint64_t nat_rust_compare_symbols(const SymbolObject *, uint64_t) noexcept;
extern "C" bool nat_rust_symbol_is_empty(const SymbolObject *) noexcept;

StringObject *SymbolObject::to_s(Env *) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_symbol_to_s(this, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_string();
}

String SymbolObject::dbg_inspect(int indent) const {
    return String::format("<SymbolObject {h} name=\"{}\">", this, string());
}

}
