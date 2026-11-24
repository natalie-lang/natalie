#pragma once

#include <assert.h>

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"

namespace Natalie {

namespace Rust {
    // Shared with src/exception_object.rs during native method migration.
    struct ExceptionData {
        Value message;
        Backtrace *backtrace;
        ArrayObject *backtrace_value;
        ArrayObject *backtrace_locations;
        ExceptionObject *cause;
        nat_int_t break_point;
        LocalJumpErrorType jump_type;
    };
}

extern "C" const Rust::ExceptionData *nat_rust_exception_data(const ExceptionObject *) noexcept;

class ExceptionObject : public Object {
public:
    static ExceptionObject *create() {
        return new ExceptionObject();
    }

    static ExceptionObject *create(ClassObject *klass) {
        return new ExceptionObject(klass);
    }

    static ExceptionObject *create(ClassObject *klass, Value message) {
        return new ExceptionObject(klass, message);
    }

    static ExceptionObject *create(const ExceptionObject &other) {
        return new ExceptionObject(other);
    }

    static ExceptionObject *create_for_raise(Env *env, Args &&args, ExceptionObject *current_exception);

    void set_message(Value message) { m_data.message = message; }

    static Value exception(Env *, ClassObject *klass, Optional<Value>);
    Value exception(Env *, Optional<Value>);
    Value initialize(Env *, Optional<Value>);
    bool eq(Env *, Value);
    Value inspect(Env *);

    StringObject *to_s(Env *env);
    Value message(Env *env);
    Value detailed_message(Env *, Args &&);

    Backtrace *backtrace() { return m_data.backtrace; }
    void build_backtrace(Env *env) { m_data.backtrace = env->backtrace(); }
    Value backtrace(Env *);
    Value backtrace_locations();
    Value set_backtrace(Env *, Value);

    ExceptionObject *cause() const { return m_data.cause; }
    void set_cause(ExceptionObject *e) { m_data.cause = e; }

    virtual void visit_children(Visitor &) const override final;

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<ExceptionObject {h} message={}>", this, m_data.message.dbg_inspect(indent));
    }

    void set_local_jump_error_type(LocalJumpErrorType type) { m_data.jump_type = type; }
    LocalJumpErrorType local_jump_error_type() { return m_data.jump_type; }

    Value match_rescue_array(Env *env, Value ary);
    bool is_local_jump_error_with_break_point(nat_int_t match_break_point) const;

    nat_int_t break_point() const { return m_data.break_point; }
    void set_break_point(nat_int_t break_point) { m_data.break_point = break_point; }

private:
    friend const Rust::ExceptionData *nat_rust_exception_data(const ExceptionObject *) noexcept;

    ExceptionObject();
    ExceptionObject(ClassObject *klass);
    ExceptionObject(ClassObject *klass, Value message);
    ExceptionObject(const ExceptionObject &other);

    ArrayObject *generate_backtrace();

    Rust::ExceptionData m_data;
};

}
