#pragma once

#include <assert.h>

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"

namespace Natalie {

class RangeObject : public Object {
public:
    static RangeObject *create() {
        return new RangeObject();
    }

    static RangeObject *create(ClassObject *klass) {
        return new RangeObject(klass);
    }

    static RangeObject *create(const RangeObject &other) {
        return new RangeObject(other);
    }

    static RangeObject *create(Env *, Value, Value, bool);

    Value begin() { return m_begin; }
    Value end() { return m_end; }
    bool exclude_end() const { return m_exclude_end; }

    Value initialize(Env *, Value, Value, Optional<Value>);
    Value to_a(Env *);
    static Rust::Status to_a_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status each_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status first_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status inspect_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value last(Env *, Optional<Value>);
    String to_s() const;
    static Rust::Status to_s_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    bool eq(Env *, Value);
    bool eql(Env *, Value);
    static Rust::Status include_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value bsearch(Env *, Block *);
    static Rust::Status step_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    static Value size_fn(Env *env, Value self, Args &&, Block *) {
        return Value::integer(self.as_range()->to_a(env).as_array()->size());
    }

    virtual void visit_children(Visitor &visitor) const override {
        Object::visit_children(visitor);
        visitor.visit(m_begin);
        visitor.visit(m_end);
    }

    virtual String dbg_inspect(int indent = 0) const override;

private:
    RangeObject()
        : Object { Object::Type::Range, GlobalEnv::the()->Object()->const_fetch("Range"_s).as_class() } { }

    RangeObject(ClassObject *klass)
        : Object { Object::Type::Range, klass } { }

    RangeObject(const RangeObject &other)
        : Object { other }
        , m_begin { other.m_begin }
        , m_end { other.m_end }
        , m_exclude_end { other.m_exclude_end } { }

    RangeObject(Value begin, Value end, bool exclude_end)
        : Object { Object::Type::Range, GlobalEnv::the()->Object()->const_fetch("Range"_s).as_class() }
        , m_begin { begin }
        , m_end { end }
        , m_exclude_end { exclude_end } { }

    static void assert_no_bad_value(Env *, Value, Value);
    static Rust::Status format_checked(Env *, Value, Args &&, bool, std::exception_ptr *, uint64_t *) noexcept;

    Value m_begin { Value::nil() };
    Value m_end { Value::nil() };
    bool m_exclude_end { false };
};

}
