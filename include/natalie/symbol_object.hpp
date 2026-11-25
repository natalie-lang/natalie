#pragma once

#include <assert.h>

#include "natalie/class_object.hpp"
#include "natalie/ctype.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/rust_runtime.hpp"
#include "natalie/string_object.hpp"

namespace Natalie {

// Keep this C ABI enum in sync with NameType in src/symbol_object.rs.
enum class SymbolNameType : uint8_t {
    Local, // foo, _bar, föö
    Const, // Foo
    Global, // $foo, $0, $!, $-w
    IVar, // @foo
    CVar, // @@foo
    AttrSet, // foo=
    Junk, // foo?, foo!, and operator names (==, <<, []=, ...)
    Invalid, // anything that can't be written as a bare symbol literal
};

extern "C" Rust::Status nat_rust_create_interned_symbol(const char *, size_t, EncodingObject *, SymbolNameType, const char **, std::exception_ptr *, uint64_t *) noexcept;

class SymbolObject : public Object {
public:
    static SymbolObject *intern(const char *, size_t, EncodingObject * = nullptr);
    static SymbolObject *intern(const String &, EncodingObject * = nullptr);

    static ArrayObject *all_symbols(Env *);
    StringObject *to_s(Env *);
    SymbolObject *to_sym(Env *env) { return this; }
    StringObject *inspect(Env *);
    SymbolObject *succ(Env *);
    SymbolObject *upcase(Env *);
    SymbolObject *downcase(Env *);
    SymbolObject *swapcase(Env *);
    SymbolObject *capitalize(Env *);
    Value casecmp(Env *, Value);
    Value is_casecmp(Env *, Value);

    virtual ProcObject *to_proc(Env *) override;

    static Rust::Status to_proc_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    Value cmp(Env *, Value);

    using NameType = SymbolNameType;

    NameType name_type() const { return m_type; }

    bool is_local_name() const { return m_type == NameType::Local; }
    bool is_constant_name() const { return m_type == NameType::Const; }
    bool is_global_name() const { return m_type == NameType::Global; }
    bool is_ivar_name() const { return m_type == NameType::IVar; }
    bool is_cvar_name() const { return m_type == NameType::CVar; }
    bool is_invalid_name() const { return m_type == NameType::Invalid; }

    bool is_empty();

    bool end_with(Env *, Args &&);
    bool start_with(Env *, Args &&);

    static Rust::Status eqtilde_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status has_match_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status match_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value length(Env *);
    Value name(Env *) const;
    static Rust::Status ref_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    const String &string() const { return m_name; }
    EncodingObject *encoding(Env *env) const { return m_encoding; }

    virtual String dbg_inspect(int indent = 0) const override;

    virtual void visit_children(Visitor &visitor) const override {
        Object::visit_children(visitor);
        visitor.visit(m_string);
        visitor.visit(m_encoding);
    }

    virtual bool is_collectible() override {
        return false;
    }

    static void visit_all_symbols(Visitor &);

private:
    friend Rust::Status nat_rust_create_interned_symbol(const char *, size_t, EncodingObject *, NameType, const char **, std::exception_ptr *, uint64_t *) noexcept;

    SymbolObject(String name, EncodingObject *encoding, NameType type)
        : Object { Object::Type::Symbol, GlobalEnv::the()->Symbol() }
        , m_name { std::move(name) }
        , m_encoding { encoding }
        , m_type { type } {
        // Bootstrap interns names before the encoding registry is populated.
        if (m_encoding == nullptr) m_encoding = EncodingObject::default_internal();
        if (m_encoding == nullptr) m_encoding = EncodingObject::default_external();
        freeze();
    }

    const TM::String m_name {};

    mutable StringObject *m_string = nullptr;
    EncodingObject *m_encoding = nullptr;
    const NameType m_type;
};

[[nodiscard]] __attribute__((always_inline)) inline SymbolObject *operator""_s(const char *cstring, size_t length) {
    return SymbolObject::intern({ cstring, length });
}

}
