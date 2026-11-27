#pragma once

#include "natalie/args.hpp"
#include "natalie/env.hpp"
#include "natalie/forward.hpp"
#include "tm/owned_ptr.hpp"
#include <cstddef>
#include <exception>

namespace Natalie {

class Block : public Cell {
    friend struct ObjectLayout;

public:
    enum class BlockType : uint8_t {
        Proc,
        Lambda,
        MethodProc // Method#to_proc: lambda semantics with a bound receiver
    };

    using CheckedFn = CheckedMethodFnPtr;

    static Block *create(Env &env, Value self, MethodFnPtr fn, int arity, bool has_return = false, BlockType type = BlockType::Proc, const ParamDescriptor *parameters = nullptr, CheckedFn checked_fn = nullptr) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto *block = allocate(self, fn, arity, has_return, type, parameters, checked_fn);
        block->capture_env(env);
        return block;
    }

    static Block *create(Env &env, Value self, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, bool has_return = false, BlockType type = BlockType::Proc, const ParamDescriptor *parameters = nullptr) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto *block = allocate(self, fn, arity, has_return, type, parameters, nullptr);
        block->capture_env(env);
        block->env()->set_lexical_scope(lexical_scope);
        return block;
    }

    static Block *create(TM::OwnedPtr<Env> &&env, Value self, MethodFnPtr fn, int arity, bool has_return = false, BlockType type = BlockType::Proc, const ParamDescriptor *parameters = nullptr, CheckedFn checked_fn = nullptr) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto *block = allocate(self, fn, arity, has_return, type, parameters, checked_fn);
        block->adopt_env(env.release());
        return block;
    }

    ~Block();

    Block(const Block &) = delete;
    Block &operator=(const Block &) = delete;

    Value run(Env *env, Args &&args = {}, Block *block = nullptr);
    Rust::Status run_checked(Env *, Args &&, Block *, std::exception_ptr *, uint64_t *);
    Rust::Status run_checked(Env *, Args &&, Block *, std::exception_ptr *, uint64_t *, Optional<Value> receiver);

    int arity() const { return data()->arity; }
    const ParamDescriptor *parameters() const { return data()->parameters; }

    bool has_return() const { return data()->has_return; }

    Env *env() const;

    void set_type(BlockType type) { data()->type = type; }
    bool is_lambda() const { return data()->type == BlockType::Lambda || data()->type == BlockType::MethodProc; }
    bool is_from_method() const { return data()->type == BlockType::MethodProc; }

    Env *calling_env() const;
    void set_calling_env(Env *env);
    void clear_calling_env() { set_calling_env(nullptr); }

    void set_self(Value self);
    Value self() const;

    LexicalScope *lexical_scope() const { return env()->lexical_scope(); }

    void copy_fn_pointer_to_method(Method *);

    void visit_children(Visitor &visitor) const;

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<Block {h} fn={h}>", this, reinterpret_cast<void *>(data()->fn));
    }

    // Keep in sync with BlockData in src/block.rs.
    struct Data {
        alignas(8) std::byte references[24];
        MethodFnPtr fn;
        CheckedFn checked_fn;
        int arity;
        bool has_return;
        BlockType type;
        const ParamDescriptor *parameters;
    };

private:
    Block() = delete;
    static Block *allocate(Value self, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters, CheckedFn checked_fn);
    void capture_env(Env &env);
    void adopt_env(Env *env);
    Data *data() const { return reinterpret_cast<Data *>(reinterpret_cast<uintptr_t>(this) + 8); }
};

}
