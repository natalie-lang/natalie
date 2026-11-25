#pragma once

#include <cstddef>
#include <cstdint>

#include "natalie/block.hpp"
#include "natalie/env.hpp"
#include "natalie/forward.hpp"
#include "natalie/gc.hpp"
#include "natalie/lexical_scope.hpp"
#include "natalie/method_visibility.hpp"
#include "natalie/module_object.hpp"

namespace Natalie {

// Mirror of ParameterList::KINDS in Ruby. End terminates in-memory tables only.
enum class ParamKind : uint8_t {
    End = 0,
    Req,
    Opt,
    Rest,
    KeyReq,
    Key,
    KeyRest,
    NoKey,
    Block,
};

struct ParamDescriptor {
    ParamKind kind;
    const char *name; // nullptr for anonymous rest / block / nokey
};

ArrayObject *parameters_to_array(Env *env, const ParamDescriptor *params, int arity, bool as_proc = false);

class Method : public Cell {
public:
    Method(TM::String &&name, ModuleObject *owner, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, int break_point = 0, const char *file = nullptr, size_t line = 0, const ParamDescriptor *parameters = nullptr, CheckedMethodFnPtr checked_fn = nullptr);
    Method(TM::String &&name, ModuleObject *owner, Block *block);
    ~Method() override;

    Method(const Method &) = delete;
    Method &operator=(const Method &) = delete;

    Method(const TM::String &name, ModuleObject *owner, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, int break_point = 0, const char *file = nullptr, size_t line = 0, const ParamDescriptor *parameters = nullptr, CheckedMethodFnPtr checked_fn = nullptr)
        : Method(TM::String(name), owner, lexical_scope, fn, arity, break_point, file, line, parameters, checked_fn) { }

    Method(const TM::String &name, ModuleObject *owner, Block *block)
        : Method(TM::String(name), owner, block) { }

    static Method *from_other(const TM::String &name, ModuleObject *owner, Method *other);

    MethodFnPtr fn() { return m_fn; }
    Block::CheckedFn checked_fn() const { return m_checked_fn; }
    void set_fn(MethodFnPtr fn, Block::CheckedFn checked_fn = nullptr) {
        m_fn = fn;
        m_checked_fn = checked_fn;
    }

    bool has_env() const { return env() != nullptr; }
    Env *env() const;

    Value call(Env *env, Value self, Args &&args, Block *block, Rust::CheckedExit *exit = nullptr) const;

    String name() const { return m_name; }
    ModuleObject *owner() const;
    LexicalScope *lexical_scope() const;

    String original_name() const;
    Method *original_method() const;
    void mark_alias();
    bool is_alias() const;

    int arity() const { return m_arity; }

    const ParamDescriptor *parameters() const { return m_parameters; }
    ArrayObject *parameters_array(Env *env) const;

    const Optional<String> &get_file() const { return m_file; }
    const Optional<size_t> &get_line() const { return m_line; }

    void visit_children(Visitor &visitor) const override final;

    virtual TM::String dbg_inspect(int indent = 0) const override {
        auto fn = m_fn ? reinterpret_cast<void *>(m_fn) : reinterpret_cast<void *>(m_checked_fn);
        return TM::String::format("<Method {h} name=\"{}\" fn={h}>", this, m_name, fn);
    }

private:
    String m_name {};
    // Capacity and alignment are checked by MethodReferences in Rust.
    alignas(8) std::byte m_references[56];
    MethodFnPtr m_fn;
    Block::CheckedFn m_checked_fn { nullptr };
    int m_arity { 0 };
    int m_break_point { 0 };
    Optional<String> m_file {};
    Optional<size_t> m_line {};
    const ParamDescriptor *m_parameters { nullptr };
};
}
