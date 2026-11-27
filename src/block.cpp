#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

using BlockCallback = Rust::Status (*)(void *, uint64_t receiver, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_run_block(const void *, void *, FiberObject *, BlockCallback, uint64_t receiver, bool has_receiver, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_init_block_references(void *, uint64_t receiver) noexcept;
extern "C" void nat_rust_drop_block_references(void *) noexcept;
extern "C" Env *nat_rust_block_env(const void *) noexcept;
extern "C" void nat_rust_set_block_env(void *, Env *) noexcept;
extern "C" Env *nat_rust_block_calling_env(const void *) noexcept;
extern "C" void nat_rust_set_block_calling_env(void *, Env *) noexcept;
extern "C" uint64_t nat_rust_block_receiver(const void *) noexcept;
extern "C" void nat_rust_set_block_receiver(void *, uint64_t) noexcept;
extern "C" Rust::Status nat_rust_trace_block_references(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

Block::Block(Value self, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters, CheckedFn checked_fn)
    : Cell { CellKind::Block }
    , m_fn { fn }
    , m_checked_fn { checked_fn }
    , m_arity { arity }
    , m_has_return { has_return }
    , m_type { type }
    , m_parameters { parameters } {
    nat_rust_init_block_references(m_references, nat_llvm_pack(self));
}

Block::Block(Env &env, Value self, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters, CheckedFn checked_fn)
    : Block { self, fn, arity, has_return, type, parameters, checked_fn } {
    auto *captured = Env::create(env);
    env.share_match_scope(captured);
    nat_rust_set_block_env(m_references, captured);
}

Block::Block(Env &env, Value self, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters)
    : Block { env, self, fn, arity, has_return, type, parameters, nullptr } {
    this->env()->set_lexical_scope(lexical_scope);
}

Block::Block(OwnedPtr<Env> &&env, Value self, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters, CheckedFn checked_fn)
    : Block { self, fn, arity, has_return, type, parameters, checked_fn } {
    nat_rust_set_block_env(m_references, env.release());
}

Block::~Block() {
    nat_rust_drop_block_references(m_references);
}

Env *Block::env() const {
    return nat_rust_block_env(m_references);
}

Env *Block::calling_env() const {
    return nat_rust_block_calling_env(m_references);
}

void Block::set_calling_env(Env *env) {
    nat_rust_set_block_calling_env(m_references, env);
}

Value Block::self() const {
    return nat_llvm_unpack(nat_rust_block_receiver(m_references));
}

void Block::set_self(Value self) {
    nat_rust_set_block_receiver(m_references, nat_llvm_pack(self));
}

void Block::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_block_references(m_references, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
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

Rust::Status Block::run_checked(Env *env, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload, Optional<Value> receiver) {
    struct Invocation {
        Block *callee;
        Env *env;
        Args *args;
        Block *passed_block;
    };
    auto call = [](void *context, uint64_t receiver, std::exception_ptr *exception, uint64_t *result) noexcept {
        auto &invocation = *static_cast<Invocation *>(context);
        auto callee = invocation.callee;
        auto self = nat_llvm_unpack(receiver);
        if (callee->m_checked_fn)
            return callee->m_checked_fn(invocation.env, self, std::move(*invocation.args), invocation.passed_block, exception, result);

        return Rust::capture([&] { return nat_llvm_pack(callee->m_fn(invocation.env, self, std::move(*invocation.args), invocation.passed_block)); }, exception, result);
    };

    return Rust::capture_status([&] {
        auto *captured = this->env();
        Env invocation_env { captured };
        invocation_env.set_caller(env);
        invocation_env.set_this_block(this);
        invocation_env.set_lexical_scope(captured->lexical_scope());
        args.pop_empty_keyword_hash();
        Invocation invocation { this, &invocation_env, &args, block };
        return nat_rust_run_block(m_references, &invocation, FiberObject::current(), call, nat_llvm_pack(receiver.value_or(Value::nil())), receiver.has_value(), native_exception, payload);
    },
        native_exception, payload);
}

void Block::copy_fn_pointer_to_method(Method *method) {
    method->set_fn(m_fn, m_checked_fn);
}

extern "C" Rust::Status nat_rust_run_block_with_args(Env *env, uint64_t receiver, Args *args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return block->run_checked(env, std::move(*args), nullptr, native_exception, payload, nat_llvm_unpack(receiver));
}

extern "C" uint64_t nat_rust_block_self(Block *block) noexcept {
    return nat_llvm_pack(block->self());
}

// A block whose body is a Rust function. The function and one data value
// live in the block's closure.
using RustBlockBody = Rust::Status (*)(Env *, uint64_t self, uint64_t data, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status run_rust_block_body(Env *env, Value self, Args &&, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    auto *closure = env->outer();
    auto body = reinterpret_cast<RustBlockBody>(closure->var_get("body", 0).integer().to_nat_int_t());
    auto data = closure->var_get("data", 1);
    return body(env, nat_llvm_pack(self), nat_llvm_pack(data), native_exception, payload);
}

extern "C" Block *nat_rust_native_block(uint64_t self, RustBlockBody body, uint64_t data, int arity) noexcept {
    auto closure = Env::create();
    closure->var_set("body", 0, true, Value::integer(reinterpret_cast<nat_int_t>(body)));
    closure->var_set("data", 1, true, nat_llvm_unpack(data));
    return Block::create(*closure, nat_llvm_unpack(self), nullptr, arity, false, Block::BlockType::Proc, nullptr, run_rust_block_body);
}

}
