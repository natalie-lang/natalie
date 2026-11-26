#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "tm/owned_ptr.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_new_proc(Block *, int64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Block *nat_rust_proc_block(uint64_t) noexcept;
extern "C" void nat_rust_proc_set_block(uint64_t, Block *) noexcept;
extern "C" Rust::Status nat_rust_call_proc_object(Env *, uint64_t, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;

Value proc_new(Block *block, nat_int_t break_point) {
    assert(block);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_new_proc(block, break_point, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Block *proc_block(Value proc) {
    assert(proc.is_proc());
    return nat_rust_proc_block(nat_llvm_pack(proc));
}

Rust::Status proc_call_checked(Env *env, Value proc, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_call_proc_object(env, nat_llvm_pack(proc), &args, block, native_exception, payload);
}

Value proc_call(Env *env, Value proc, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = proc_call_checked(env, proc, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_proc_run_block(Env *env, Block *body, Args *args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return body->run_checked(env, std::move(*args), block, native_exception, payload);
}

// Proc#ruby2_keywords: wraps the block so a trailing keyword hash is passed
// on flagged as ruby2_keywords.
extern "C" Rust::Status nat_rust_proc_wrap_ruby2_keywords(Env *env, uint64_t proc_bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto block_wrapper = [](Env *env, Value self, Args &&args, Block *block) -> Value {
            auto kwargs = args.has_keyword_hash() ? args.pop_keyword_hash() : HashObject::create();
            auto new_args = args.to_array_for_block(env, 0, -1, true);
            if (!kwargs->is_empty())
                new_args->push(HashObject::ruby2_keywords_hash(env, kwargs));
            auto old_proc = env->outer()->var_get("old_block", 1);
            proc_block(old_proc)->set_self(self);
            return proc_call(env, old_proc, std::move(new_args), block);
        };

        auto proc = nat_llvm_unpack(proc_bits);
        OwnedPtr<Env> inner_env { Env::create(*env) };
        inner_env->var_set("old_block", 1, true, proc_new(proc_block(proc)));
        nat_rust_proc_set_block(proc_bits, Block::create(std::move(inner_env), proc, block_wrapper, -1));
        return proc_bits;
    },
        native_exception, payload);
}

struct BlockParts {
    const char *file;
    size_t line;
    uint64_t self;
    int32_t arity;
    bool lambda;
};

extern "C" void nat_rust_block_parts(Block *block, BlockParts *parts) noexcept {
    auto *env = block->env();
    *parts = {
        env ? env->file() : nullptr,
        env ? env->line() : 0,
        nat_llvm_pack(block->self()),
        static_cast<int32_t>(block->arity()),
        block->is_lambda(),
    };
}

extern "C" void nat_rust_block_make_lambda(Block *block) noexcept {
    block->set_type(Block::BlockType::Lambda);
}

}
