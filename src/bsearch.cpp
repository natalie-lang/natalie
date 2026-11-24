#include "natalie/bsearch.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_bsearch_integer(Env *, Block *, std::exception_ptr *, uint64_t, uint64_t, bool, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_bsearch_float(Env *, Block *, std::exception_ptr *, double, double, bool, uint64_t *) noexcept;

static int64_t comparison_sign(Env *env, Value comparison, Value left, Value right) {
    if (comparison.is_nil()) {
        auto description = right.is_fixnum() ? right.integer().to_string() : right.klass()->inspect_module();
        env->raise("ArgumentError", "comparison of {} with {} failed", left.klass()->inspect_module(), description);
    }
    if (comparison.is_integer()) {
        auto integer = comparison.integer();
        if (integer.is_zero())
            return 0;
        return integer.is_negative() ? -1 : 1;
    }
    auto zero = Value::integer(0);
    if (comparison.send(env, ">"_s, { zero }).is_truthy())
        return 1;
    if (comparison.send(env, "<"_s, { zero }).is_truthy())
        return -1;
    return 0;
}

extern "C" Rust::Status nat_rust_bsearch_numeric_sign(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&]() -> int64_t {
        auto result = nat_llvm_unpack(value);
        if (!result.is_a(env, GlobalEnv::the()->Object()->const_fetch("Numeric"_s)))
            env->raise("TypeError", "wrong argument type {} (must be numeric, true, false or nil)", result.klass()->inspect_module());

        auto zero = Value::integer(0);
        auto comparison = result.send(env, "<=>"_s, { zero });
        return comparison_sign(env, comparison, result, zero);
    },
        native_exception, payload);
}

enum class IntegerOperation : uint8_t { Add,
    Subtract,
    Multiply,
    Divide,
    Compare };

extern "C" Rust::Status nat_rust_bsearch_integer_operation(Env *env, uint64_t left, uint64_t right, IntegerOperation operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto lhs = nat_llvm_unpack(left);
        auto rhs = nat_llvm_unpack(right);
        SymbolObject *method;
        switch (operation) {
        case IntegerOperation::Add:
            method = "+"_s;
            break;
        case IntegerOperation::Subtract:
            method = "-"_s;
            break;
        case IntegerOperation::Multiply:
            method = "*"_s;
            break;
        case IntegerOperation::Divide:
            method = "div"_s;
            break;
        case IntegerOperation::Compare:
            method = "<=>"_s;
            break;
        }
        auto result = lhs.send(env, method, { rhs });
        if (operation == IntegerOperation::Compare)
            result = Value::integer(comparison_sign(env, result, lhs, rhs));
        return nat_llvm_pack(result);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_bsearch_box_float(double number, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(FloatObject::create(number)); }, native_exception, payload);
}

Value binary_search_integer(Env *env, Value left, Value right, Block *block, bool exclude_end) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_bsearch_integer(env, block, &native_exception, nat_llvm_pack(left), nat_llvm_pack(right), exclude_end, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value binary_search_float(Env *env, double left, double right, Block *block, bool exclude_end) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_bsearch_float(env, block, &native_exception, left, right, exclude_end, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
