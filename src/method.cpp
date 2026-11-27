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

Method *Method::allocate() {
    return static_cast<Method *>(nat_rust_allocate_method());
}

Method *Method::create(const TM::String &name, ModuleObject *owner, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, int break_point, const char *file, size_t line, const ParamDescriptor *parameters, CheckedMethodFnPtr checked_fn) {
    assert(fn || checked_fn);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *method = allocate();
    auto *data = method->data();
    data->name.set_str(name);
    data->fn = fn;
    data->checked_fn = checked_fn;
    data->arity = arity;
    data->break_point = break_point;
    if (file)
        data->file.set_str(file);
    if (line) {
        data->line = line;
        data->has_line = true;
    }
    data->parameters = parameters;
    nat_rust_init_method_references(data->references, owner, lexical_scope, nullptr, nullptr);
    return method;
}

Method *Method::create(const TM::String &name, ModuleObject *owner, Block *block) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *method = allocate();
    auto *data = method->data();
    data->name.set_str(name);
    data->arity = block->arity();
    data->parameters = block->parameters();
    uint64_t bound_self = block->is_from_method() ? nat_llvm_pack(block->self()) : 0;
    nat_rust_init_method_references(data->references, owner, block->lexical_scope(), nullptr, block->is_from_method() ? &bound_self : nullptr);
    auto *closure = Env::create(*block->env());
    assert(closure);
    nat_rust_set_method_env(data->references, closure);
    block->copy_fn_pointer_to_method(method);

    if (block->has_return())
        data->break_point = -1;

    if (block->env()->file()) {
        data->file.set_str(block->env()->file());
        data->line = block->env()->line();
        data->has_line = true;
    }
    return method;
}

extern "C" void nat_rust_drop_method_strings(Method::Data *) noexcept;

Method::~Method() {
    nat_rust_drop_method_references(data()->references);
    nat_rust_drop_method_strings(data());
}

Method *Method::from_other(const TM::String &name, ModuleObject *owner, Method *other) {
    auto *method = create(name, owner, other->lexical_scope(), other->data()->fn, other->arity(), 0, nullptr, 0, nullptr, other->data()->checked_fn);
    auto *data = method->data();
    auto *source = other->data();
    nat_rust_copy_method_closure(data->references, source->references, other);
    if (source->file.bytes)
        data->file.set_str(source->file.c_str(), source->file.size());
    data->line = source->line;
    data->has_line = source->has_line;
    data->break_point = source->break_point;
    data->parameters = source->parameters;
    return method;
}

Env *Method::env() const {
    return nat_rust_method_env(data()->references);
}

ModuleObject *Method::owner() const {
    return nat_rust_method_owner(data()->references);
}

LexicalScope *Method::lexical_scope() const {
    return nat_rust_method_scope(data()->references);
}

Method *Method::original_method() const {
    return nat_rust_method_original(data()->references);
}

extern "C" void nat_rust_set_method_alias(void *) noexcept;
extern "C" bool nat_rust_method_references_alias(const void *) noexcept;

void Method::mark_alias() {
    nat_rust_set_method_alias(data()->references);
}

bool Method::is_alias() const {
    return nat_rust_method_references_alias(data()->references);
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
    auto status = nat_rust_trace_method_references(data()->references, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

struct MethodArity {
    size_t min;
    size_t max;
    bool rest;
    bool keywords;
};

extern "C" bool nat_rust_method_arity_matches(const ParamDescriptor *, size_t positional, size_t total, MethodArity *mismatch) noexcept;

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
    assert(data()->fn || data()->checked_fn);
    MethodInvocation invocation;
    nat_rust_read_method_invocation(data()->references, &invocation);

    // Bodies compiled as blocks do not enforce positional method arity.
    // Parameter descriptors retain the full bounds, including optional args.
    MethodArity arity;
    if (invocation.env && data()->parameters && !nat_rust_method_arity_matches(data()->parameters, args.size(false), args.size(), &arity)) {
        Vector<String> required_keywords;
        for (auto param = data()->parameters; param->kind != ParamKind::End; ++param) {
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
    auto call_fn = [&] { return with_calling_env([&] { return data()->fn(&e, self, std::move(args), block); }); };
    if (!data()->checked_fn && data()->break_point != -1 && data()->break_point <= 0)
        return call_fn();

    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = data()->checked_fn
        ? with_calling_env([&] { return data()->checked_fn(&e, self, std::move(args), block, &native_exception, &payload); })
        : Rust::capture([&] { return nat_llvm_pack(call_fn()); }, &native_exception, &payload);
    if (status != Rust::Status::Ok)
        status = nat_rust_finish_method(env, data()->break_point, status, &payload, data()->checked_fn ? exit : nullptr, &native_exception);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" const ParamDescriptor *nat_rust_method_descriptors(const Method *method) noexcept {
    return method->parameters();
}

extern "C" const ParamDescriptor *nat_rust_block_descriptors(const Block *block) noexcept {
    return block->parameters();
}

}
