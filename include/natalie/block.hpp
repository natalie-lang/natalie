#pragma once

#include "natalie/args.hpp"
#include "natalie/env.hpp"
#include "natalie/forward.hpp"
#include "tm/owned_ptr.hpp"
#include <cstddef>
#include <exception>

namespace Natalie {

extern "C" const void *nat_rust_block_references(const Block *) noexcept;

class Block : public Cell {
    friend ProcObject;

public:
    enum class BlockType {
        Proc,
        Lambda,
        MethodProc // Method#to_proc: lambda semantics with a bound receiver
    };

    using CheckedFn = CheckedMethodFnPtr;

    static Block *create(Env &env, Value self, MethodFnPtr fn, int arity, bool has_return = false, BlockType type = BlockType::Proc, const ParamDescriptor *parameters = nullptr, CheckedFn checked_fn = nullptr) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new Block(env, self, fn, arity, has_return, type, parameters, checked_fn);
    }

    static Block *create(Env &env, Value self, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, bool has_return = false, BlockType type = BlockType::Proc, const ParamDescriptor *parameters = nullptr) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new Block(env, self, lexical_scope, fn, arity, has_return, type, parameters);
    }

    static Block *create(TM::OwnedPtr<Env> &&env, Value self, MethodFnPtr fn, int arity, bool has_return = false, BlockType type = BlockType::Proc, const ParamDescriptor *parameters = nullptr, CheckedFn checked_fn = nullptr) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new Block(std::move(env), self, fn, arity, has_return, type, parameters, checked_fn);
    }

    ~Block() override;

    Block(const Block &) = delete;
    Block &operator=(const Block &) = delete;

    Value run(Env *env, Args &&args = {}, Block *block = nullptr);
    Rust::Status run_checked(Env *, Args &&, Block *, std::exception_ptr *, uint64_t *);
    Rust::Status run_checked(Env *, Args &&, Block *, std::exception_ptr *, uint64_t *, Optional<Value> receiver);

    int arity() const { return m_arity; }
    const ParamDescriptor *parameters() const { return m_parameters; }

    bool has_return() const { return m_has_return; }

    Env *env() const;

    void set_type(BlockType type) { m_type = type; }
    bool is_lambda() const { return m_type == BlockType::Lambda || m_type == BlockType::MethodProc; }
    bool is_from_method() const { return m_type == BlockType::MethodProc; }

    Env *calling_env() const;
    void set_calling_env(Env *env);
    void clear_calling_env() { set_calling_env(nullptr); }

    void set_self(Value self);
    Value self() const;

    LexicalScope *lexical_scope() const { return env()->lexical_scope(); }

    void copy_fn_pointer_to_method(Method *);

    void visit_children(Visitor &visitor) const override final;

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<Block {h} fn={h}>", this, reinterpret_cast<void *>(m_fn));
    }

private:
    friend const void *nat_rust_block_references(const Block *) noexcept;

    Block(Value self, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters, CheckedFn checked_fn);
    Block(Env &env, Value self, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters, CheckedFn checked_fn);
    Block(Env &env, Value self, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters);
    Block(OwnedPtr<Env> &&env, Value self, MethodFnPtr fn, int arity, bool has_return, BlockType type, const ParamDescriptor *parameters, CheckedFn checked_fn);

    // Capacity and alignment are checked by BlockReferences in Rust.
    alignas(8) std::byte m_references[24];
    MethodFnPtr m_fn;
    CheckedFn m_checked_fn { nullptr };
    int m_arity { 0 };
    bool m_has_return { false };
    BlockType m_type { BlockType::Proc };
    const ParamDescriptor *m_parameters { nullptr };
};

}
