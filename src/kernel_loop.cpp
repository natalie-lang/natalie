#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_kernel_loop(Env *, Block *, std::exception_ptr *, uint64_t *payload) noexcept;

extern "C" Rust::Status nat_rust_is_stop_iteration(Env *env, uint64_t exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto stop_iteration = find_top_level_const(env, "StopIteration"_s);
        return Value(reinterpret_cast<ExceptionObject *>(exception)).is_a(env, stop_iteration);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_stop_iteration_result(Env *env, uint64_t exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        GlobalEnv::the()->set_rescued(true);
        return nat_llvm_pack(reinterpret_cast<ExceptionObject *>(exception)->send(env, "result"_s));
    },
        native_exception, payload);
}

Value KernelModule::loop(Env *env, Value self, Block *block) {
    if (!block) {
        auto infinity_fn = [](Env *env, Value, Args &&, Block *) -> Value {
            return FloatObject::positive_infinity(env);
        };
        auto size_block = Block::create(*env, self, infinity_fn, 0);
        return self.send(env, "enum_for"_s, { "loop"_s }, size_block);
    }

    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_kernel_loop(env, block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
