#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rounding_mode.hpp"
#include "natalie/rust_runtime.hpp"

#include <math.h>

namespace Natalie {

extern "C" Rust::Status nat_rust_float_rounding(Env *, uint64_t, int, Rust::DecimalRounding, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_float_from_decimal_integer(uint64_t quotient, int precision, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto text = String::format("{}e-{}", nat_llvm_unpack(quotient).integer().to_string(), precision);
        return nat_llvm_pack(FloatObject::create(strtod(text.c_str(), nullptr)));
    },
        native_exception, payload);
}

Value FloatObject::floor(Env *env, Optional<Value> argument) {
    auto precision = rounding_precision(env, argument);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_float_rounding(env, nat_llvm_pack(this), precision, Rust::DecimalRounding::Floor, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Keep these tags in sync with float_object.rs.
enum class FloatFormat : uint8_t {
    Display,
    Marshal,
};

extern "C" Rust::Status nat_rust_format_float(double, FloatFormat, std::exception_ptr *, uint64_t *) noexcept;

static Value format_float(double value, FloatFormat format) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_format_float(value, format, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value FloatObject::to_s() const {
    return format_float(m_double, FloatFormat::Display);
}

Value FloatObject::to_marshal_string() const {
    return format_float(m_double, FloatFormat::Marshal);
}

extern "C" Rust::Status nat_rust_float_to_integer(Env *, double, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_float_domain_error(Env *env, const char *text, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("FloatDomainError", "{}", text);
    },
        native_exception, payload);
}

Value FloatObject::to_i(Env *env) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_float_to_integer(env, m_double, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_float_to_rational(Env *, double, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_box_shifted_float_integer(int64_t significand, uint32_t shift, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(Integer(BigInt(significand) << shift));
    },
        native_exception, payload);
}

Value FloatObject::rational_from_double(Env *env, double number) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_float_to_rational(env, number, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value FloatObject::to_r(Env *env) const {
    return rational_from_double(env, m_double);
}

// Keep these tags in sync with float_object.rs.
enum class FloatOperation : uint8_t {
    Add,
    Subtract,
    Multiply,
    Divide,
};

extern "C" Rust::Status nat_rust_float_arithmetic(Env *, uint64_t, uint64_t, FloatOperation, std::exception_ptr *, uint64_t *) noexcept;

extern "C" bool nat_rust_read_float(uint64_t value, double *number) noexcept {
    auto operand = nat_llvm_unpack(value);
    if (!operand.is_float())
        return false;
    *number = operand.as_float()->to_double();
    return true;
}

extern "C" bool nat_rust_value_is_complex(uint64_t value) noexcept {
    return nat_llvm_unpack(value).is_complex();
}

extern "C" Rust::Status nat_rust_float_operand_type_error(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto operand = nat_llvm_unpack(value);
        operand.assert_type(env, Object::Type::Float, "Float");
        return nat_llvm_pack(operand);
    },
        native_exception, payload);
}

static Value float_arithmetic(Env *env, Value left, Value right, FloatOperation operation) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_float_arithmetic(env, nat_llvm_pack(left), nat_llvm_pack(right), operation, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value FloatObject::add(Env *env, Value rhs) {
    return float_arithmetic(env, this, rhs, FloatOperation::Add);
}

Value FloatObject::sub(Env *env, Value rhs) {
    return float_arithmetic(env, this, rhs, FloatOperation::Subtract);
}

Value FloatObject::mul(Env *env, Value rhs) {
    return float_arithmetic(env, this, rhs, FloatOperation::Multiply);
}

Value FloatObject::div(Env *env, Value rhs) {
    return float_arithmetic(env, this, rhs, FloatOperation::Divide);
}

extern "C" Rust::Status nat_rust_float_modulo(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_float_cannot_coerce(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto other = nat_llvm_unpack(value);
        if (other.is_nil() || other.is_true() || other.is_false() || other.is_symbol())
            env->raise("TypeError", "{} can't be coerced into Float", other.inspected(env));
        env->raise("TypeError", "{} can't be coerced into Float", other.klass()->inspect_module());
    },
        native_exception, payload);
}

Value FloatObject::mod(Env *env, Value rhs) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_float_modulo(env, nat_llvm_pack(this), nat_llvm_pack(rhs), false, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_float_power(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value FloatObject::pow(Env *env, Value rhs) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_float_power(env, nat_llvm_pack(this), nat_llvm_pack(rhs), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_float_argument_pi(std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(fetch_nested_const({ "Math"_s, "PI"_s }));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_compare_float(Env *, uint64_t, uint64_t, Rust::NumericComparison, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_compare_float_bignum(double number, uint64_t integer, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&]() -> int64_t {
        auto whole = std::trunc(number);
        BigInt integral { whole };
        auto other = nat_llvm_unpack(integer).integer().to_bigint();
        if (integral < other)
            return -1;
        if (integral > other)
            return 1;
        return (number > whole) - (number < whole);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_call_infinite_predicate(Env *env, uint64_t receiver, bool *found, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(receiver);
        auto name = "infinite?"_s;
        *found = value.respond_to(env, name);
        return nat_llvm_pack(*found ? value.send(env, name) : Value::nil());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_float_comparison_error(Env *env, uint64_t right, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ArgumentError", "comparison of Float with {} failed", nat_llvm_unpack(right).klass()->inspect_module());
    },
        native_exception, payload);
}

static Value compare_float(Env *env, Value left, Value right, Rust::NumericComparison comparison) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_compare_float(env, nat_llvm_pack(left), nat_llvm_pack(right), comparison, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool FloatObject::eq(Env *env, Value other) {
    return compare_float(env, this, other, Rust::NumericComparison::Equal).is_truthy();
}

Value FloatObject::cmp(Env *env, Value other) {
    return compare_float(env, this, other, Rust::NumericComparison::Order);
}

}
