#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#define MINICORO_IMPL
#include "minicoro/minicoro.h"

#ifdef __SANITIZE_ADDRESS__
extern "C" void __sanitizer_start_switch_fiber(void **fake_stack_save, const void *bottom, size_t size);
extern "C" void __sanitizer_finish_switch_fiber(void *fake_stack_save, const void **bottom_old, size_t *size_old);
#endif

namespace Natalie {

extern "C" Rust::Status nat_rust_allocate_zeroed_object(uint64_t, int, size_t, std::exception_ptr *, uint64_t *) noexcept;

FiberObject *FiberObject::create(ClassObject *klass) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_allocate_zeroed_object(nat_llvm_pack(klass), static_cast<int>(Type::Fiber), sizeof(Object) + sizeof(Data), &native_exception, &payload);
    auto *fiber = static_cast<FiberObject *>(nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).object());
    new (fiber->data()) Data {};
    return fiber;
}

FiberObject *FiberObject::create() {
    return create(GlobalEnv::the()->Object()->const_fetch("Fiber"_s).as_class());
}

#ifdef __SANITIZE_ADDRESS__
#define START_SWITCH_FIBER(from_fiber, to_fiber)                                                                     \
    {                                                                                                                \
        void *fake_stack_start = nullptr;                                                                            \
        __sanitizer_start_switch_fiber(&fake_stack_start, to_fiber->asan_stack_base(), to_fiber->asan_stack_size()); \
        from_fiber->set_asan_fake_stack_start(fake_stack_start);                                                     \
    }

#define START_SWITCH_FIBER_FINAL(to_fiber)                                                                 \
    {                                                                                                      \
        __sanitizer_start_switch_fiber(nullptr, to_fiber->asan_stack_base(), to_fiber->asan_stack_size()); \
    }

#define FINISH_SWITCH_FIBER(from_fiber, to_fiber)                                                                    \
    {                                                                                                                \
        void *stack_base = nullptr;                                                                                  \
        size_t stack_size = 0;                                                                                       \
        __sanitizer_finish_switch_fiber(to_fiber->asan_fake_stack_start(), (const void **)&stack_base, &stack_size); \
        from_fiber->set_asan_stack_base(stack_base);                                                                 \
        from_fiber->set_asan_stack_size(stack_size);                                                                 \
    }
#else
#define START_SWITCH_FIBER(from_fiber, to_fiber)
#define START_SWITCH_FIBER_FINAL(to_fiber)
#define FINISH_SWITCH_FIBER(from_fiber, to_fiber)
#endif

thread_local ArrayStorage *tl_current_arg_stack = nullptr;

extern "C" ArrayStorage *nat_rust_current_arg_stack() noexcept {
    return tl_current_arg_stack;
}

