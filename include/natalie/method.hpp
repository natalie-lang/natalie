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
#include "natalie/string_buffer.hpp"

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

extern "C" void *nat_rust_allocate_method() noexcept;
extern "C" void nat_rust_drop_method_references(void *) noexcept;

// A handle for Method cells, which src/method.rs allocates and lays out.
class Method : public Cell {
public:
    // Keep in sync with MethodData in src/method.rs.
    struct Data {
        StringBuffer name;
        alignas(8) std::byte references[56];
        MethodFnPtr fn;
        Block::CheckedFn checked_fn;
        int arity;
        int break_point;
        StringBuffer file;
        size_t line;
        bool has_line;
        const ParamDescriptor *parameters;
    };

    static Method *create(const TM::String &name, ModuleObject *owner, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, int break_point = 0, const char *file = nullptr, size_t line = 0, const ParamDescriptor *parameters = nullptr, CheckedMethodFnPtr checked_fn = nullptr);
    static Method *create(const TM::String &name, ModuleObject *owner, Block *block);
    static Method *from_other(const TM::String &name, ModuleObject *owner, Method *other);

    ~Method();
    Method(const Method &) = delete;
    Method &operator=(const Method &) = delete;

    MethodFnPtr fn() { return data()->fn; }
    Block::CheckedFn checked_fn() const { return data()->checked_fn; }
    void set_fn(MethodFnPtr fn, Block::CheckedFn checked_fn = nullptr) {
        data()->fn = fn;
        data()->checked_fn = checked_fn;
    }

    Env *env() const;

    Value call(Env *env, Value self, Args &&args, Block *block, Rust::CheckedExit *exit = nullptr) const;

    String name() const { return data()->name.to_string(); }
    ModuleObject *owner() const;
    LexicalScope *lexical_scope() const;
    String original_name() const;
    Method *original_method() const;
    void mark_alias();
    bool is_alias() const;

    int arity() const { return data()->arity; }
    const ParamDescriptor *parameters() const { return data()->parameters; }

    // The source file, or null when the method has none.
    const char *file() const { return data()->file.bytes; }
    Optional<size_t> line() const { return data()->has_line ? Optional<size_t>(data()->line) : Optional<size_t>(); }

    void visit_children(Visitor &visitor) const;

    TM::String dbg_inspect(int indent = 0) const {
        auto fn = data()->fn ? reinterpret_cast<void *>(data()->fn) : reinterpret_cast<void *>(data()->checked_fn);
        return TM::String::format("<Method {h} name=\"{}\" fn={h}>", this, name(), fn);
    }

private:
    Method() = delete;
    Data *data() const { return reinterpret_cast<Data *>(reinterpret_cast<uintptr_t>(this) + 8); }
    static Method *allocate();
};
}
