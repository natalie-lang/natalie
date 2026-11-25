#pragma once

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/integer.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"

namespace Natalie {
namespace Enumerator {
    extern "C" Rust::Status nat_rust_progression_cached(Env *, ArithmeticSequenceObject *, bool direction, std::exception_ptr *, uint64_t *) noexcept;
}

class Enumerator::ArithmeticSequenceObject : public Object {
public:
    ArithmeticSequenceObject(ClassObject *klass)
        : Object { Object::Type::EnumeratorArithmeticSequence, klass } { }

    ArithmeticSequenceObject()
        : ArithmeticSequenceObject { GlobalEnv::the()->Object()->const_fetch("Enumerator"_s).as_class()->const_fetch("ArithmeticSequence"_s).as_class() } { }

    static ArithmeticSequenceObject *from_range(Env *env, const TM::String &origin_method, Value begin, Value end, Value step, bool exclude_end) {
        return new ArithmeticSequenceObject { env, Origin::Range, origin_method, begin, end, step, exclude_end };
    }

    static ArithmeticSequenceObject *from_numeric(Env *env, Value begin, Value end, Value step) {
        return new ArithmeticSequenceObject { env, Origin::Numeric, begin, end, step, false };
    }

    Value begin() const { return m_begin; }
    static Rust::Status each_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value end() const { return m_end; }
    static Rust::Status eq_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    bool exclude_end() const { return m_exclude_end; }
    static Rust::Status hash_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    bool has_step() { return !m_step.is_nil(); }
    static Rust::Status inspect_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status last_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status size_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value step() {
        if (has_step())
            return m_step;
        return Value::integer(1);
    }

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<Enumerator::ArithmeticSequence {h}>", this);
    }

    virtual void visit_children(Visitor &visitor) const override {
        Object::visit_children(visitor);
        visitor.visit(m_begin);
        visitor.visit(m_end);
        visitor.visit(m_step);
        if (m_step_count)
            visitor.visit(m_step_count.value());
    }

private:
    friend Rust::Status Enumerator::nat_rust_progression_cached(Env *, ArithmeticSequenceObject *, bool, std::exception_ptr *, uint64_t *) noexcept;

    enum class Origin {
        Range,
        Numeric
    };

    ArithmeticSequenceObject(Env *, Origin, Value, Value, Value, bool);
    ArithmeticSequenceObject(Env *, Origin, const TM::String &, Value, Value, Value, bool);
    static Value enum_block(Env *, Value, Args &&, Block *);

    bool ascending(Env *env) {
        if (!m_ascending.has_value())
            m_ascending = calculate_ascending(env);
        return m_ascending.value();
    }
    bool calculate_ascending(Env *);
    Integer calculate_step_count(Env *);
    Rust::Status iterate_checked(Env *, Block *, Value yielder, std::exception_ptr *, uint64_t *) noexcept;
    Integer step_count(Env *env) {
        if (!m_step_count.has_value())
            m_step_count = calculate_step_count(env);
        return m_step_count.value();
    }

    Origin m_origin;
    TM::String m_range_origin_method {};
    Value m_begin {};
    Value m_end {};
    Value m_step {};
    Optional<Integer> m_step_count {};
    bool m_exclude_end { false };
    Optional<bool> m_ascending {};
};
};
