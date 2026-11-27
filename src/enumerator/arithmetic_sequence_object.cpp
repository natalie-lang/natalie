#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_arithmetic_sequence_yield_all(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

static Value yield_all(Env *env, Value self, Args &&args, Block *) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_arithmetic_sequence_yield_all(env, nat_llvm_pack(self), nat_llvm_pack(args.at(0)), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Runs Enumerator#initialize with a block that feeds the yielder every
// element of the sequence.
extern "C" Rust::Status nat_rust_arithmetic_sequence_initialize(Env *env, uint64_t sequence_bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto sequence = nat_llvm_unpack(sequence_bits);
        auto Enumerator = GlobalEnv::the()->Object()->const_fetch("Enumerator"_s).as_module();
        auto method_info = Enumerator->find_method(env, "initialize"_s);
        method_info.method()->call(env, sequence, {}, Block::create(*env, sequence, yield_all, 1));
        return sequence_bits;
    },
        native_exception, payload);
}

}
