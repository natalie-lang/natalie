#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <math.h>

namespace Natalie {

extern "C" Rust::Status nat_rust_new_float(double, std::exception_ptr *, uint64_t *) noexcept;
extern "C" double nat_rust_float_value(uint64_t) noexcept;

Value float_new(double number) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_new_float(number, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

double float_value(Value value) {
    assert(value.is_float());
    return nat_rust_float_value(nat_llvm_pack(value));
}

void build_float_constants(ClassObject *klass) {
    klass->const_set("DIG"_s, float_new(DBL_DIG));
    klass->const_set("EPSILON"_s, float_new(std::numeric_limits<double>::epsilon()));
    klass->const_set("INFINITY"_s, float_new(std::numeric_limits<double>::infinity()));
    klass->const_set("MANT_DIG"_s, float_new(DBL_MANT_DIG));
    klass->const_set("MAX"_s, float_new(DBL_MAX));
    klass->const_set("MAX_10_EXP"_s, float_new(DBL_MAX_10_EXP));
    klass->const_set("MAX_EXP"_s, float_new(DBL_MAX_EXP));
    klass->const_set("MIN"_s, float_new(DBL_MIN));
    klass->const_set("MIN_10_EXP"_s, float_new(DBL_MIN_10_EXP));
    klass->const_set("MIN_EXP"_s, float_new(DBL_MIN_EXP));
    klass->const_set("NAN"_s, float_new(std::numeric_limits<double>::quiet_NaN()));
    klass->const_set("RADIX"_s, float_new(std::numeric_limits<double>::radix));
}

extern "C" Rust::Status nat_rust_float_from_decimal_integer(uint64_t quotient, int precision, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto text = String::format("{}e-{}", nat_llvm_unpack(quotient).integer().to_string(), precision);
        return nat_llvm_pack(float_new(strtod(text.c_str(), nullptr)));
    },
        native_exception, payload);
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

Value float_to_s(double number) {
    return format_float(number, FloatFormat::Display);
}

extern "C" Rust::Status nat_rust_box_shifted_float_integer(int64_t significand, uint32_t shift, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(Integer(BigInt(significand) << shift));
    },
        native_exception, payload);
}

// Keep these tags in sync with float_object.rs.
extern "C" Rust::Status nat_rust_float_operand_type_error(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto operand = nat_llvm_unpack(value);
        operand.assert_type(env, Object::Type::Float, "Float");
        return nat_llvm_pack(operand);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_float_argument_pi(std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(fetch_nested_const({ "Math"_s, "PI"_s }));
    },
        native_exception, payload);
}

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

}
