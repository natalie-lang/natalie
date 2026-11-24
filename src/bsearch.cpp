#include "natalie/bsearch.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_bsearch_check(Env *, std::exception_ptr *, uint64_t, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_bsearch_integer(Env *, Block *, std::exception_ptr *, int64_t, int64_t, bool, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_bsearch_float(Env *, Block *, std::exception_ptr *, double, double, bool, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_bsearch_numeric_sign(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&]() -> int64_t {
        auto result = nat_llvm_unpack(value);
        if (!result.is_a(env, GlobalEnv::the()->Object()->const_fetch("Numeric"_s)))
            env->raise("TypeError", "wrong argument type {} (must be numeric, true, false or nil)", result.klass()->inspect_module());

        auto zero = Value::integer(0);
        auto comparison = result.send(env, "<=>"_s, { zero });
        if (comparison.is_nil())
            env->raise("ArgumentError", "comparison of {} with 0 failed", result.klass()->inspect_module());
        if (comparison.is_integer()) {
            auto integer = comparison.integer();
            if (integer.is_zero())
                return 0;
            return integer.is_negative() ? -1 : 1;
        }
        if (comparison.send(env, ">"_s, { zero }).is_truthy())
            return 1;
        if (comparison.send(env, "<"_s, { zero }).is_truthy())
            return -1;
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_bsearch_box_integer(int64_t integer, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(Value::integer(integer)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_bsearch_box_float(double number, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(FloatObject::create(number)); }, native_exception, payload);
}

BSearchCheckResult binary_search_check(Env *env, Value result) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_bsearch_check(env, &native_exception, nat_llvm_pack(result), &payload);
    return static_cast<BSearchCheckResult>(Rust::unwrap(status, payload, native_exception));
}

Value binary_search_integer(Env *env, nat_int_t left, nat_int_t right, Block *block, bool exclude_end) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_bsearch_integer(env, block, &native_exception, left, right, exclude_end, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value binary_search_float(Env *env, double left, double right, Block *block, bool exclude_end) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_bsearch_float(env, block, &native_exception, left, right, exclude_end, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
