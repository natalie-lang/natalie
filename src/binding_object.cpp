#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <natalie.hpp>
#include <natalie/binding_object.hpp>

namespace Natalie {

extern "C" const char *nat_rust_binding_location(BindingObject *binding, size_t *line) noexcept {
    auto *env = binding->env();
    *line = env->line();
    return env->file();
}

extern "C" Rust::Status nat_rust_binding_create(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(new BindingObject { env }); }, native_exception, payload);
}

}
