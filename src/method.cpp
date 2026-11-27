#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Env *nat_rust_method_env(const void *) noexcept;
extern "C" ModuleObject *nat_rust_method_owner(const void *) noexcept;
extern "C" LexicalScope *nat_rust_method_scope(const void *) noexcept;
extern "C" Method *nat_rust_method_original(const void *) noexcept;

Env *Method::env() const {
    return nat_rust_method_env(data()->references);
}

ModuleObject *Method::owner() const {
    return nat_rust_method_owner(data()->references);
}

LexicalScope *Method::lexical_scope() const {
    return nat_rust_method_scope(data()->references);
}

Method *Method::original_method() const {
    return nat_rust_method_original(data()->references);
}

extern "C" void nat_rust_set_method_alias(void *) noexcept;
extern "C" bool nat_rust_method_references_alias(const void *) noexcept;

void Method::mark_alias() {
    nat_rust_set_method_alias(data()->references);
}

bool Method::is_alias() const {
    return nat_rust_method_references_alias(data()->references);
}

extern "C" const Method *nat_rust_root_method(const Method *) noexcept;

String Method::original_name() const {
    return nat_rust_root_method(this)->name();
}

extern "C" Rust::Status nat_rust_call_native_method_fn(MethodFnPtr fn, Env *env, uint64_t self, Args *args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(fn(env, nat_llvm_unpack(self), std::move(*args), block)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_call_method(Env *, const Method *, uint64_t self, Args *, Block *, Rust::CheckedExit *, std::exception_ptr *, uint64_t *) noexcept;

Value Method::call(Env *env, Value self, Args &&args, Block *block, Rust::CheckedExit *exit) const {
    assert(data()->fn || data()->checked_fn);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_call_method(env, this, nat_llvm_pack(self), &args, block, exit, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
