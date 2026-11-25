#pragma once

#include <assert.h>
#include <float.h>
#include <math.h>

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"

namespace Natalie {

class FloatObject : public Object {
public:
    static FloatObject *nan() {
        if (!s_nan) {
            std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
            s_nan = new FloatObject { 0.0 / 0.0 };
        }
        return s_nan;
    }
    static FloatObject *create(double number) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FloatObject { number };
    }

    static FloatObject *create(nat_int_t number) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FloatObject { number };
    }

    static FloatObject *create(const FloatObject &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FloatObject { other };
    }

    static FloatObject *positive_infinity(Env *env) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FloatObject { std::numeric_limits<double>::infinity() };
    }

    static FloatObject *negative_infinity(Env *env) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FloatObject { -std::numeric_limits<double>::infinity() };
    }

    static FloatObject *max(Env *env) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FloatObject { DBL_MAX };
    }

    static FloatObject *neg_max(Env *env) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FloatObject { -DBL_MAX };
    }

    static FloatObject *min(Env *env) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new FloatObject { DBL_MIN };
    }

    double to_double() const {
        return m_double;
    }

    bool is_zero() const {
        return m_double == 0 && !is_nan();
    }

    bool is_finite() const {
        return !(is_infinity() || is_nan());
    }

    bool is_nan() const {
        return isnan(m_double);
    }

    bool is_infinity() const {
        return isinf(m_double);
    }

    bool is_negative() const {
        return m_double < 0.0;
    };

    bool is_positive() const {
        return m_double > 0.0;
    };

    bool is_positive_infinity() const {
        return is_infinity() && m_double > 0;
    }

    bool is_negative_infinity() const {
        return is_infinity() && m_double < 0;
    }

    bool is_positive_zero() const {
        return m_double == 0 && !signbit(m_double);
    }

    bool is_negative_zero() const {
        return m_double == 0 && signbit(m_double);
    }

    FloatObject *negate() const {
        FloatObject *copy = new FloatObject { *this };
        copy->m_double *= -1;
        return copy;
    }

    bool eq(Env *, Value);
    static Rust::Status eq_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status eql_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status cmp_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status lt_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status lte_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status gt_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status gte_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    Value add(Env *, Value);
    static Rust::Status add_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status ceil_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value cmp(Env *, Value);
    static Rust::Status coerce_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value div(Env *, Value);
    static Rust::Status div_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status divmod_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value floor(Env *, Optional<Value>);
    static Rust::Status floor_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value mod(Env *, Value);
    static Rust::Status mod_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value mul(Env *, Value);
    static Rust::Status mul_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value pow(Env *, Value);
    static Rust::Status pow_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status round_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value sub(Env *, Value);
    static Rust::Status sub_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value to_i(Env *) const;
    Value to_r(Env *) const;
    static Value rational_from_double(Env *, double);
    Value to_s() const;
    Value to_marshal_string() const;
    static Rust::Status truncate_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    static Rust::Status to_f_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status uplus_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status uminus_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status abs_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status arg_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status next_float_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status prev_float_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status is_finite_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status is_infinite_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status is_nan_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status is_negative_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status is_positive_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status is_zero_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status to_i_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    static Rust::Status to_r_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status numerator_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status denominator_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    static void build_constants(Env *env, ClassObject *klass) {
        klass->const_set("DIG"_s, FloatObject::create(double { DBL_DIG }));
        klass->const_set("EPSILON"_s, FloatObject::create(std::numeric_limits<double>::epsilon()));
        klass->const_set("INFINITY"_s, FloatObject::positive_infinity(env));
        klass->const_set("MANT_DIG"_s, FloatObject::create(double { DBL_MANT_DIG }));
        klass->const_set("MAX"_s, FloatObject::max(env));
        klass->const_set("MAX_10_EXP"_s, FloatObject::create(double { DBL_MAX_10_EXP }));
        klass->const_set("MAX_EXP"_s, FloatObject::create(double { DBL_MAX_EXP }));
        klass->const_set("MIN"_s, FloatObject::min(env));
        klass->const_set("MIN_10_EXP"_s, FloatObject::create(double { DBL_MIN_10_EXP }));
        klass->const_set("MIN_EXP"_s, FloatObject::create(double { DBL_MIN_EXP }));
        klass->const_set("NAN"_s, FloatObject::nan());
        klass->const_set("RADIX"_s, FloatObject::create(double { std::numeric_limits<double>::radix }));
    }

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<FloatObject {h} float={}>", this, m_double);
    }

private:
    FloatObject(double number)
        : Object { Object::Type::Float, GlobalEnv::the()->Float() }
        , m_double { number } { }

    FloatObject(nat_int_t number)
        : Object { Object::Type::Float, GlobalEnv::the()->Float() }
        , m_double { static_cast<double>(number) } { }

    FloatObject(const FloatObject &other)
        : Object { Object::Type::Float, other.klass() }
        , m_double { other.m_double } { }

    inline static FloatObject *s_nan { nullptr };

    double m_double { 0.0 };
};
}
