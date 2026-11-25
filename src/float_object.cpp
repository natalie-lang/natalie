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

Value FloatObject::is_infinite(Env *env) const {
    if (is_positive_infinity()) {
        return Value::integer(1);
    } else if (is_negative_infinity()) {
        return Value::integer(-1);
    } else {
        return Value::nil();
    }
}

bool FloatObject::eq(Env *env, Value other) {
    if (is_nan())
        return false;
    if (other.is_integer())
        return other.integer() == m_double;
    if (other.is_float()) {
        auto *f = other.as_float();
        return f->m_double == m_double;
    }
    return other.send(env, "=="_s, { this }).is_truthy();
}

bool FloatObject::eql(Value other) const {
    if (!other.is_float()) return false;
    auto *f = other.as_float();
    return f->m_double == m_double;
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

Value FloatObject::cmp(Env *env, Value rhs) {
    Value lhs = this;

    auto infinite_sym = "infinite?"_s;

    auto call_is_infinite = [&](Value value) -> Value {
        if (value.respond_to(env, infinite_sym))
            return value.send(env, infinite_sym);
        return Value::nil();
    };

    if (is_positive_infinity()) {
        if (call_is_infinite(rhs) == Value::integer(1))
            return Value::integer(0);
        else
            return Value::integer(1);
    } else if (is_negative_infinity()) {
        if (call_is_infinite(rhs) == Value::integer(-1))
            return Value::integer(0);
        else
            return Value::integer(-1);
    }

    if (!rhs.is_float()) {
        auto coerced = Natalie::coerce(env, rhs, lhs);
        lhs = coerced.first;
        rhs = coerced.second;
    }

    if (!lhs.is_float()) return lhs.send(env, "<=>"_s, { rhs });
    if (!rhs.is_float()) return Value::nil();

    if (lhs.as_float()->is_nan() || rhs.as_float()->is_nan()) {
        return Value::nil();
    }

    double lhs_d = lhs.as_float()->to_double();
    double rhs_d = rhs.as_float()->to_double();

    if (lhs_d < rhs_d) {
        return Value::integer(-1);
    } else if (lhs_d == rhs_d) {
        return Value::integer(0);
    } else {
        return Value::integer(1);
    }
}

Value FloatObject::coerce(Env *env, Value arg) {
    ArrayObject *ary = ArrayObject::create(2);
    if (arg.is_integer())
        ary->push(FloatObject::create(arg.integer().to_double()));
    else if (arg.is_float())
        ary->push(arg);
    else
        ary->push(KernelModule::Float(env, arg, true));
    ary->push(this);
    return ary;
}

Value FloatObject::denominator(Env *env) const {
    if (!is_finite()) {
        return Value::integer(1);
    }
    return to_r(env).as_rational()->denominator(env);
}

Value FloatObject::numerator(Env *env) const {
    if (!is_finite()) {
        return to_f();
    }
    return to_r(env).as_rational()->numerator(env);
}

Value FloatObject::to_i(Env *env) const {
    if (is_nan()) env->raise("FloatDomainError", "NaN");
    if (is_infinity()) {
        env->raise("FloatDomainError", to_s().as_string()->string());
    }
    double num = m_double;
    if (num > 0.0) num = ::floor(num);
    if (num < 0.0) num = ::ceil(num);
    return f_to_i_or_bigint(num);
}

Value FloatObject::to_r(Env *env) const {
    return KernelModule::Rational(env, m_double);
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

Value FloatObject::mod(Env *env, Value rhs) {
    Value lhs = this;

    bool rhs_is_non_zero = (rhs.is_float() && !rhs.as_float()->is_zero()) || (rhs.is_integer() && !rhs.integer().is_zero());

    if (rhs.is_float() && rhs.as_float()->is_negative_infinity()) return FloatObject::create(rhs.as_float()->to_double());
    if (is_negative_zero() && rhs_is_non_zero) return FloatObject::create(m_double);

    if (!rhs.is_float()) {
        auto coerced = Natalie::coerce(env, rhs, lhs);
        lhs = coerced.first;
        rhs = coerced.second;
    }

    if (!lhs.is_float()) return lhs.send(env, "%"_s, { rhs });
    if (!rhs.is_float()) rhs.assert_type(env, Object::Type::Float, "Float");

    double dividend = to_double();
    double divisor = rhs.as_float()->to_double();

    if (divisor == 0) env->raise("ZeroDivisionError", "divided by 0");

    auto result = fmod(dividend, divisor);

    if (result != 0.0 && signbit(dividend) != signbit(divisor))
        result += divisor;

    return FloatObject::create(result);
}

Value FloatObject::divmod(Env *env, Value arg) {
    if (is_nan()) env->raise("FloatDomainError", "NaN");
    if (is_infinity()) env->raise("FloatDomainError", "Infinity");

    if (!arg.is_numeric()) env->raise("TypeError", "{} can't be coerced into Float", arg.klass()->inspect_module());
    if (arg.is_float() && arg.as_float()->is_nan()) env->raise("FloatDomainError", "NaN");
    if (arg.is_float() && arg.as_float()->is_zero()) env->raise("ZeroDivisionError", "divided by 0");
    if (arg.is_integer() && arg.integer().is_zero()) env->raise("ZeroDivisionError", "divided by 0");

    Value division = div(env, arg);
    Value modulus = mod(env, arg);

    return ArrayObject::create({ f_to_i_or_bigint(::floor(division.as_float()->to_double())), modulus });
}

Value FloatObject::pow(Env *env, Value rhs) {
    Value lhs = this;

    if ((rhs.is_float() || rhs.is_rational()) && to_double() < 0) {
        auto comp = ComplexObject::create(this);
        return comp->send(env, "**"_s, { rhs });
    }

    if (!rhs.is_float()) {
        auto coerced = Natalie::coerce(env, rhs, lhs);
        lhs = coerced.first;
        rhs = coerced.second;
    }

    if (!lhs.is_float()) return lhs.send(env, "**"_s, { rhs });
    if (!rhs.is_float()) rhs.assert_type(env, Object::Type::Float, "Float");

    double base = to_double();
    double exponent = rhs.as_float()->to_double();

    if (base < 0 && ::floor(exponent) != exponent)
        env->raise("ArgumentError", "Not yet implemented: negative raised to a fractional power");

    return FloatObject::create(::pow(base, exponent));
}

Value FloatObject::abs(Env *env) const {
    return FloatObject::create(fabs(m_double));
}

Value FloatObject::next_float(Env *env) const {
    return FloatObject::create(::nextafter(to_double(), HUGE_VAL));
}

Value FloatObject::prev_float(Env *env) const {
    return FloatObject::create(::nextafter(to_double(), -HUGE_VAL));
}

Value FloatObject::arg(Env *env) {
    if (is_nan()) return this;
    if (!signbit(m_double)) {
        return Value::integer(0);
    } else {
        return fetch_nested_const({ "Math"_s, "PI"_s });
    }
}

#define NAT_DEFINE_FLOAT_COMPARISON_METHOD(name, op)                                                          \
    bool FloatObject::name(Env *env, Value rhs) {                                                             \
        Value lhs = this;                                                                                     \
                                                                                                              \
        if (!rhs.is_float()) {                                                                                \
            auto coerced = Natalie::coerce(env, rhs, lhs);                                                    \
            lhs = coerced.first;                                                                              \
            rhs = coerced.second;                                                                             \
        }                                                                                                     \
                                                                                                              \
        if (!lhs.is_float()) return lhs.send(env, SymbolObject::intern(NAT_QUOTE(op)), { rhs }).is_truthy();  \
        if (!rhs.is_float()) {                                                                                \
            env->raise("ArgumentError", "comparison of Float with {} failed", rhs.klass()->inspect_module()); \
        }                                                                                                     \
                                                                                                              \
        if (lhs.as_float()->is_nan() || rhs.as_float()->is_nan()) {                                           \
            return false;                                                                                     \
        }                                                                                                     \
                                                                                                              \
        double lhs_d = lhs.as_float()->to_double();                                                           \
        double rhs_d = rhs.as_float()->to_double();                                                           \
                                                                                                              \
        return lhs_d op rhs_d;                                                                                \
    }

NAT_DEFINE_FLOAT_COMPARISON_METHOD(lt, <)
NAT_DEFINE_FLOAT_COMPARISON_METHOD(lte, <=)
NAT_DEFINE_FLOAT_COMPARISON_METHOD(gt, >)
NAT_DEFINE_FLOAT_COMPARISON_METHOD(gte, >=)
}
