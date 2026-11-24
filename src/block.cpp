#include <stdarg.h>

#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

void Block::prepare_run(Env &invocation, Env *caller, Args &args) {
    invocation.set_caller(caller);
    invocation.set_this_block(this);
    invocation.set_lexical_scope(m_env->lexical_scope());
    args.pop_empty_keyword_hash();
}

Value Block::run(Env *env, Args &&args, Block *block) {
    Env e { m_env };
    prepare_run(e, env, args);
    auto fiber = Natalie::FiberObject::current();
    Value result;
    do {
        result = m_fn(&e, m_self, std::move(args), block);
    } while (fiber->check_redo_flag_and_clear());
    return result;
}

Rust::Status Block::run_checked(Env *env, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) {
    if (!m_checked_fn)
        return Rust::capture([&] { return nat_llvm_pack(run(env, std::move(args), block)); }, native_exception, payload);

    Env e { m_env };
    prepare_run(e, env, args);
    auto fiber = FiberObject::current();
    Rust::Status status;
    do {
        status = m_checked_fn(&e, m_self, std::move(args), block, native_exception, payload);
    } while (status == Rust::Status::Ok && fiber->check_redo_flag_and_clear());
    return status;
}

void Block::copy_fn_pointer_to_method(Method *method) {
    method->set_fn(m_fn, m_checked_fn);
}

}
