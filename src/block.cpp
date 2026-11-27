#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

using BlockCallback = Rust::Status (*)(void *, uint64_t receiver, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_run_block(const void *, void *, FiberObject *, BlockCallback, uint64_t receiver, bool has_receiver, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_init_block_references(void *, uint64_t receiver) noexcept;
extern "C" Env *nat_rust_block_env(const void *) noexcept;
extern "C" void nat_rust_set_block_env(void *, Env *) noexcept;
extern "C" Env *nat_rust_block_calling_env(const void *) noexcept;
extern "C" void nat_rust_set_block_calling_env(void *, Env *) noexcept;
extern "C" uint64_t nat_rust_block_receiver(const void *) noexcept;
extern "C" void nat_rust_set_block_receiver(void *, uint64_t) noexcept;

extern "C" void *nat_rust_allocate_block() noexcept;

Block *Block::allocate(Value self, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters, CheckedFn checked_fn) {
    auto *block = static_cast<Block *>(nat_rust_allocate_block());
    auto *data = block->data();
    data->fn = fn;
    data->checked_fn = checked_fn;
    data->arity = arity;
    data->has_return = has_return;
    data->type = type;
    data->parameters = parameters;
    nat_rust_init_block_references(data->references, nat_llvm_pack(self));
    return block;
}

void Block::capture_env(Env &env) {
    auto *captured = Env::create(env);
    env.share_match_scope(captured);
    nat_rust_set_block_env(data()->references, captured);
}

void Block::adopt_env(Env *env) {
    nat_rust_set_block_env(data()->references, env);
}

Env *Block::env() const {
    return nat_rust_block_env(data()->references);
}

Env *Block::calling_env() const {
    return nat_rust_block_calling_env(data()->references);
}

void Block::set_calling_env(Env *env) {
    nat_rust_set_block_calling_env(data()->references, env);
}

Value Block::self() const {
    return nat_llvm_unpack(nat_rust_block_receiver(data()->references));
}

void Block::set_self(Value self) {
    nat_rust_set_block_receiver(data()->references, nat_llvm_pack(self));
}

extern "C" bool nat_rust_take_block_redo(FiberObject *fiber) noexcept {
    return fiber->check_redo_flag_and_clear();
}

Value Block::run(Env *env, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = run_checked(env, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status Block::run_checked(Env *env, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) {
    return run_checked(env, std::move(args), block, native_exception, payload, {});
}

extern "C" Rust::Status nat_rust_run_block_checked(Block *, Env *, Args *, Block *, uint64_t receiver, bool has_receiver, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status Block::run_checked(Env *env, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload, Optional<Value> receiver) {
    return nat_rust_run_block_checked(this, env, &args, block, nat_llvm_pack(receiver.value_or(Value::nil())), receiver.has_value(), native_exception, payload);
}

}
