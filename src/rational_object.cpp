#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rounding_mode.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_reduce_rational(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_rational_rounding(Env *, uint64_t, uint64_t, uint64_t, uint64_t, Rust::DecimalRounding, std::exception_ptr *, uint64_t *) noexcept;

RationalObject *RationalObject::create(Env *env, Integer numerator, Integer denominator) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_reduce_rational(env, nat_llvm_pack(numerator), nat_llvm_pack(denominator), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_rational();
}

// Keep these tags in sync with rational_object.rs.
enum class RationalOperation : uint8_t {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
};

extern "C" Rust::Status nat_rust_rational_arithmetic(Env *, uint64_t, uint64_t, RationalOperation, std::exception_ptr *, uint64_t *) noexcept;

extern "C" bool nat_rust_read_rational(uint64_t value, uint64_t *numerator, uint64_t *denominator) noexcept {
    auto object = nat_llvm_unpack(value);
    if (!object.is_rational())
        return false;

    auto *rational = object.as_rational();
    *numerator = nat_llvm_pack(rational->numerator(nullptr));
    *denominator = nat_llvm_pack(rational->denominator(nullptr));
    return true;
}

extern "C" Rust::Status nat_rust_rational_coercion_error(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto other = nat_llvm_unpack(value);
        auto description = other.is_nil() || other.is_true() || other.is_false() || other.is_symbol()
            ? other.inspected(env)
            : other.klass()->inspect_module();
        env->raise("TypeError", "{} can't be coerced into Rational", description);
    },
        native_exception, payload);
}

static Value rational_arithmetic(Env *env, Value self, Value other, RationalOperation operation) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_rational_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(other), operation, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

#define NAT_DEFINE_RATIONAL_ARITHMETIC(name, operation)                                                                                                         \
    Rust::Status RationalObject::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                       \
            args.ensure_argc_is(env, 1);                                                                                                                        \
            return nat_rust_rational_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), RationalOperation::operation, native_exception, payload);     \
        },                                                                                                                                                      \
            native_exception, payload);                                                                                                                         \
    }

NAT_DEFINE_RATIONAL_ARITHMETIC(add, Add)
NAT_DEFINE_RATIONAL_ARITHMETIC(sub, Subtract)
NAT_DEFINE_RATIONAL_ARITHMETIC(mul, Multiply)
NAT_DEFINE_RATIONAL_ARITHMETIC(div, Divide)
NAT_DEFINE_RATIONAL_ARITHMETIC(pow, Power)

#undef NAT_DEFINE_RATIONAL_ARITHMETIC

Value RationalObject::add(Env *env, Value other) {
    return rational_arithmetic(env, this, other, RationalOperation::Add);
}

Value RationalObject::sub(Env *env, Value other) {
    return rational_arithmetic(env, this, other, RationalOperation::Subtract);
}

Value RationalObject::mul(Env *env, Value other) {
    return rational_arithmetic(env, this, other, RationalOperation::Multiply);
}

Value RationalObject::div(Env *env, Value other) {
    return rational_arithmetic(env, this, other, RationalOperation::Divide);
}

Value RationalObject::cmp(Env *env, Value other) {
    if (other.is_integer()) {
        if (m_denominator == 1)
            return IntegerMethods::cmp(env, m_numerator, other.integer());
        other = RationalObject::create(other.integer(), Value::integer(1));
    }
    if (other.is_rational()) {
        auto rational = other.as_rational();
        auto num1 = m_numerator * rational->denominator(env).integer();
        auto num2 = m_denominator * rational->numerator(env).integer();
        auto a = num1 - num2;
        return IntegerMethods::cmp(env, a, Value::integer(0));
    }
    if (other.is_float()) {
        return to_f(env).as_float()->cmp(env, other.as_float());
    }
    if (other.respond_to(env, "coerce"_s)) {
        auto result = Natalie::coerce(env, other, this);
        return result.first.send(env, "<=>"_s, { result.second });
    }
    return Value::nil();
}

