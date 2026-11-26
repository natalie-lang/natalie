#include "natalie/thread_group_object.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_thread_group_add(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value ThreadGroupObject::add(Env *env, Value value) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_thread_group_add(env, nat_llvm_pack(this), nat_llvm_pack(value), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

void ThreadGroupObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    visitor.visit(m_default);
    visitor.visit(nat_llvm_unpack(m_state.threads));
}

void ThreadGroupObject::initialize_default() {
    assert(!m_default);
    m_default = new ThreadGroupObject {};
}

extern "C" ThreadGroupObject::State *nat_rust_thread_group_state(ThreadGroupObject *group) noexcept {
    return group->state();
}

extern "C" uint64_t nat_rust_thread_group_of(ThreadObject *thread) noexcept {
    auto *group = thread->group();
    return group ? nat_llvm_pack(group) : NIL_VALUE;
}

extern "C" void nat_rust_thread_set_group(ThreadObject *thread, ThreadGroupObject *group) noexcept {
    thread->set_group(group);
}

}
