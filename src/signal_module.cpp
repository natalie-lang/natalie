#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_signal_list(Env *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_signal_name(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value SignalModule::list(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_signal_list(env, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value SignalModule::signame(Env *env, Value signal) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_signal_name(env, nat_llvm_pack(signal), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
