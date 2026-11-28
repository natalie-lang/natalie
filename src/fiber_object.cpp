#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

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

thread_local ArrayStorage *tl_current_arg_stack = nullptr;

extern "C" ArrayStorage *nat_rust_current_arg_stack() noexcept {
    return tl_current_arg_stack;
}

extern "C" void nat_rust_set_current_arg_stack(ArrayStorage *stack) noexcept {
    tl_current_arg_stack = stack;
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

}

namespace Natalie {

extern "C" const RecursionFrame **nat_rust_fiber_recursion_slot() noexcept {
    return FiberObject::current()->recursion_slot();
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

extern "C" Rust::Status nat_rust_construct_fiber(uint64_t klass, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(FiberObject::create(nat_llvm_unpack(klass).as_class())); }, native_exception, payload);
}

}
