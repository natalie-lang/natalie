#pragma once

#include <assert.h>
#include <fcntl.h>
#include <sys/stat.h>

#include "natalie/forward.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/object.hpp"

namespace Natalie {

class KernelModule {
public:
    // module functions
    static Rust::Status Array_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status abort_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value at_exit(Env *env, Block *block);
    static Value backtick(Env *, Value);
    static Value binding(Env *env);
    static bool block_given(Env *env, Block *block) { return !!block; }
    static Value caller(Env *env, Optional<Value> start = {}, Optional<Value> length = {});
    static Value caller_locations(Env *env, Optional<Value> start = {}, Optional<Value> length = {});
    static Rust::Status catch_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status Complex_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value cur_callee(Env *env);
    static Value cur_dir(Env *env);
    static Rust::Status exit_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status exit_bang_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status Integer_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value Integer(Env *env, Value value, Optional<Value> base, Optional<Value> exception);
    static Value Integer(Env *env, Value value, nat_int_t base = 0, bool exception = true);
    static bool is_nil(Value value) { return value.is_nil(); }
    static Rust::Status Float_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value Float(Env *env, Value value, bool exception = true);
    static Value fork(Env *env, Block *);
    static Value gets(Env *env);
    static Value get_usage(Env *env);
    static Value global_variables(Env *env);
    static Rust::Status Hash_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value lambda(Env *env, Block *block);
    static Rust::Status p_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status print_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value proc(Env *env, Block *block);
    static Rust::Status puts_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status raise_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status Rational_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value sleep(Env *env, Optional<Value> length);
    static Value spawn(Env *, Args &&);
    static Rust::Status String_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value test(Env *, Value, Value);
    static Value this_method(Env *env);
    static Rust::Status throw_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    // instance methods (mixed into Object)

    static bool equal(Value self, Value other) {
        return other == self;
    }

    static Rust::Status klass_obj_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    static Value freeze_obj(Env *env, Value self) {
        if (self.is_frozen())
            return self;

        self->freeze();
        return self;
    }

    static Value define_singleton_method(Env *env, Value self, Value name, Optional<Value> arg_block, Block *block);
    static Rust::Status define_singleton_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value dup(Env *env, Value self);
    static Rust::Status dup_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status extend_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value hash(Env *env, Value self);
    static Rust::Status initialize_copy_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value inspect(Env *env, Value self);
    static Rust::Status instance_variable_defined_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status instance_variable_get_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status instance_variable_set_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status instance_variables_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static bool is_a(Env *env, Value self, Value module);
    static bool is_frozen(Value self) { return self.is_frozen(); }
    static Rust::Status loop_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value method(Env *env, Value self, Value name);
    static Value methods(Env *env, Value self, Optional<Value> regular_val);
    static bool neqtilde(Env *env, Value self, Value other);
    static Value private_methods(Env *env, Value self, Optional<Value> recur = {});
    static Value protected_methods(Env *env, Value self, Optional<Value> recur = {});
    static Value public_methods(Env *env, Value self, Optional<Value> recur = {});
    static Rust::Status public_send_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status remove_instance_variable_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status respond_to_missing_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status respond_to_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status send_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value singleton_methods(Env *env, Value self, Optional<Value> recur);
    static Rust::Status tap_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
};

}