Value RationalObject::coerce(Env *env, Value other) {
    if (other.is_integer()) {
        return ArrayObject::create({ RationalObject::create(other.integer(), Value::integer(1)), this });
    } else if (other.is_float()) {
        return ArrayObject::create({ other, this->to_f(env) });
    } else if (other.is_rational()) {
        return ArrayObject::create({ other, this });
    } else if (other.is_complex()) {
        auto complex = other.as_complex();
        if (complex->imaginary().integer().is_zero()) {
            auto a = RationalObject::create(complex->real(), Value::integer(1));
            auto b = ComplexObject::create(this);
            return ArrayObject::create({ a, b });
        } else {
            return ArrayObject::create({ other, ComplexObject::create(this) });
        }
    }

    env->raise("TypeError", "{} can't be coerced into {}", other.klass()->inspect_module(), klass()->inspect_module());
}

Value RationalObject::denominator(Env *env) {
    return m_denominator;
}

bool RationalObject::eq(Env *env, Value other) {
    if (other.is_integer())
        return m_denominator == 1 && m_numerator == other.integer();

    if (other.is_float())
        return to_f(env).as_float()->eq(env, other);

    if (!other.is_rational())
        return other.send(env, "=="_s, { this }).is_truthy();

    if (m_numerator != other.as_rational()->m_numerator)
        return false;

    if (m_denominator != other.as_rational()->m_denominator)
        return false;

    return true;
}

Rust::Status RationalObject::round_with_precision(Env *env, Value precision, Rust::DecimalRounding mode, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_rational_rounding(env, nat_llvm_pack(this), nat_llvm_pack(m_numerator), nat_llvm_pack(m_denominator), nat_llvm_pack(precision), mode, native_exception, payload);
}

Value RationalObject::round_to_integer(Env *env, Rust::DecimalRounding mode) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = round_with_precision(env, Value::integer(0), mode, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RationalObject::floor(Env *env) {
    return round_to_integer(env, Rust::DecimalRounding::Floor);
}

#define NAT_DEFINE_RATIONAL_ROUNDING(name, mode)                                                                                                                \
    Rust::Status RationalObject::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                       \
            args.ensure_argc_between(env, 0, 1);                                                                                                                \
            auto precision = args.maybe_at(0).value_or(Value::integer(0));                                                                                      \
            return self.as_rational()->round_with_precision(env, precision, Rust::DecimalRounding::mode, native_exception, payload);                            \
        },                                                                                                                                                      \
            native_exception, payload);                                                                                                                         \
    }

NAT_DEFINE_RATIONAL_ROUNDING(floor, Floor)
NAT_DEFINE_RATIONAL_ROUNDING(ceil, Ceil)
NAT_DEFINE_RATIONAL_ROUNDING(truncate, Truncate)

#undef NAT_DEFINE_RATIONAL_ROUNDING

Rust::Status RationalObject::round_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1, true);
        auto *half_key = "half"_s;
        args.check_keyword_args(env, {}, { half_key }, Args::KeywordRestType::None);
        auto precision = args.size(false) == 1 ? args[0] : Value::integer(0);
        auto mode = rounding_mode_from_value(env, args.keyword_arg(env, half_key));
        return self.as_rational()->round_with_precision(env, precision, mode, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RationalObject::to_i_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return self.as_rational()->round_with_precision(env, Value::integer(0), Rust::DecimalRounding::Truncate, native_exception, payload);
    },
        native_exception, payload);
}

Value RationalObject::inspect(Env *env) {
    return StringObject::format("({}/{})", m_numerator, m_denominator);
}

Value RationalObject::marshal_dump(Env *env) {
    return ArrayObject::create({ m_numerator, m_denominator });
}

Value RationalObject::numerator(Env *env) {
    return m_numerator;
}

Value RationalObject::to_f(Env *env) {
    return IntegerMethods::fdiv(env, m_numerator, m_denominator);
}

Value RationalObject::to_i(Env *env) {
    return round_to_integer(env, Rust::DecimalRounding::Truncate);
}

Value RationalObject::to_s(Env *env) {
    return StringObject::format("{}/{}", m_numerator, m_denominator);
}

Value RationalObject::rationalize(Env *env) {
    return this;
}

}