extern "C" Rust::Status nat_rust_fiber_validate_storage(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

FiberObject *FiberObject::initialize(Env *env, Optional<Value> blocking_kwarg, Optional<Value> storage_kwarg, Block *block) {
    assert(this != FiberObject::main()); // can never be main fiber

    env->ensure_block_given(block);
    data()->block = block;

    if (blocking_kwarg)
        data()->attributes.blocking = blocking_kwarg->is_truthy();

    data()->attributes.file = env->file();
    data()->attributes.line = env->line();

    if (storage_kwarg && !storage_kwarg->is_nil()) {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto status = nat_rust_fiber_validate_storage(env, nat_llvm_pack(storage_kwarg.value()), &native_exception, &payload);
        data()->attributes.storage = nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_hash();
    }

    data()->thread = ThreadObject::current();

    mco_desc desc = mco_desc_init(fiber_wrapper_func, STACK_SIZE);
    desc.user_data = new coroutine_user_data { env, this };
    mco_result res = mco_create(&data()->coroutine, &desc);
    assert(res == MCO_SUCCESS);
    data()->start_of_stack = (void *)((uintptr_t)data()->coroutine->stack_base + data()->coroutine->stack_size);
    data()->end_of_stack = (void *)((uintptr_t)data()->start_of_stack - STACK_SIZE);

#ifdef __SANITIZE_ADDRESS__
    data()->asan_stack_base = data()->start_of_stack;
    data()->asan_stack_size = STACK_SIZE;
#endif

    return this;
}

NO_SANITIZE_ADDRESS Value FiberObject::resume(Env *env, Args args) {
    if (data()->thread != ThreadObject::current())
        env->raise("FiberError", "fiber called across threads");
    if (data()->status == Status::Terminated)
        env->raise("FiberError", "dead fiber called");
    if (data()->previous_fiber)
        env->raise("FiberError", "attempt to resume the current fiber");
    if (this == FiberObject::main())
        env->raise("FiberError", "attempt to resume a resuming fiber");

    auto suspending_fiber = data()->previous_fiber = current();

    // RESUME START SWITCH
    START_SWITCH_FIBER(suspending_fiber, this);

    {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        set_args(args.size(), args.data());
        ThreadObject::current()->m_current_fiber = this;
        tl_current_arg_stack = &data()->args_stack;
        ThreadObject::current()->set_start_of_stack(data()->start_of_stack);
        void *dummy;
        suspending_fiber->data()->end_of_stack = &dummy;
    }

    auto res = mco_resume(data()->coroutine);
    assert(res == MCO_SUCCESS);

    auto new_current = FiberObject::current();

    // YIELD FINISH SWITCH
    FINISH_SWITCH_FIBER(this, new_current);

    if (data()->error)
        env->raise_exception(data()->error);

    auto fiber_args = new_current->args();
    if (fiber_args.size() == 0) {
        return Value::nil();
    } else if (fiber_args.size() == 1) {
        return fiber_args.at(0);
    } else {
        return ArrayObject::create(fiber_args.size(), fiber_args.data());
    }
}

NO_SANITIZE_ADDRESS Value FiberObject::yield(Env *env, Args args) {
    auto current_fiber = FiberObject::current();
    auto previous_fiber = current_fiber->data()->previous_fiber;
    if (!previous_fiber)
        env->raise("FiberError", "can't yield from root fiber");

    {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        current_fiber->set_status(Status::Suspended);
        void *dummy;
        current_fiber->data()->end_of_stack = &dummy;
        current_fiber->swap_to_previous(env, args.size(), args.data());
    }

    // YIELD START SWITCH
    START_SWITCH_FIBER(current_fiber, previous_fiber);

    mco_yield(mco_running());

    auto new_current = FiberObject::current();

    // RESUME FINISH SWITCH
    FINISH_SWITCH_FIBER(new_current->previous_fiber(), new_current);

    auto fiber_args = new_current->args();
    if (fiber_args.size() == 0) {
        return Value::nil();
    } else if (fiber_args.size() == 1) {
        return fiber_args.at(0);
    } else {
        return ArrayObject::create(fiber_args.size(), fiber_args.data());
    }
}

void FiberObject::swap_to_previous(Env *env, size_t arg_size, Value *arg_data) {
    assert(data()->previous_fiber);
    auto new_current = data()->previous_fiber;
    {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        new_current->set_args(arg_size, arg_data);
        ThreadObject::current()->m_current_fiber = new_current;
        tl_current_arg_stack = &new_current->data()->args_stack;
        ThreadObject::current()->set_start_of_stack(new_current->start_of_stack());
    }
    data()->previous_fiber = nullptr;
}

extern "C" Rust::Status nat_rust_trace_fiber_match_scopes(const Rust::FiberMatchScopes *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_trace_array_storage(const ArrayStorage *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

void FiberObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    for (auto arg : data()->args)
        visitor.visit(arg);
    visitor.visit(data()->previous_fiber);
    visitor.visit(data()->error);
    visitor.visit(data()->block);
    visitor.visit(data()->attributes.storage);
    visitor.visit(data()->thread);
    visitor.visit(data()->thread_storage);
    std::exception_ptr exception;
    uint64_t payload = 0;
    const auto args_status = nat_rust_trace_array_storage(&data()->args_stack, &visitor, &exception, &payload);
    Rust::unwrap(args_status, payload, exception);
    const auto status = nat_rust_trace_fiber_match_scopes(&data()->match_scopes, &visitor, &exception, &payload);
    Rust::unwrap(status, payload, exception);
    visit_children_from_stack(visitor);
}

NO_SANITIZE_ADDRESS void FiberObject::visit_children_from_stack(Visitor &visitor) const {
    // If this Fiber is the currently active Fiber for its parent Thread,
    // then the Thread#visit_children_from_stack method will walk this Fiber's stack,
    // and we can bail out here.
    if (data()->thread && this == data()->thread->current_fiber())
        return;

    // If the fiber is finished, we don't care about the stack any more.
    if (data()->status == Status::Terminated)
        return;

#ifdef __SANITIZE_ADDRESS__
    Heap::the().scan_memory(visitor, data()->end_of_stack, data()->start_of_stack, [&](Cell *potential_cell) {
        visit_children_from_asan_fake_stack(visitor, potential_cell);
    });
#else
    Heap::the().scan_memory(visitor, data()->end_of_stack, data()->start_of_stack);
#endif
}

#ifdef __SANITIZE_ADDRESS__
NO_SANITIZE_ADDRESS void FiberObject::visit_children_from_asan_fake_stack(Visitor &visitor, Cell *potential_cell) const {
    void *begin = nullptr;
    void *end = nullptr;
    void *real_stack = __asan_addr_is_in_fake_stack(data()->asan_fake_stack_start, potential_cell, &begin, &end);

    if (!real_stack) return;

    Heap::the().scan_memory(visitor, begin, end);
}
#else
void FiberObject::visit_children_from_asan_fake_stack(Visitor &visitor, Cell *potential_cell) const { }
#endif

void FiberObject::set_args(size_t arg_size, Value *arg_data) {
    data()->args.clear();
    for (size_t i = 0; i < arg_size; ++i) {
        data()->args.push(arg_data[i]);
    }
}

HashObject *FiberObject::ensure_thread_storage() {
    if (!data()->thread_storage)
        data()->thread_storage = HashObject::create();
    return data()->thread_storage;
}
}

extern "C" {

void fiber_wrapper_func(mco_coro *co) {
    auto user_data = (coroutine_user_data *)co->user_data;
    auto env = user_data->env;
    auto fiber = user_data->fiber;
    auto previous_fiber = fiber->previous_fiber();
    (void)previous_fiber;

    // RESUME FINISH SWITCH
    FINISH_SWITCH_FIBER(previous_fiber, fiber);

    {
        std::lock_guard<std::recursive_mutex> lock(Natalie::g_gc_recursive_mutex);
        Natalie::ThreadObject::current()->set_start_of_stack(fiber->start_of_stack());
#ifdef __SANITIZE_ADDRESS__
        fiber->set_asan_fake_stack_start(__asan_get_current_fake_stack());
#endif
        fiber->set_status(Natalie::FiberObject::Status::Resumed);
    }

    assert(fiber->block());
    Natalie::Value return_arg;
    bool reraise = false;

    try {
        // NOTE: we cannot pass the env from this fiber (stack) across to another fiber (stack),
        // because doing so can cause unexpected results when env->caller() is used. (Since that
        // calling Env might have been overwritten in the other stack.)
        // That means a backtrace built from inside the fiber will end abruptly.
        // But that seems to be what Ruby does too.
        Natalie::Env e {};

        return_arg = fiber->block()->run(&e, Natalie::Args(fiber->args().size(), fiber->args().data()), nullptr);
    } catch (Natalie::ExceptionObject *exception) {
        fiber->set_error(exception);
        reraise = true;
    }

    {
        std::lock_guard<std::recursive_mutex> lock(Natalie::g_gc_recursive_mutex);
        fiber->set_status(Natalie::FiberObject::Status::Terminated);
        fiber->set_end_of_stack(&fiber);
    }

    if (reraise) {
        fiber->swap_to_previous(env, 0, nullptr);
    } else {
        fiber->swap_to_previous(env, 1, &return_arg);
    }

    // YIELD START SWITCH (FINAL IMPLICIT YIELD)
    //__sanitizer_start_switch_fiber(nullptr, previous_fiber->start_of_stack(), previous_fiber->stack_size());
    START_SWITCH_FIBER_FINAL(previous_fiber);
}
}

namespace Natalie {

extern "C" const RecursionFrame **nat_rust_fiber_recursion_slot() noexcept {
    return FiberObject::current()->recursion_slot();
}

extern "C" FiberAttributes *nat_rust_fiber_attributes(FiberObject *fiber) noexcept {
    return fiber->attributes();
}

// 0 = created, 1 = resumed, 2 = suspended, 3 = terminated.
extern "C" bool nat_rust_fiber_scheduler_is_relevant() noexcept {
    return FiberObject::scheduler_is_relevant();
}

extern "C" uint64_t nat_rust_fiber_scheduler() noexcept {
    return nat_llvm_pack(FiberObject::scheduler());
}

extern "C" void nat_rust_fiber_set_scheduler(uint64_t scheduler) noexcept {
    ThreadObject::current()->set_fiber_scheduler(nat_llvm_unpack(scheduler));
}

}
