#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

struct MethodInvocation {
    Env *env;
    LexicalScope *scope;
    uint64_t bound_self;
    bool has_bound_self;
};

extern "C" void nat_rust_init_method_references(void *, ModuleObject *, LexicalScope *, Env *, const uint64_t *) noexcept;
extern "C" void nat_rust_copy_method_closure(void *, const void *, Method *) noexcept;
extern "C" void nat_rust_set_method_env(void *, Env *) noexcept;
extern "C" void nat_rust_drop_method_references(void *) noexcept;
extern "C" void nat_rust_read_method_invocation(const void *, MethodInvocation *) noexcept;
extern "C" Env *nat_rust_method_env(const void *) noexcept;
extern "C" ModuleObject *nat_rust_method_owner(const void *) noexcept;
extern "C" LexicalScope *nat_rust_method_scope(const void *) noexcept;
extern "C" Method *nat_rust_method_original(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_method_references(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

Method::Method(TM::String &&name, ModuleObject *owner, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, int break_point, const char *file, size_t line, const ParamDescriptor *parameters, CheckedMethodFnPtr checked_fn)
    : m_name { std::move(name) }
    , m_fn { fn }
    , m_checked_fn { checked_fn }
    , m_arity { arity }
    , m_break_point { break_point }
    , m_file { file ? Optional<String>(file) : Optional<String>() }
    , m_line { line ? Optional<size_t>(line) : Optional<size_t>() }
    , m_parameters { parameters } {
    assert(fn || checked_fn);
    nat_rust_init_method_references(m_references, owner, lexical_scope, nullptr, nullptr);
}

Method::Method(TM::String &&name, ModuleObject *owner, Block *block)
    : m_name { std::move(name) }
    , m_arity { block->arity() }
    , m_parameters { block->parameters() } {
    uint64_t bound_self = block->is_from_method() ? nat_llvm_pack(block->self()) : 0;
    nat_rust_init_method_references(m_references, owner, block->lexical_scope(), nullptr, block->is_from_method() ? &bound_self : nullptr);
    auto *closure = Env::create(*block->env());
    assert(closure);
    nat_rust_set_method_env(m_references, closure);
    block->copy_fn_pointer_to_method(this);

    if (block->has_return())
        m_break_point = -1;

    if (block->env()->file()) {
        m_file = block->env()->file();
        m_line = block->env()->line();
    }
}

Method::~Method() {
    nat_rust_drop_method_references(m_references);
}

Method *Method::from_other(const TM::String &name, ModuleObject *owner, Method *other) {
    auto *method = new Method { name, owner, other->lexical_scope(), other->m_fn, other->arity(), 0, nullptr, 0, nullptr, other->m_checked_fn };
    nat_rust_copy_method_closure(method->m_references, other->m_references, other);
    method->m_file = other->m_file;
    method->m_line = other->m_line;
    method->m_break_point = other->m_break_point;
    method->m_parameters = other->m_parameters;
    return method;
}

Env *Method::env() const {
    return nat_rust_method_env(m_references);
}

ModuleObject *Method::owner() const {
    return nat_rust_method_owner(m_references);
}

LexicalScope *Method::lexical_scope() const {
    return nat_rust_method_scope(m_references);
}

Method *Method::original_method() const {
    return nat_rust_method_original(m_references);
}

extern "C" void nat_rust_set_method_alias(void *) noexcept;
extern "C" bool nat_rust_method_references_alias(const void *) noexcept;

void Method::mark_alias() {
    nat_rust_set_method_alias(m_references);
}

bool Method::is_alias() const {
    return nat_rust_method_references_alias(m_references);
}

extern "C" void nat_rust_mark_method_alias(Method *method) noexcept {
    method->mark_alias();
}

extern "C" bool nat_rust_method_is_alias(const Method *method) noexcept {
    return method->is_alias();
}

void Method::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_method_references(m_references, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

struct MethodArity {
    size_t min;
    size_t max;
    bool rest;
    bool keywords;
};

extern "C" bool nat_rust_method_arity_matches(const ParamDescriptor *, size_t positional, size_t total, MethodArity *mismatch) noexcept;
extern "C" Rust::Status nat_rust_method_parameters(const ParamDescriptor *, int arity, bool as_proc, ArrayObject *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_push_parameter(ArrayObject *array, const char *kind, const char *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto pair = ArrayObject::create();
        pair->push(SymbolObject::intern(kind));
        if (name)
            pair->push(SymbolObject::intern(name));
        array->push(pair);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_finish_method(Env *, int64_t, Rust::Status, uint64_t *, Rust::CheckedExit *, std::exception_ptr *) noexcept;
extern "C" const Method *nat_rust_root_method(const Method *) noexcept;

extern "C" const Method *nat_rust_original_method(const Method *method) noexcept {
    return method->original_method();
}

String Method::original_name() const {
    return nat_rust_root_method(this)->name();
}

extern "C" Rust::Status nat_rust_method_exit_value(Env *env, uint64_t exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(reinterpret_cast<ExceptionObject *>(exception)->send(env, "exit_value"_s)); }, native_exception, payload);
}

Value Method::call(Env *env, Value self, Args &&args, Block *block, Rust::CheckedExit *exit) const {
    assert(m_fn || m_checked_fn);
    MethodInvocation invocation;
    nat_rust_read_method_invocation(m_references, &invocation);

    // Bodies compiled as blocks do not enforce positional method arity.
    // Parameter descriptors retain the full bounds, including optional args.
    MethodArity arity;
    if (invocation.env && m_parameters && !nat_rust_method_arity_matches(m_parameters, args.size(false), args.size(), &arity)) {
        Vector<String> required_keywords;
        for (auto param = m_parameters; param->kind != ParamKind::End; ++param) {
            if (param->kind == ParamKind::KeyReq)
                required_keywords.push(String(param->name));
        }
        if (arity.rest)
            args.ensure_argc_at_least(env, arity.min, arity.keywords, required_keywords);
        else if (arity.min == arity.max)
            args.ensure_argc_is(env, arity.min, arity.keywords, required_keywords);
        else
            args.ensure_argc_between(env, arity.min, arity.max, arity.keywords, required_keywords);
    }

    Env e { invocation.env };
    e.set_caller(env);
    e.set_method(this);
    e.set_lexical_scope(invocation.scope);
    e.set_file(env->file());
    e.set_line(env->line());
    e.set_block(block);

    if (invocation.has_bound_self)
        self = nat_llvm_unpack(invocation.bound_self);

    auto with_calling_env = [&](auto invoke) {
        if (block && !block->calling_env()) {
            Defer clear_calling_env([&]() {
                block->clear_calling_env();
            });
            block->set_calling_env(env);
            return invoke();
        }
        return invoke();
    };
    auto call_fn = [&] { return with_calling_env([&] { return m_fn(&e, self, std::move(args), block); }); };
    if (!m_checked_fn && m_break_point != -1 && m_break_point <= 0)
        return call_fn();

    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = m_checked_fn
        ? with_calling_env([&] { return m_checked_fn(&e, self, std::move(args), block, &native_exception, &payload); })
        : Rust::capture([&] { return nat_llvm_pack(call_fn()); }, &native_exception, &payload);
    if (status != Rust::Status::Ok)
        status = nat_rust_finish_method(env, m_break_point, status, &payload, m_checked_fn ? exit : nullptr, &native_exception);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

ArrayObject *Method::parameters_array(Env *env) const {
    return parameters_to_array(env, m_parameters, m_arity);
}

ArrayObject *parameters_to_array(Env *env, const ParamDescriptor *params, int arity, bool as_proc) {
    auto array = ArrayObject::create();
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_method_parameters(params, arity, as_proc, array, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return array;
}
}
