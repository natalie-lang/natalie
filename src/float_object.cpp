#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <math.h>

namespace Natalie {

Value f_to_i_or_bigint(double value) {
    assert(value == ::round(value));
    return Integer(value);
}

#define ROUNDING_OPERATION(name, libm_name)                              \
    Value FloatObject::name(Env *env, Optional<Value> precision_arg) {   \
        nat_int_t precision = 0;                                         \
        if (precision_arg) {                                             \
            auto precision_value = precision_arg.value();                \
            if (precision_value.is_float()) {                            \
                precision_value = precision_value.as_float()->to_i(env); \
            }                                                            \
            precision_value.assert_integer(env);                         \
            precision = precision_value.integer().to_nat_int_t();        \
        }                                                                \
        if (precision <= 0 && (is_nan() || is_infinity()))               \
            env->raise("FloatDomainError", inspected(env));              \
                                                                         \
        if (is_infinity())                                               \
            return FloatObject::create(m_double);                        \
                                                                         \
        FloatObject *result;                                             \
        if (precision == 0)                                              \
            return f_to_i_or_bigint(::libm_name(m_double));              \
                                                                         \
        double f = ::pow(10, precision);                                 \
        double rounded = ::libm_name(m_double * f) / f;                  \
        if (isinf(f) || isinf(rounded)) {                                \
            return FloatObject::create(m_double);                        \
        }                                                                \
        if (precision < 0)                                               \
            return f_to_i_or_bigint(rounded);                            \
                                                                         \
        /* precision > 0 */                                              \
        return FloatObject::create(rounded);                             \
    }

ROUNDING_OPERATION(floor, floor)
ROUNDING_OPERATION(round, round)
ROUNDING_OPERATION(ceil, ceil)
ROUNDING_OPERATION(truncate, trunc)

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

extern "C" Rust::Status nat_rust_box_float_rational(uint64_t numerator, uint64_t denominator, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(RationalObject::create(nat_llvm_unpack(numerator), nat_llvm_unpack(denominator)));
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

extern "C" Rust::Status nat_rust_coerce_float_operands(Env *env, uint64_t *left, uint64_t *right, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto [first, second] = Natalie::coerce(env, nat_llvm_unpack(*right), nat_llvm_unpack(*left));
        *left = nat_llvm_pack(first);
        *right = nat_llvm_pack(second);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_send_float_operation(Env *env, uint64_t left, const char *method, uint64_t right, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(left).send(env, SymbolObject::intern(method), { nat_llvm_unpack(right) }));
    },
        native_exception, payload);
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

#define NAT_DEFINE_FLOAT_ARITHMETIC_METHOD(name, operation)                                                                                                  \
    Value FloatObject::name(Env *env, Value rhs) {                                                                                                           \
        return float_arithmetic(env, this, rhs, FloatOperation::operation);                                                                                  \
    }                                                                                                                                                        \
    Rust::Status FloatObject::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                    \
            args.ensure_argc_is(env, 1);                                                                                                                     \
            return nat_rust_float_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), FloatOperation::operation, native_exception, payload);        \
        },                                                                                                                                                   \
            native_exception, payload);                                                                                                                      \
    }

NAT_DEFINE_FLOAT_ARITHMETIC_METHOD(add, Add)
NAT_DEFINE_FLOAT_ARITHMETIC_METHOD(sub, Subtract)
NAT_DEFINE_FLOAT_ARITHMETIC_METHOD(mul, Multiply)
NAT_DEFINE_FLOAT_ARITHMETIC_METHOD(div, Divide)

#undef NAT_DEFINE_FLOAT_ARITHMETIC_METHOD

extern "C" Rust::Status nat_rust_float_modulo(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_float_bignum_as_double(uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        double number = nat_llvm_unpack(value).integer().to_double();
        uint64_t bits;
        static_assert(sizeof(bits) == sizeof(number));
        memcpy(&bits, &number, sizeof(bits));
        return bits;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_float_zero_division(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ZeroDivisionError", "divided by 0");
    },
        native_exception, payload);
}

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

static Rust::Status float_modulo_checked(Env *env, Value self, Args &&args, bool with_quotient, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_float_modulo(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), with_quotient, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status FloatObject::mod_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return float_modulo_checked(env, self, std::move(args), false, native_exception, payload);
}

Rust::Status FloatObject::divmod_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return float_modulo_checked(env, self, std::move(args), true, native_exception, payload);
}

extern "C" Rust::Status nat_rust_float_power(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_float_coerce(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_box_float_complex(uint64_t real, uint64_t imaginary, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(ComplexObject::create(nat_llvm_unpack(real), nat_llvm_unpack(imaginary)));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_float_coerce_conversion(Env *env, uint64_t argument, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(KernelModule::Float(env, nat_llvm_unpack(argument), true));
    },
        native_exception, payload);
}

Value FloatObject::pow(Env *env, Value rhs) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_float_power(env, nat_llvm_pack(this), nat_llvm_pack(rhs), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status FloatObject::pow_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_float_power(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status FloatObject::coerce_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_float_coerce(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), native_exception, payload);
    },
        native_exception, payload);
}

