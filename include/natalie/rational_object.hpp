#pragma once

#include "natalie/forward.hpp"
#include "natalie/object.hpp"

namespace Natalie {

namespace Rust {
    enum class DecimalRounding : uint8_t;
}

class RationalObject : public Object {
public:
    static RationalObject *create(Value numerator, Value denominator) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RationalObject { numerator, denominator };
    }

    static RationalObject *create(const RationalObject &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RationalObject { other };
    }

    static RationalObject *create(Env *env, Integer numerator, Integer denominator);

    Integer numerator() const { return m_numerator; }
    Integer denominator() const { return m_denominator; }
    bool is_zero() const { return m_numerator.is_zero(); }

    Value add(Env *, Value);
    Value cmp(Env *, Value);
    Value div(Env *, Value);
    bool eq(Env *, Value);
    Value floor(Env *);
    Value mul(Env *, Value);
    Value sub(Env *, Value);
    Value to_f(Env *);
    Value to_i(Env *);
    static Rust::Status ceil_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status floor_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status round_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status add_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status div_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status mul_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status pow_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status sub_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status cmp_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status eq_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status coerce_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status to_i_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status truncate_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status numerator_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status denominator_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status to_r_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status rationalize_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status is_zero_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status to_f_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status marshal_dump_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status inspect_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status to_s_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    virtual void visit_children(Visitor &visitor) const override {
        Object::visit_children(visitor);
        visitor.visit(m_numerator);
        visitor.visit(m_denominator);
    }

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<RationalObject {h} {}/{}>", this, m_numerator.to_string(), m_denominator.to_string());
    }

private:
    Rust::Status round_with_precision(Env *, Value precision, Rust::DecimalRounding, std::exception_ptr *, uint64_t *) noexcept;
    Value round_to_integer(Env *, Rust::DecimalRounding);

    RationalObject(Value numerator, Value denominator)
        : Object { Object::Type::Rational, GlobalEnv::the()->Object()->const_fetch("Rational"_s).as_class() }
        , m_numerator { numerator.integer() }
        , m_denominator { denominator.integer() } {
        freeze();
    }

    RationalObject(const RationalObject &other)
        : Object { Object::Type::Rational, GlobalEnv::the()->Object()->const_fetch("Rational"_s).as_class() }
        , m_numerator { other.m_numerator }
        , m_denominator { other.m_denominator } {
        freeze();
    }

    Integer m_numerator;
    Integer m_denominator;
};

}
