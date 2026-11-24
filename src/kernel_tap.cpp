#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_kernel_tap(Env *, Block *, std::exception_ptr *, uint64_t receiver, uint64_t *payload) noexcept;

Value KernelModule::tap(Env *env, Value self, Block *block) {
    if (!block)
        env->raise("LocalJumpError", "no block given (yield)");

    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_kernel_tap(env, block, &native_exception, nat_llvm_pack(self), &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
