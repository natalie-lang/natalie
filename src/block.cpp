#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

using BlockCallback = Rust::Status (*)(void *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_run_block(void *, FiberObject *, BlockCallback, std::exception_ptr *, uint64_t *) noexcept;

extern "C" bool nat_rust_take_block_redo(FiberObject *fiber) noexcept {
    return fiber->check_redo_flag_and_clear();
}

void Block::prepare_run(Env &invocation, Env *caller, Args &args) {
    invocation.set_caller(caller);
    invocation.set_this_block(this);
    invocation.set_lexical_scope(m_env->lexical_scope());
    args.pop_empty_keyword_hash();
}

Value Block::run(Env *env, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = run_checked(env, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status Block::run_checked(Env *env, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) {
    struct Invocation {
        Block *callee;
        Env *env;
        Args *args;
        Block *passed_block;
    };
    auto call = [](void *context, std::exception_ptr *exception, uint64_t *result) noexcept {
        auto &invocation = *static_cast<Invocation *>(context);
        auto callee = invocation.callee;
        if (callee->m_checked_fn)
            return callee->m_checked_fn(invocation.env, callee->m_self, std::move(*invocation.args), invocation.passed_block, exception, result);

        return Rust::capture([&] { return nat_llvm_pack(callee->m_fn(invocation.env, callee->m_self, std::move(*invocation.args), invocation.passed_block)); }, exception, result);
    };

    return Rust::capture_status([&] {
        Env invocation_env { m_env };
        prepare_run(invocation_env, env, args);
        Invocation invocation { this, &invocation_env, &args, block };
        return nat_rust_run_block(&invocation, FiberObject::current(), call, native_exception, payload);
    },
        native_exception, payload);
}

void Block::copy_fn_pointer_to_method(Method *method) {
    method->set_fn(m_fn, m_checked_fn);
}

}
