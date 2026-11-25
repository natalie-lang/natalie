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

Value RationalObject::add(Env *env, Value other) {
    if (other.is_integer()) {
        auto numerator = m_numerator + (m_denominator * other.integer());
        return RationalObject::create(numerator, m_denominator);
    } else if (other.is_float()) {
        return this->to_f(env).as_float()->add(env, other);
    } else if (other.is_rational()) {
        auto num1 = other.as_rational()->numerator(env).integer();
        auto den1 = other.as_rational()->denominator(env).integer();
        auto a = den1 * m_numerator;
        auto b = num1 * m_denominator;
        auto c = a + b;
        auto den2 = den1 * m_denominator;
        return create(env, c, den2);
    } else if (other.respond_to(env, "coerce"_s)) {
        auto result = Natalie::coerce(env, other, this);
        return result.first.send(env, "+"_s, { result.second });
    } else {
        env->raise("TypeError", "{} can't be coerced into Rational", other.klass()->inspect_module());
    }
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

Value RationalObject::div(Env *env, Value other) {
    if (other.is_integer() || other.is_rational()) {
        RationalObject *arg;
        if (other.is_integer()) {
            arg = create(env, Integer(1), other.integer());
        } else {
            auto numerator = other.as_rational()->numerator(env).integer();
            auto denominator = other.as_rational()->denominator(env).integer();
            arg = create(env, denominator, numerator);
        }

        if (arg->m_denominator.is_zero())
            env->raise("ZeroDivisionError", "divided by 0");

        return mul(env, arg);
    } else if (other.is_float()) {
        return this->to_f(env).as_float()->div(env, other);
    } else if (other.respond_to(env, "coerce"_s)) {
        auto result = Natalie::coerce(env, other, this);
        return result.first.send(env, "/"_s, { result.second });
    } else {
        env->raise("TypeError", "{} can't be coerced into Rational", other.klass()->inspect_module());
    }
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

Value RationalObject::mul(Env *env, Value other) {
    if (other.is_integer())
        other = RationalObject::create(other.integer(), Value::integer(1));

    if (other.is_rational()) {
        auto num1 = other.as_rational()->numerator(env).integer();
        auto den1 = other.as_rational()->denominator(env).integer();
        auto num2 = m_numerator * num1;
        auto den2 = m_denominator * den1;
        return create(env, num2, den2);
    } else if (other.is_float()) {
        return this->to_f(env).as_float()->mul(env, other);
    } else if (other.respond_to(env, "coerce"_s)) {
        auto result = Natalie::coerce(env, other, this);
        return result.first.send(env, "*"_s, { result.second });
    } else {
        env->raise("TypeError", "{} can't be coerced into Rational", other.klass()->inspect_module());
    }
}

Value RationalObject::numerator(Env *env) {
    return m_numerator;
}

Value RationalObject::pow(Env *env, Value other) {
    Integer numerator, denominator;

    if (other.is_integer()) {
        numerator = other.integer();
        denominator = 1;
    } else if (other.is_rational()) {
        numerator = other.as_rational()->numerator(env).integer();
        denominator = other.as_rational()->denominator(env).integer();
    } else if (other.is_float()) {
        return this->to_f(env).as_float()->pow(env, other);
    } else {
        if (other.respond_to(env, "coerce"_s)) {
            auto result = Natalie::coerce(env, other, this);
            return result.first.send(env, "**"_s, { result.second });
        } else {
            env->raise("TypeError", "{} can't be coerced into Rational", other.klass()->inspect_module());
        }
    }

    if (numerator.is_zero())
        return create(env, Integer(1), Integer(1));

    if (m_numerator.is_zero() && numerator.is_negative())
        env->raise("ZeroDivisionError", "divided by 0");

    if (denominator == 1) {
        Value new_numerator, new_denominator;
        if (numerator.is_negative()) {
            if (m_numerator.is_zero())
                env->raise("ZeroDivisionError", "divided by 0");
            auto negated = -numerator;
            new_numerator = IntegerMethods::pow(env, m_denominator, negated);
            new_denominator = IntegerMethods::pow(env, m_numerator, negated);
        } else {
            new_numerator = IntegerMethods::pow(env, m_numerator, numerator);
            new_denominator = IntegerMethods::pow(env, m_denominator, numerator);
        }

        if (new_numerator.is_integer() && new_denominator.is_integer())
            return create(env, new_numerator.integer(), new_denominator.integer());
    }

    return this->to_f(env).as_float()->pow(env, other);
}

Value RationalObject::sub(Env *env, Value other) {
    if (other.is_integer()) {
        auto numerator = m_numerator - m_denominator * other.integer();
        return RationalObject::create(numerator, m_denominator);
    } else if (other.is_float()) {
        return this->to_f(env).as_float()->sub(env, other);
    } else if (other.is_rational()) {
        auto num1 = other.as_rational()->numerator(env).integer();
        auto den1 = other.as_rational()->denominator(env).integer();
        auto a = den1 * m_numerator;
        auto b = m_denominator * num1;
        auto c = a - b;
        auto den2 = den1 * m_denominator;
        return create(env, c, den2);
    } else if (other.respond_to(env, "coerce"_s)) {
        auto result = Natalie::coerce(env, other, this);
        return result.first.send(env, "-"_s, { result.second });
    } else {
        env->raise("TypeError", "{} can't be coerced into Rational", other.klass()->inspect_module());
    }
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
