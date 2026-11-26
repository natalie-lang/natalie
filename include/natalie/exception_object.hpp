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

// A handle for exceptions, which src/exception_object.rs allocates and lays
// out. Native code throws and catches ExceptionObject pointers. It has no
// fields of its own: its methods read and write the Rust data.
class ExceptionObject : public Object {
public:
    static ExceptionObject *create();
    static ExceptionObject *create(ClassObject *klass);
    static ExceptionObject *create(ClassObject *klass, Value message);

    static ExceptionObject *create_for_raise(Env *env, Args &&args, ExceptionObject *current_exception);

    void set_message(Value message) { data()->message = message; }

    StringObject *to_s(Env *env);

    Backtrace *backtrace() { return data()->backtrace; }
    Value backtrace(Env *);
    Value backtrace_locations();
    Value set_backtrace(Env *, Value);

    ExceptionObject *cause() { return data()->cause; }
    void set_cause(ExceptionObject *e) { data()->cause = e; }

    void set_local_jump_error_type(LocalJumpErrorType type) { data()->jump_type = type; }
    LocalJumpErrorType local_jump_error_type() { return data()->jump_type; }
    bool is_local_jump_error_with_break_point(nat_int_t match_break_point) const;

    nat_int_t break_point() { return data()->break_point; }
    void set_break_point(nat_int_t break_point) { data()->break_point = break_point; }

private:
    ExceptionObject() = delete;

    Rust::ExceptionData *data() { return const_cast<Rust::ExceptionData *>(nat_rust_exception_data(this)); }
};

}
