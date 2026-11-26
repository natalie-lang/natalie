#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "tm/owned_ptr.hpp"

namespace Natalie {

Value ProcObject::initialize(Env *env, Block *block) {
    m_block = block;
    return this;
}

Value ProcObject::call(Env *env, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = call_checked(env, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_call_proc(Env *, Block *, Args *, Block *, int64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_proc_run_block(Env *env, Block *body, Args *args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return body->run_checked(env, std::move(*args), block, native_exception, payload);
}

Rust::Status ProcObject::call_checked(Env *env, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    assert(m_block);
    auto target = is_lambda() ? m_break_point : 0;
    return nat_rust_call_proc(env, m_block, &args, block, target, native_exception, payload);
}

static Value compose_ltlt(Env *env, Value self, Args &&args, Block *block) {
    auto block_var = ProcObject::from_block_maybe(block);
    auto call = "call"_s;
    auto other_call_result = env->outer()->var_get("other", 0).send(env, call, std::move(args), to_block(env, block_var));
    return self.send(env, call, { other_call_result });
}

static Value compose_gtgt(Env *env, Value self, Args &&args, Block *block) {
    auto block_var = ProcObject::from_block_maybe(block);
    auto call = "call"_s;
    auto self_call_result = self.send(env, call, std::move(args), to_block(env, block_var));
    return env->outer()->var_get("other", 0).send(env, call, { self_call_result });
}

Value ProcObject::ltlt(Env *env, Value other) {
    if (!other.respond_to(env, "call"_s))
        env->raise("TypeError", "callable object is expected");

    env->var_set("other", 0, true, other);
    auto block = Block::create(*env, this, compose_ltlt, -1);
    if (other.is_proc() && other.as_proc()->is_lambda())
        block->set_type(Block::BlockType::Lambda);
    return ProcObject::create(block);
}

Value ProcObject::gtgt(Env *env, Value other) {
    if (!other.respond_to(env, "call"_s))
        env->raise("TypeError", "callable object is expected");

    env->var_set("other", 0, true, other);
    auto block = Block::create(*env, this, compose_gtgt, -1);
    if (is_lambda())
        block->set_type(Block::BlockType::Lambda);
    return ProcObject::create(block);
}

Value ProcObject::ruby2_keywords(Env *env) {
    auto block_wrapper = [](Env *env, Value self, Args &&args, Block *block) -> Value {
        auto kwargs = args.has_keyword_hash() ? args.pop_keyword_hash() : HashObject::create();
        auto new_args = args.to_array_for_block(env, 0, -1, true);
        if (!kwargs->is_empty())
            new_args->push(HashObject::ruby2_keywords_hash(env, kwargs));
        auto old_block = env->outer()->var_get("old_block", 1).as_proc();
        old_block->block()->set_self(self);
        return old_block->call(env, std::move(new_args), block);
    };

    OwnedPtr<Env> inner_env { Env::create(*env) };
    inner_env->var_set("old_block", 1, true, ProcObject::create(m_block));
    m_block = Block::create(std::move(inner_env), this, block_wrapper, -1);

    return this;
}

Value ProcObject::parameters(Env *env, Optional<Value> lambda_opt) {
    if (!m_block) return ArrayObject::create();
    bool as_proc = !is_lambda();
    if (lambda_opt) {
        auto v = lambda_opt.value();
        // Proc#parameters(lambda: nil) ignores the keyword entirely -- spec: see
        // spec/core/proc/parameters_spec.rb.
        if (!v.is_nil())
            as_proc = !v.is_truthy();
    }
    return parameters_to_array(env, m_block->parameters(), m_block->arity(), as_proc);
}

struct ProcParts {
    Block *block;
    int64_t break_point;
    const char *file;
    size_t line;
    uint64_t self;
    int32_t arity;
    bool lambda;
};

extern "C" void nat_rust_proc_parts(ProcObject *proc, ProcParts *parts) noexcept {
    auto *block = proc->block();
    auto *env = block ? block->env() : nullptr;
    *parts = {
        block,
        proc->break_point(),
        env ? env->file() : nullptr,
        env ? env->line() : 0,
        nat_llvm_pack(block ? block->self() : Value::nil()),
        static_cast<int32_t>(proc->arity()),
        block && block->is_lambda(),
    };
}

extern "C" Rust::Status nat_rust_proc_from_block(Block *block, bool lambda, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (lambda)
            block->set_type(Block::BlockType::Lambda);
        return nat_llvm_pack(ProcObject::create(block));
    },
        native_exception, payload);
}

}