// Keep these tags in sync with float_object.rs.
enum class FloatUnary : uint8_t {
    Identity,
    Negate,
    Absolute,
    Argument,
    Next,
    Previous,
    Finite,
    Infinite,
    Nan,
    Negative,
    Positive,
    Zero,
    ToInteger,
    ToRational,
    Numerator,
    Denominator,
};

extern "C" Rust::Status nat_rust_float_unary(Env *, uint64_t, FloatUnary, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_float_argument_pi(std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(fetch_nested_const({ "Math"_s, "PI"_s }));
    },
        native_exception, payload);
}

#define NAT_DEFINE_FLOAT_UNARY_METHOD(name, operation)                                                                                                       \
    Rust::Status FloatObject::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                    \
            args.ensure_argc_is(env, 0);                                                                                                                     \
            return nat_rust_float_unary(env, nat_llvm_pack(self), FloatUnary::operation, native_exception, payload);                                         \
        },                                                                                                                                                   \
            native_exception, payload);                                                                                                                      \
    }

NAT_DEFINE_FLOAT_UNARY_METHOD(to_f, Identity)
NAT_DEFINE_FLOAT_UNARY_METHOD(uplus, Identity)
NAT_DEFINE_FLOAT_UNARY_METHOD(uminus, Negate)
NAT_DEFINE_FLOAT_UNARY_METHOD(abs, Absolute)
NAT_DEFINE_FLOAT_UNARY_METHOD(arg, Argument)
NAT_DEFINE_FLOAT_UNARY_METHOD(next_float, Next)
NAT_DEFINE_FLOAT_UNARY_METHOD(prev_float, Previous)
NAT_DEFINE_FLOAT_UNARY_METHOD(is_finite, Finite)
NAT_DEFINE_FLOAT_UNARY_METHOD(is_infinite, Infinite)
NAT_DEFINE_FLOAT_UNARY_METHOD(is_nan, Nan)
NAT_DEFINE_FLOAT_UNARY_METHOD(is_negative, Negative)
NAT_DEFINE_FLOAT_UNARY_METHOD(is_positive, Positive)
NAT_DEFINE_FLOAT_UNARY_METHOD(is_zero, Zero)
NAT_DEFINE_FLOAT_UNARY_METHOD(to_i, ToInteger)
NAT_DEFINE_FLOAT_UNARY_METHOD(to_r, ToRational)
NAT_DEFINE_FLOAT_UNARY_METHOD(numerator, Numerator)
NAT_DEFINE_FLOAT_UNARY_METHOD(denominator, Denominator)

#undef NAT_DEFINE_FLOAT_UNARY_METHOD

// Keep these tags in sync with float_object.rs.
enum class FloatComparison : uint8_t {
    Equal,
    Eql,
    Order,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
};

extern "C" Rust::Status nat_rust_compare_float(Env *, uint64_t, uint64_t, FloatComparison, std::exception_ptr *, uint64_t *) noexcept;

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

static Value compare_float(Env *env, Value left, Value right, FloatComparison comparison) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_compare_float(env, nat_llvm_pack(left), nat_llvm_pack(right), comparison, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool FloatObject::eq(Env *env, Value other) {
    return compare_float(env, this, other, FloatComparison::Equal).is_truthy();
}

Value FloatObject::cmp(Env *env, Value other) {
    return compare_float(env, this, other, FloatComparison::Order);
}

#define NAT_DEFINE_FLOAT_COMPARISON_METHOD(name, comparison)                                                                                                 \
    Rust::Status FloatObject::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                    \
            args.ensure_argc_is(env, 1);                                                                                                                     \
            return nat_rust_compare_float(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), FloatComparison::comparison, native_exception, payload);         \
        },                                                                                                                                                   \
            native_exception, payload);                                                                                                                      \
    }

NAT_DEFINE_FLOAT_COMPARISON_METHOD(eq, Equal)
NAT_DEFINE_FLOAT_COMPARISON_METHOD(eql, Eql)
NAT_DEFINE_FLOAT_COMPARISON_METHOD(cmp, Order)
NAT_DEFINE_FLOAT_COMPARISON_METHOD(lt, Less)
NAT_DEFINE_FLOAT_COMPARISON_METHOD(lte, LessOrEqual)
NAT_DEFINE_FLOAT_COMPARISON_METHOD(gt, Greater)
NAT_DEFINE_FLOAT_COMPARISON_METHOD(gte, GreaterOrEqual)

#undef NAT_DEFINE_FLOAT_COMPARISON_METHOD

}
