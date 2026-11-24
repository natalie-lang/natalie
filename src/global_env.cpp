#include "natalie.hpp"
#include "natalie/fiber_object.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

using Rust::GlobalVariables;
using Rust::LoadedFiles;
using Rust::Status;

extern "C" GlobalVariableInfo *nat_rust_global_info(const GlobalVariables *, SymbolObject *) noexcept;
extern "C" Status nat_rust_read_global(const GlobalVariables *, Env *, SymbolObject *, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Status nat_rust_write_global(GlobalVariables **, Env *, SymbolObject *, uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Status nat_rust_alias_global(GlobalVariables **, Env *, SymbolObject *, SymbolObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Status nat_rust_list_globals(const GlobalVariables *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Status nat_rust_visit_globals(const GlobalVariables *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_drop_globals(GlobalVariables *) noexcept;
extern "C" Status nat_rust_begin_require(LoadedFiles **, Env *, SymbolObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Status nat_rust_cancel_require(LoadedFiles *, Env *, SymbolObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Status nat_rust_visit_loaded_files(const LoadedFiles *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_drop_loaded_files(LoadedFiles *) noexcept;
extern "C" void nat_rust_register_literal_strings(StringObject **, size_t) noexcept;
extern "C" Status nat_rust_trace_literal_strings(Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Status nat_rust_create_global_info(SymbolObject *name, uint64_t value, bool present, bool readonly, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        Optional<Value> initial;
        if (present)
            initial = nat_llvm_unpack(value);
        return reinterpret_cast<uint64_t>(new GlobalVariableInfo { name, initial, readonly });
    },
        native_exception, payload);
}

extern "C" Status nat_rust_raise_global_readonly(Env *env, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Status {
        env->raise_name_error(name, "{} is a read-only variable", name->string());
    },
        native_exception, payload);
}

extern "C" Status nat_rust_loaded_features(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(env->global_get("$\""_s));
    },
        native_exception, payload);
}

extern "C" Status nat_rust_loaded_file_string(Env *env, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(name->to_s(env));
    },
        native_exception, payload);
}

extern "C" bool nat_rust_loaded_file_matches(SymbolObject *name, uint64_t bits) noexcept {
    auto entry = nat_llvm_unpack(bits);
    return entry.is_string() && entry.as_string()->string() == name->string();
}

GlobalEnv::~GlobalEnv() {
    nat_rust_drop_globals(m_global_variables);
    nat_rust_drop_loaded_files(m_files);
}

bool GlobalEnv::begin_require(Env *env, SymbolObject *name) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_begin_require(&m_files, env, name, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).is_truthy();
}

void GlobalEnv::cancel_require(Env *env, SymbolObject *name) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_cancel_require(m_files, env, name, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

static void validate_global_name(Env *env, SymbolObject *name) {
    if (!name->is_global_name())
        env->raise_name_error(name, "`{}' is not allowed as a global variable name", name->string());
}

static Value read_global(const GlobalVariables *table, Env *env, SymbolObject *name, bool defined) {
    validate_global_name(env, name);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_read_global(table, env, name, defined, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool GlobalEnv::global_defined(Env *env, SymbolObject *name) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return read_global(m_global_variables, env, name, true).is_truthy();
}

Value GlobalEnv::global_get(Env *env, SymbolObject *name) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return read_global(m_global_variables, env, name, false);
}

Value GlobalEnv::global_set(Env *env, SymbolObject *name, Optional<Value> value, bool readonly) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    validate_global_name(env, name);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_write_global(&m_global_variables, env, name, nat_llvm_pack(value.value_or(Value::nil())), value.has_value(), readonly, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value GlobalEnv::global_alias(Env *env, SymbolObject *new_name, SymbolObject *old_name) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    validate_global_name(env, new_name);
    validate_global_name(env, old_name);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_alias_global(&m_global_variables, env, new_name, old_name, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

ArrayObject *GlobalEnv::global_list(Env *) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_list_globals(m_global_variables, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_array();
}

void GlobalEnv::global_set_read_hook(Env *env, SymbolObject *name, bool readonly, Rust::ReadGlobalHook read_hook) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    auto info = nat_rust_global_info(m_global_variables, name);
    if (!info) {
        global_set(env, name, {}, readonly);
        info = nat_rust_global_info(m_global_variables, name);
    }
    assert(readonly == info->is_readonly());
    info->set_read_hook(read_hook);
}

void GlobalEnv::global_set_write_hook(Env *env, SymbolObject *name, Rust::WriteGlobalHook write_hook) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    auto info = nat_rust_global_info(m_global_variables, name);
    if (!info)
        env->raise("ScriptError", "Trying to add a write hook to undefined global variable {}", name->inspected(env));
    if (info->is_readonly())
        env->raise("ScriptError", "Trying to add a write hook to readonly global variable {}", name->inspected(env));
    info->set_write_hook(write_hook);
}

bool GlobalEnv::show_deprecation_warnings(Env *env) {
    return Object()->const_fetch("Warning"_s).send(env, "[]"_s, { "deprecated"_s }).is_truthy();
}

void GlobalEnv::set_interned_strings(StringObject **interned_strings, size_t count) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_register_literal_strings(interned_strings, count);
}

void GlobalEnv::visit_children(Visitor &visitor) const {
    Rust::visit_once_roots(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_visit_globals(m_global_variables, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    for (size_t i = 0; i < EncodingCount; i++)
        visitor.visit(m_Encodings[i]);
    status = nat_rust_visit_loaded_files(m_files, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    status = nat_rust_trace_literal_strings(&visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    visitor.visit(m_Array);
    visitor.visit(m_BasicObject);
    visitor.visit(m_Binding);
    visitor.visit(m_Class);
    visitor.visit(m_Complex);
    visitor.visit(m_Float);
    visitor.visit(m_Hash);
    visitor.visit(m_Integer);
    visitor.visit(m_Module);
    visitor.visit(m_Object);
    visitor.visit(m_Random);
    visitor.visit(m_Rational);
    visitor.visit(m_Regexp);
    visitor.visit(m_String);
    visitor.visit(m_Symbol);
    visitor.visit(m_Time);
    visitor.visit(m_main_obj);
    visitor.visit(m_main_env);
}

}
