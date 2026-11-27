#pragma once

#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <sys/mman.h>

#include "minicoro/minicoro.h"

#include "natalie/array_object.hpp"
#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/gc.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"
#include "natalie/thread_object.hpp"

extern "C" {
void fiber_wrapper_func(mco_coro *co);

struct coroutine_user_data {
    Natalie::Env *env;
    Natalie::FiberObject *fiber;
};
}

namespace Natalie {

namespace Rust {
    struct InstanceEvalScope;
    struct MissingDispatch;
    struct ModuleEvalScope;
    struct FiberMatchScopes {
        uint64_t id;
        void *foreign;
    };
}

extern "C" void nat_rust_drop_fiber_match_scopes(Rust::FiberMatchScopes *) noexcept;

struct RecursionFrame;

// Keep in sync with FiberAttributes in src/fiber_object.rs.
struct FiberAttributes {
    HashObject *storage { nullptr };
    const char *file { nullptr };
    size_t line { 0 };
    bool blocking { false };
};

class FiberObject : public Object {
    friend struct ObjectLayout;

public:
    enum class Status {
        Created,
        Resumed,
        Suspended,
        Terminated,
    };

    // A fiber's fields after the object header, laid out in Rust's
    // allocation. Keep in sync with FiberData in src/fiber_object.rs.
    struct Data {
        ArrayStorage args_stack { 100 };
        Block *block { nullptr };
        FiberAttributes attributes {};
        mco_coro *coroutine {};
        void *start_of_stack { nullptr };
        void *end_of_stack { nullptr };
        ThreadObject *thread { nullptr };
        HashObject *thread_storage { nullptr };
        void *asan_fake_stack_start { nullptr };
        void *asan_stack_base { nullptr };
        size_t asan_stack_size { 0 };
        Status status { Status::Created };
        ArrayStorage args { 0 };
        FiberObject *previous_fiber { nullptr };
        const RecursionFrame *recursion { nullptr };
        Rust::ModuleEvalScope *module_eval_scope { nullptr };
        Rust::InstanceEvalScope *instance_eval_scope { nullptr };
        Rust::MissingDispatch *missing_dispatch { nullptr };
        Rust::FiberMatchScopes match_scopes {};
        ExceptionObject *error { nullptr };
        bool redo_flag { false };
    };

    static FiberObject *create();
    static FiberObject *create(ClassObject *klass);

    ~FiberObject() {
        nat_rust_drop_fiber_match_scopes(&data()->match_scopes);
        auto *coroutine = data()->coroutine;
        data()->~Data();
        if (!coroutine) {
            // FiberObject::initialize() can raise before the coroutine is created.
            return;
        }
        auto user_data = (coroutine_user_data *)coroutine->user_data;
        delete user_data;
        mco_destroy(coroutine);
    }

    constexpr static int STACK_SIZE = 1024 * 1024;

    FiberObject *initialize(Env *env, Optional<Value>, Optional<Value>, Block *block);

    static Value yield(Env *env, Args args);

    bool is_alive() const { return data()->status != Status::Terminated; }
    bool is_blocking() const { return data()->attributes.blocking; }
    Value resume(Env *env, Args args);
    static Value scheduler() { return ThreadObject::current()->fiber_scheduler(); }
    static bool scheduler_is_relevant() { return !current()->is_blocking() && !scheduler().is_nil(); }
    FiberAttributes *attributes() { return &data()->attributes; }
    Status status_value() const { return data()->status; }
    void swap_to_previous(Env *env, size_t arg_size, Value *arg_data);

    Block *block() { return data()->block; }

    // "bottom" -- high address
    void *start_of_stack() { return data()->start_of_stack; }
    void set_start_of_stack(void *ptr) { data()->start_of_stack = ptr; }

    // "top" -- low address
    void *end_of_stack() { return data()->end_of_stack; }
    void set_end_of_stack(void *ptr) { data()->end_of_stack = ptr; }

    void set_status(Status status) { data()->status = status; }

    void visit_children(Visitor &) const;
    void visit_children_from_stack(Visitor &) const;
    void visit_children_from_asan_fake_stack(Visitor &, Cell *) const;

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<FiberObject {h} stack={h}..{h}>", this, data()->end_of_stack, data()->start_of_stack);
    }

    static FiberObject *current() { return tl_current_thread->current_fiber(); }
    static FiberObject *main() { return tl_current_thread->main_fiber(); }

    ArrayStorage &args() { return data()->args; }
    void set_args(size_t arg_size, Value *arg_data);

    ExceptionObject *error() { return data()->error; }
    void set_error(ExceptionObject *error) { data()->error = error; }

    HashObject *thread_storage() { return data()->thread_storage; }
    HashObject *ensure_thread_storage();

    FiberObject *previous_fiber() const { return data()->previous_fiber; }
    const RecursionFrame **recursion_slot() { return &data()->recursion; }
    Rust::ModuleEvalScope **module_eval_slot() { return &data()->module_eval_scope; }
    Rust::InstanceEvalScope **instance_eval_slot() { return &data()->instance_eval_scope; }
    Rust::MissingDispatch **missing_dispatch_slot() { return &data()->missing_dispatch; }
    Rust::FiberMatchScopes *match_scopes() { return &data()->match_scopes; }

    void set_redo_flag() { data()->redo_flag = true; }
    bool check_redo_flag_and_clear() {
        auto value = data()->redo_flag;
        data()->redo_flag = false;
        return value;
    }

#ifdef __SANITIZE_ADDRESS__
    void *
    asan_stack_base() const {
        return data()->asan_stack_base;
    }
    void set_asan_stack_base(void *base) { data()->asan_stack_base = base; }

    size_t asan_stack_size() const { return data()->asan_stack_size; }
    void set_asan_stack_size(size_t size) { data()->asan_stack_size = size; }

    void *asan_fake_stack_start() const { return data()->asan_fake_stack_start; }
    void set_asan_fake_stack_start(void *start) { data()->asan_fake_stack_start = start; }
#endif

private:
    FiberObject() = delete;
    Data *data() const { return reinterpret_cast<Data *>(reinterpret_cast<uintptr_t>(this) + sizeof(Object)); }

    friend Args;
    friend ThreadObject;
};

}
