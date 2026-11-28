#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Env *nat_rust_method_env(const void *) noexcept;
extern "C" ModuleObject *nat_rust_method_owner(const void *) noexcept;
extern "C" LexicalScope *nat_rust_method_scope(const void *) noexcept;
extern "C" Method *nat_rust_method_original(const void *) noexcept;

extern "C" void nat_rust_set_method_alias(void *) noexcept;
extern "C" bool nat_rust_method_references_alias(const void *) noexcept;

extern "C" const Method *nat_rust_root_method(const Method *) noexcept;

extern "C" Rust::Status nat_rust_call_native_method_fn(MethodFnPtr fn, Env *env, uint64_t self, Args *args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(fn(env, nat_llvm_unpack(self), std::move(*args), block)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_call_method(Env *, const Method *, uint64_t self, Args *, Block *, Rust::CheckedExit *, std::exception_ptr *, uint64_t *) noexcept;

}
