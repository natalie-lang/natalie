#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_range_to_a(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

static Value range_size(Env *env, Value self, Args &&, Block *) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_range_to_a(env, nat_llvm_pack(self.range_begin()), nat_llvm_pack(self.range_end()), self.range_exclude_end(), &native_exception, &payload);
    return Value::integer(nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_array()->size());
}

extern "C" Rust::Status nat_rust_range_each_enumerator(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto self = nat_llvm_unpack(receiver);
        auto *size_block = Block::create(*env, self, range_size, 0);
        return nat_llvm_pack(self.send(env, "enum_for"_s, { "each"_s }, size_block));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_bsearch_enumerator(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(receiver).send(env, "enum_for"_s, { "bsearch"_s }));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_new_arithmetic_sequence(Env *, uint64_t, uint64_t, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_range_make_sequence(Env *env, uint64_t begin, uint64_t end, uint64_t step, bool exclusive, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto method = StringObject::create(env->current_method()->name());
        uint64_t sequence = 0;
        auto status = nat_rust_new_arithmetic_sequence(env, nat_llvm_pack(method), begin, end, step, exclusive, native_exception, &sequence);
        return Rust::unwrap(status, sequence, *native_exception);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_step_enumerator(Env *env, uint64_t receiver, uint64_t step, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto method = SymbolObject::intern(env->current_method()->name());
        return nat_llvm_pack(nat_llvm_unpack(receiver).send(env, "enum_for"_s, { method, nat_llvm_unpack(step) }));
    },
        native_exception, payload);
}

}
