#include "natalie.hpp"
#include "natalie/global_env.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "tm/owned_ptr.hpp"

namespace Natalie {

extern "C" void nat_rust_const_table_drop(Rust::Constants *) noexcept;
extern "C" Rust::Constants *nat_rust_const_table_copy(const Rust::Constants *) noexcept;
extern "C" Constant *nat_rust_const_table_get(const Rust::Constants *, SymbolObject *) noexcept;
extern "C" void nat_rust_const_table_set(Rust::Constants **, SymbolObject *, Constant *) noexcept;
extern "C" void nat_rust_const_table_remove(Rust::Constants *, SymbolObject *) noexcept;
extern "C" Rust::Status nat_rust_trace_constant_table(const Rust::Constants *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_cvar_table_drop(Rust::ClassVariables *) noexcept;
extern "C" Rust::ClassVariables *nat_rust_cvar_table_copy(const Rust::ClassVariables *) noexcept;
extern "C" Rust::Status nat_rust_trace_cvars(const Rust::ClassVariables *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_method_table_drop(Rust::MethodTable *) noexcept;
extern "C" Rust::MethodTable *nat_rust_method_table_copy(const Rust::MethodTable *) noexcept;
extern "C" void nat_rust_method_table_set(Rust::MethodTable **, SymbolObject *, Method *, uint32_t) noexcept;
extern "C" bool nat_rust_mutate_method_table(Rust::MethodTable **, SymbolObject *, bool remove, uint32_t visibility) noexcept;
extern "C" Rust::Status nat_rust_snapshot_method_names(const Rust::MethodTable *, uint32_t, ArrayObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_trace_method_table(const Rust::MethodTable *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_method_cache_drop(Rust::MethodCache *) noexcept;
extern "C" Rust::Status nat_rust_trace_method_cache(const Rust::MethodCache *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" bool nat_rust_ancestors_include(ModuleObject *, ModuleObject *) noexcept;
extern "C" void nat_rust_init_module_identity(void *, ModuleObject *) noexcept;
extern "C" void nat_rust_drop_module_identity(void *) noexcept;
extern "C" const char *nat_rust_local_module_name(const void *, size_t *) noexcept;
extern "C" void nat_rust_set_local_module_name(void *, const char *, size_t) noexcept;
extern "C" ModuleObject *nat_rust_module_owner(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_module_owner(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_init_module_ancestry(void *, ClassObject *) noexcept;
extern "C" void nat_rust_drop_module_ancestry(void *) noexcept;
extern "C" ClassObject *nat_rust_module_chain_next(const void *) noexcept;
extern "C" void nat_rust_set_module_chain_next(void *, ClassObject *) noexcept;
extern "C" ClassObject *nat_rust_module_origin(const void *) noexcept;
extern "C" void nat_rust_register_mixin_proxy(void *receiver, void *after, void *wrapped, IClassObject *, bool origin) noexcept;
extern "C" Rust::Status nat_rust_trace_module_ancestry(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

ModuleObject::ModuleObject()
    : ModuleObject { Object::Type::Module, GlobalEnv::the()->Module() } { }

ModuleObject::ModuleObject(const char *name)
    : ModuleObject {} {
    this->set_name(name);
}

ModuleObject::ModuleObject(Type type, ClassObject *klass)
    : Object { type, klass } {
    nat_rust_init_module_identity(m_identity, nullptr);
    nat_rust_init_module_ancestry(m_ancestry, nullptr);
}

ModuleObject::ModuleObject(const ModuleObject &other)
    : Object { other.type(), other.klass() } {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_init_module_identity(m_identity, other.owner());
    nat_rust_init_module_ancestry(m_ancestry, other.chain_super());
    m_constants = nat_rust_const_table_copy(other.m_constants);
    m_methods = nat_rust_method_table_copy(other.m_methods);
    m_class_vars = nat_rust_cvar_table_copy(other.m_class_vars);
}

ModuleObject::~ModuleObject() {
    nat_rust_drop_module_identity(m_identity);
    nat_rust_drop_module_ancestry(m_ancestry);
    nat_rust_const_table_drop(m_constants);
    nat_rust_method_table_drop(m_methods);
    nat_rust_method_cache_drop(m_method_cache);
    nat_rust_cvar_table_drop(m_class_vars);
}

extern "C" Rust::Status nat_rust_module_initialize(Env *, uint64_t self, Block *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ModuleObject::initialize_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_module_initialize(env, nat_llvm_pack(self), block, native_exception, payload);
    },
        native_exception, payload);
}

Value ModuleObject::initialize(Env *env, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_module_initialize(env, nat_llvm_pack(this), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_apply_mixins(Env *, uint64_t target, const Args *, size_t, bool prepend, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_validate_mixin_argument(Env *env, uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto value = nat_llvm_unpack(bits);
        if (value.type() != Object::Type::Module)
            env->raise("TypeError", "wrong argument type {} (expected Module)", value.klass()->inspect_module());
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_call_mixin_hook(Env *env, uint64_t module, uint64_t target, bool prepend, bool after, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *hook = prepend ? (after ? "prepended"_s : "prepend_features"_s) : (after ? "included"_s : "append_features"_s);
        Rust::CheckedExit exit;
        nat_llvm_unpack(module).send(env, hook, { nat_llvm_unpack(target) }, nullptr, &exit);
        *payload = exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

static Rust::Status apply_mixins_checked(Env *env, Value target, Args &args, bool prepend, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_at_least(env, 1);
        return nat_rust_apply_mixins(env, nat_llvm_pack(target), &args, args.size(), prepend, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ModuleObject::include_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return apply_mixins_checked(env, self, args, false, native_exception, payload);
}

Rust::Status ModuleObject::prepend_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return apply_mixins_checked(env, self, args, true, native_exception, payload);
}

Value ModuleObject::include(Env *env, Args &&args) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = include_checked(env, this, std::move(args), nullptr, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ModuleObject::prepend(Env *env, Args &&args) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = prepend_checked(env, this, std::move(args), nullptr, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool ModuleObject::is_origin_hollow() const {
    auto *original = origin();
    return original && original != this;
}

ClassObject *ModuleObject::chain_super() const {
    return nat_rust_module_chain_next(m_ancestry);
}

void ModuleObject::set_chain_super(ClassObject *next) {
    nat_rust_set_module_chain_next(m_ancestry, next);
}

ClassObject *ModuleObject::origin() const {
    return nat_rust_module_origin(m_ancestry);
}

// Keep this layout in sync with MixinNode in src/module_object.rs.
struct MixinNode {
    ModuleObject *next;
    ModuleObject *owner;
    bool is_iclass;
};

extern "C" MixinNode nat_rust_read_mixin_node(ModuleObject *node) noexcept {
    return { node->chain_super(), node->is_origin_hollow() ? nullptr : node->defined_class(), node->is_iclass() };
}

extern "C" const void *nat_rust_module_ancestry(const ModuleObject *module) noexcept {
    return module->m_ancestry;
}

extern "C" Rust::Status nat_rust_insert_mixin_node(ModuleObject *receiver, ModuleObject *after, ModuleObject *wrapped, bool origin, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *iclass = IClassObject::create(wrapped, after->chain_super(), origin ? nullptr : receiver);
        nat_rust_register_mixin_proxy(receiver->m_ancestry, after->m_ancestry, wrapped->m_ancestry, iclass, origin);
        return reinterpret_cast<uintptr_t>(iclass);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_splice_mixin(ModuleObject *, ModuleObject *, bool prepend, std::exception_ptr *, uint64_t *) noexcept;

static void splice_mixin(ModuleObject *receiver, ModuleObject *source, bool prepend) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_splice_mixin(receiver, source, prepend, &native_exception, &payload);
    // A failed allocation can leave earlier nodes in the chain.
    GlobalEnv::the()->increment_method_cache_version();
    Rust::unwrap(status, payload, native_exception);
}

void ModuleObject::include_once(Env *, ModuleObject *module) {
    splice_mixin(this, module, false);
}

static Value apply_mixin_feature(Env *env, ModuleObject *source, Value target, bool prepend) {
    Value(source).assert_type(env, Object::Type::Module, "Module");
    if (!target.is_module())
        env->raise("TypeError", "wrong argument type {} (expected Class)", target.klass()->inspect_module());

    auto *module = target.as_module();
    module->assert_not_frozen(env, target);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    if (nat_rust_ancestors_include(source, module)) {
        if (prepend)
            env->raise("ArgumentError", "cyclic prepend detected");
        env->raise("ArgumentError", "cyclic include detected");
    }
    if (prepend)
        module->prepend_once(env, source);
    else
        module->include_once(env, source);
    return source;
}

Value ModuleObject::append_features(Env *env, Value target) {
    return apply_mixin_feature(env, this, target, false);
}

Value ModuleObject::prepend_features(Env *env, Value target) {
    return apply_mixin_feature(env, this, target, true);
}

void ModuleObject::prepend_once(Env *, ModuleObject *module) {
    splice_mixin(this, module, true);
}

Value ModuleObject::extend_object(Env *env, Value obj) {
    obj.assert_not_frozen(env);
    obj.singleton_class(env)->include_once(env, this);
    return obj;
}

Optional<Value> ModuleObject::const_get(SymbolObject *name) const {
    auto constant = get_own_constant(name);
    if (!constant)
        return {};
    return constant->value();
}

Constant *ModuleObject::get_own_constant(SymbolObject *name) const {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return nat_rust_const_table_get(m_constants, name);
}

Constant *ModuleObject::get_constant(SymbolObject *name, ModuleObject **found_in_module) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto constant = nat_rust_const_table_get(constants_table(), name);
    if (found_in_module && constant)
        *found_in_module = defined_class();
    return constant;
}

extern "C" Rust::Status nat_rust_intern_constant_component(Env *env, uint64_t name, const char *path, size_t remaining, size_t length, bool is_symbol, EncodingObject *encoding, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(name);
        if (!is_symbol && length == 0)
            env->raise_name_error(value.as_string(), "wrong constant name {}", value.as_string()->string());
        auto *symbol = is_symbol ? value.as_symbol() : SymbolObject::intern(path, length, encoding);
        if (!symbol->is_constant_name()) {
            String part { path, length };
            if (is_symbol)
                env->raise_name_error(symbol, "wrong constant name {}", part);
            env->raise_name_error(StringObject::create(path, remaining, encoding), "wrong constant name {}", part);
        }
        return reinterpret_cast<uintptr_t>(symbol);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_constant_path_scope(Env *env, uint64_t bits, uint64_t name, bool *is_module, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(bits);
        if (!value.is_module())
            env->raise("TypeError", "{} does not refer to class/module", nat_llvm_unpack(name).inspected(env));
        auto scope = value.as_module();
        *is_module = scope->type() == Object::Type::Module;
        return reinterpret_cast<uintptr_t>(scope);
    },
        native_exception, payload);
}

extern "C" Constant *nat_rust_find_constant_path_member(ModuleObject *, SymbolObject *, ModuleObject *, ModuleObject *, bool, bool, bool, ModuleObject **) noexcept;

extern "C" Rust::Status nat_rust_probe_constant_path(ModuleObject *scope, SymbolObject *name, ModuleObject *object, ModuleObject *basic_object, bool inherit, bool first, bool is_module, ModuleObject **owner, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return reinterpret_cast<uintptr_t>(nat_rust_find_constant_path_member(scope, name, object, basic_object, inherit, first, is_module, owner));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_read_constant_path_value(Env *env, ModuleObject *scope, SymbolObject *symbol, Constant *constant, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (auto value = constant ? constant->value() : Optional<Value> {}) {
            if (constant->is_deprecated()) {
                if (scope == GlobalEnv::the()->Object())
                    env->deprecation_warn("constant ::{} is deprecated", symbol->string());
                else
                    env->deprecation_warn("constant {}::{} is deprecated", scope->inspect_module(), symbol->string());
            }
            *payload = nat_llvm_pack(value.value());
            return Rust::Status::Ok;
        }
        Rust::CheckedExit exit;
        auto value = scope->send(env, "const_missing"_s, { symbol }, nullptr, MethodVisibility::Private, {}, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(value) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_query_constant_path(Env *, uint64_t, uint64_t, const char *, size_t, bool, EncodingObject *, bool, bool, ModuleObject *, ModuleObject *, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status query_constant_path(Env *env, Value receiver, Value name, Optional<Value> inherited, bool defined_only, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto is_symbol = name.is_symbol();
        if (!is_symbol)
            name = name.to_str(env);
        const auto path = is_symbol ? name.as_symbol()->string() : name.as_string()->string();
        auto *encoding = is_symbol ? name.as_symbol()->encoding(env) : name.as_string()->encoding();
        auto *global = GlobalEnv::the();
        return nat_rust_query_constant_path(env, nat_llvm_pack(receiver), nat_llvm_pack(name), path.c_str(), path.size(), is_symbol, encoding, !inherited || inherited->is_truthy(), defined_only, global->Object(), global->BasicObject(), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ModuleObject::const_get_path(Env *env, Value name, Optional<Value> inherited, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return query_constant_path(env, this, name, inherited, false, native_exception, payload);
}

static Rust::Status query_constant_path(Env *env, Value self, Args &args, bool defined_only, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        Optional<Value> inherited;
        if (args.size() == 2)
            inherited = args[1];
        return query_constant_path(env, self, args[0], inherited, defined_only, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ModuleObject::const_get_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return query_constant_path(env, self, args, false, native_exception, payload);
}

Rust::Status ModuleObject::const_defined_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return query_constant_path(env, self, args, true, native_exception, payload);
}

Value ModuleObject::const_get(Env *env, Value name, Optional<Value> inherited) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = const_get_path(env, name, inherited, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ModuleObject::const_fetch(SymbolObject *name) const {
    auto constant = const_get(name);
    if (!constant) {
        TM::String::format("Constant {} is missing!\n", name->string()).print();
        abort();
    }
    return constant.value();
}

extern "C" Constant *nat_rust_find_in_constant_hierarchy(ModuleObject *, SymbolObject *, ModuleObject *, ModuleObject *, ModuleObject **) noexcept;

extern "C" ModuleObject *nat_rust_read_ancestor_links(ModuleObject *module, bool *is_iclass, bool *is_hollow) noexcept {
    *is_iclass = module->is_iclass();
    *is_hollow = module->is_origin_hollow();
    return module->chain_super();
}

extern "C" const Rust::Constants *nat_rust_constant_table(const ModuleObject *module) noexcept {
    return module->constants_table();
}

extern "C" ModuleObject *nat_rust_constant_owner(ModuleObject *module) noexcept {
    return module->defined_class();
}

Constant *ModuleObject::find_constant_in_class_hierarchy(SymbolObject *name, bool include_object, ModuleObject **found_in_module) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto object_boundary = include_object ? nullptr : GlobalEnv::the()->Object();
    auto basic_object_boundary = include_object ? nullptr : GlobalEnv::the()->BasicObject();
    return nat_rust_find_in_constant_hierarchy(this, name, object_boundary, basic_object_boundary, found_in_module);
}

extern "C" StringObject *nat_rust_find_autoload(ModuleObject *, SymbolObject *, bool inherit) noexcept;

extern "C" Rust::Status nat_rust_probe_autoload_locked(uint64_t owner, SymbolObject *name, bool inherit, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto *path = nat_rust_find_autoload(nat_llvm_unpack(owner).as_module(), name, inherit);
        return nat_llvm_pack(path ? Value(path) : Value::nil());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_query_autoload(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ModuleObject::autoload_query_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        return nat_rust_query_autoload(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), args.at(1, Value::True()).is_truthy(), native_exception, payload);
    },
        native_exception, payload);
}

Optional<Value> ModuleObject::handle_missing_constant(Env *env, Value name, ConstLookupFailureMode failure_mode) {
    Optional<Value> result;
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = handle_missing_constant_checked(env, name, failure_mode, &result, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

Rust::Status ModuleObject::handle_missing_constant_checked(Env *env, Value name, ConstLookupFailureMode failure_mode, Optional<Value> *result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (failure_mode == ConstLookupFailureMode::None) {
            *result = Optional<Value>();
            *payload = NIL_VALUE;
            return Rust::Status::Ok;
        }

        if (failure_mode == ConstLookupFailureMode::Raise) {
            auto name_str = name.to_s(env);
            auto message = this == GlobalEnv::the()->Object()
                ? String::format("uninitialized constant {}", name_str->string())
                : String::format("uninitialized constant {}::{}", inspect_module(), name_str->string());
            if (name.is_symbol())
                env->raise_name_error(name.as_symbol(), std::move(message));
            env->raise_name_error(name_str, std::move(message));
        }

        Rust::CheckedExit exit;
        auto value = send(env, "const_missing"_s, { name }, nullptr, MethodVisibility::Private, {}, &exit);
        if (exit.status == Rust::Status::Ok)
            *result = value;
        *payload = exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

ClassObject *ModuleObject::as_class() { return static_cast<ClassObject *>(this); }

extern "C" ModuleObject *nat_rust_constant_module(uint64_t value) noexcept {
    auto object = nat_llvm_unpack(value);
    return object.is_module() ? object.as_module() : nullptr;
}

extern "C" Rust::Status nat_rust_invalid_constant_namespace(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "{} is not a class/module", nat_llvm_unpack(value).inspected(env));
    },
        native_exception, payload);
}

extern "C" ClassObject *nat_rust_constant_module_singleton(ModuleObject *module) noexcept {
    return module->singleton_class();
}

extern "C" Rust::Status nat_rust_assign_constant_name(ModuleObject *module, SymbolObject *name, ModuleObject *attached, ModuleObject *cyclic_owner, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (attached)
            module->set_name(String::format("#<Class:{}>", attached->inspect_module()));
        else if (cyclic_owner)
            module->set_name(String::format("{}::{}", cyclic_owner->inspect_module(), name->string()));
        else
            module->set_name(name->string());
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_create_constant_cell(SymbolObject *name, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return reinterpret_cast<uintptr_t>(new Constant { name, nat_llvm_unpack(value) });
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_install_constant(Env *, ModuleObject *, ModuleObject *, Rust::Constants **, SymbolObject *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_warn_constant_redefined(Env *env, ModuleObject *owner, SymbolObject *name, const char *file, size_t line, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (env->global_get("$VERBOSE"_s).is_nil())
            return Rust::Status::Ok;
        auto qualified = owner == GlobalEnv::the()->Object() ? name->string() : String::format("{}::{}", owner->inspect_module(), name->string());
        env->warn(String::format("already initialized constant {}", qualified));
        if (file) {
            auto message = String::format("{}:{}: warning: previous definition of {} was here", file, line, name->string());
            env->global_get("$stderr"_s).send(env, "puts"_s, { StringObject::create(std::move(message)) });
        }
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_assign_constant_locked(Env *env, uint64_t owner, SymbolObject *name, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto *module = nat_llvm_unpack(owner).as_module();
        if (env)
            module->assert_not_frozen(env, module);
        return nat_rust_install_constant(env, module, GlobalEnv::the()->Object(), &module->constants_table(), name, value, native_exception, payload);
    },
        native_exception, payload);
}

Value ModuleObject::const_set(SymbolObject *name, Value val) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_assign_constant_locked(nullptr, nat_llvm_pack(this), name, nat_llvm_pack(val), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_create_autoload_cell(SymbolObject *name, Block *block, StringObject *path, uintptr_t native_fn, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (!path->is_frozen()) {
            path = StringObject::create(*path);
            path->freeze();
        }
        auto *constant = block ? new Constant { name, block, path } : new Constant { name, reinterpret_cast<MethodFnPtr>(native_fn), path };
        return reinterpret_cast<uintptr_t>(constant);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_register_autoload(Env *, uint64_t, Rust::Constants **, SymbolObject *, Block *, StringObject *, uintptr_t, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status register_autoload(Env *env, ModuleObject *owner, SymbolObject *name, Block *block, StringObject *path, MethodFnPtr fn, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return nat_rust_register_autoload(env, nat_llvm_pack(owner), &owner->constants_table(), name, block, path, reinterpret_cast<uintptr_t>(fn), native_exception, payload);
    },
        native_exception, payload);
}

Value ModuleObject::const_set(SymbolObject *name, MethodFnPtr autoload_fn, StringObject *autoload_path) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = register_autoload(nullptr, this, name, nullptr, autoload_path, autoload_fn, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status ModuleObject::register_autoload_checked(Env *env, SymbolObject *name, Block *block, StringObject *path, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return register_autoload(env, this, name, block, path, nullptr, native_exception, payload);
}

extern "C" Rust::Status nat_rust_assign_reflected_constant(Env *, uint64_t, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ModuleObject::const_set_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 2);
        return nat_rust_assign_reflected_constant(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), nat_llvm_pack(args[1]), native_exception, payload);
    },
        native_exception, payload);
}

Value ModuleObject::const_set(SymbolObject *name, Block *autoload_block, StringObject *autoload_path) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = register_autoload_checked(nullptr, name, autoload_block, autoload_path, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

void ModuleObject::remove_const(SymbolObject *name) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    nat_rust_const_table_remove(m_constants, name);
}

Value ModuleObject::const_missing(Env *env, Value name) {
    return handle_missing_constant(env, name, ConstLookupFailureMode::Raise).value();
}

extern "C" Rust::Status nat_rust_read_aliased_method(Env *env, uint64_t owner, SymbolObject *old_name, uint32_t *visibility, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *module = nat_llvm_unpack(owner).as_module();
        module->assert_not_frozen(env, module);
        auto method = module->find_method(env, old_name);
        module->assert_method_defined(env, old_name, method);
        *visibility = static_cast<uint32_t>(method.visibility());
        return reinterpret_cast<uintptr_t>(method.method());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_make_method_alias(Env *, uint64_t owner, SymbolObject *, SymbolObject *, std::exception_ptr *, uint64_t *) noexcept;

void ModuleObject::make_method_alias(Env *env, SymbolObject *new_name, SymbolObject *old_name) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_make_method_alias(env, nat_llvm_pack(this), new_name, old_name, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

void ModuleObject::method_alias(Env *env, SymbolObject *new_name, SymbolObject *old_name) {
    Object::method_alias(env, this, new_name, old_name);
}

void ModuleObject::prepare_body_env(Env *caller, Env &body_env) {
    body_env.set_lexical_scope(new LexicalScope { caller->lexical_scope(), this });
    body_env.set_caller(caller);
    body_env.set_module(this);
}

void ModuleObject::reset_body_defaults() {
    m_definition_defaults = { MethodVisibility::Public, false };
}

extern "C" Rust::ModuleEvalDefaults *nat_rust_module_eval_defaults(Rust::ModuleEvalScope *, ModuleObject *) noexcept;

Rust::ModuleEvalDefaults &ModuleObject::definition_defaults() {
    if (auto *fiber = tl_current_thread ? FiberObject::current() : nullptr) {
        if (auto *scope = *fiber->module_eval_slot()) {
            if (auto *defaults = nat_rust_module_eval_defaults(scope, this))
                return *defaults;
        }
    }
    return m_definition_defaults;
}

ModuleObject *ModuleObject::cvar_scope_target() {
    // `class << foo; @@x = ...; end` should land on `foo`, not on its singleton
    // class — class variables follow the lexical class/module, skipping past
    // singleton wrappers.
    if (type() == Type::Class) {
        ClassObject *self_class = static_cast<ClassObject *>(this);
        if (self_class->is_singleton()) {
            Object *attached = self_class->attached_object();
            if (attached && Value(attached).is_module())
                return static_cast<ModuleObject *>(attached);
        }
    }
    return this;
}

extern "C" const Rust::ClassVariables *nat_rust_class_vars_table(const ModuleObject *module) noexcept {
    return module->class_vars_table();
}

extern "C" Rust::ClassVariables **nat_rust_class_vars_slot(ModuleObject *module) noexcept {
    return &module->class_vars_table();
}

extern "C" bool nat_rust_cvar_singleton_scope(ModuleObject *module) noexcept {
    return module->type() == Object::Type::Class && static_cast<ClassObject *>(module)->is_singleton();
}

extern "C" Rust::Status nat_rust_raise_top_level_cvar(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("RuntimeError", "class variable access from toplevel");
    },
        native_exception, payload);
}

extern "C" ModuleObject *nat_rust_find_class_variable(ModuleObject *, SymbolObject *, uint64_t *) noexcept;
extern "C" void nat_rust_set_class_variable(ModuleObject *, SymbolObject *, uint64_t) noexcept;
extern "C" Rust::Status nat_rust_collect_class_variable_names(ModuleObject *, ModuleObject *scope, bool inherit, ArrayObject *, std::exception_ptr *, uint64_t *) noexcept;

Optional<Value> ModuleObject::cvar_get_maybe(Env *env, SymbolObject *name) {
    if (!name->is_cvar_name())
        env->raise_name_error(name, "`{}' is not allowed as a class variable name", name->string());

    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    uint64_t bits;
    if (nat_rust_find_class_variable(cvar_scope_target(), name, &bits))
        return nat_llvm_unpack(bits);
    return {};
}

Value ModuleObject::cvar_set(Env *env, SymbolObject *name, Value val) {
    auto set_cvar_in = [env, name, &val](ModuleObject *module) -> Value {
        if (!name->is_cvar_name())
            env->raise_name_error(name, "`{}' is not allowed as a class variable name", name->string());

        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

        nat_rust_set_class_variable(module, name, nat_llvm_pack(val));
        return val;
    };

    if (auto original_self = Object::instance_eval_original_self()) {
        if (original_self->is_module()) {
            return set_cvar_in(original_self->as_module());
        } else {
            return set_cvar_in(original_self->klass());
        }
    }

    return set_cvar_in(cvar_scope_target());
}

// Keep these tags in sync with ClassVariableOperation in module_object.rs.
enum class ClassVariableOperation : uint32_t {
    Defined,
    Get,
    Set,
    Remove,
};

extern "C" Rust::Status nat_rust_class_variable_name(Env *env, uint64_t name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *symbol = nat_llvm_unpack(name).to_symbol(env, Value::Conversion::Strict);
        if (!symbol->is_cvar_name())
            env->raise_name_error(symbol, "`{}' is not allowed as a class variable name", symbol->string());
        return reinterpret_cast<uintptr_t>(symbol);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_class_variable_error(Env *env, uint64_t receiver, SymbolObject *name, bool removing, bool inherited, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto *module = nat_llvm_unpack(receiver).as_module();
        if (removing && inherited)
            env->raise_name_error(name, "cannot remove {} for {}", name->string(), module->inspect_module());
        if (removing)
            env->raise_name_error(name, "class variable {} not defined for {}", name->string(), module->inspect_module());
        env->raise_name_error(name, "uninitialized class variable {} in {}", name->string(), module->inspect_module());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_apply_reflected_cvar(Env *, uint64_t, ModuleObject *, SymbolObject *, uint64_t, ClassVariableOperation, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_reflect_cvar_locked(Env *env, uint64_t receiver, SymbolObject *name, uint64_t value, ClassVariableOperation operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto *module = nat_llvm_unpack(receiver).as_module();
        return nat_rust_apply_reflected_cvar(env, receiver, module->cvar_scope_target(), name, value, operation, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_reflect_class_variable(Env *, uint64_t receiver, uint64_t name, uint64_t value, ClassVariableOperation, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status reflect_class_variable(Env *env, Value self, Args &args, ClassVariableOperation operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto writes_value = operation == ClassVariableOperation::Set;
        args.ensure_argc_is(env, writes_value ? 2 : 1);
        auto value = writes_value ? args[1] : Value::nil();
        return nat_rust_reflect_class_variable(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), nat_llvm_pack(value), operation, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ModuleObject::class_variable_defined_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return reflect_class_variable(env, self, args, ClassVariableOperation::Defined, native_exception, payload);
}

Rust::Status ModuleObject::class_variable_get_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return reflect_class_variable(env, self, args, ClassVariableOperation::Get, native_exception, payload);
}

Rust::Status ModuleObject::class_variable_set_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return reflect_class_variable(env, self, args, ClassVariableOperation::Set, native_exception, payload);
}

Rust::Status ModuleObject::remove_class_variable_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return reflect_class_variable(env, self, args, ClassVariableOperation::Remove, native_exception, payload);
}

ArrayObject *ModuleObject::class_variables(Optional<Value> inherit) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    ModuleObject *volatile owner = this;
    auto result = ArrayObject::create();
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_collect_class_variable_names(owner, owner->cvar_scope_target(), !inherit || inherit->is_truthy(), result, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

static_assert(static_cast<uint32_t>(MethodVisibility::Private) == 0);
static_assert(static_cast<uint32_t>(MethodVisibility::Public) == 2);

extern "C" Rust::Status nat_rust_insert_method_body(Env *env, uint64_t owner, SymbolObject *name, Method *method, uint32_t visibility, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(owner).as_module()->define_method(env, name, method, static_cast<MethodVisibility>(visibility));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_copy_method_for_owner(uint64_t owner, SymbolObject *name, Method *method, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return reinterpret_cast<uintptr_t>(Method::from_other(name->string(), nat_llvm_unpack(owner).as_module(), method));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_install_method_body(Env *, uint64_t owner, SymbolObject *, Method *, uint32_t visibility, bool initializer, bool module_function, std::exception_ptr *, uint64_t *) noexcept;

void ModuleObject::install_method_body(Env *env, SymbolObject *name, Method *method, MethodVisibility visibility) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_install_method_body(env, nat_llvm_pack(this), name, method, static_cast<uint32_t>(visibility), name == "initialize"_s, definition_defaults().module_function, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

SymbolObject *ModuleObject::define_method(Env *env, SymbolObject *name, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, int break_point, MethodVisibility visibility, const ParamDescriptor *parameters, CheckedMethodFnPtr checked_fn) {
    assert_not_frozen(env, this);
    Method *method = new Method { name->string(), this, lexical_scope, fn, arity, break_point, env->file(), env->line(), parameters, checked_fn };
    install_method_body(env, name, method, visibility);
    return name;
}

SymbolObject *ModuleObject::define_method(Env *env, SymbolObject *name, LexicalScope *lexical_scope, MethodFnPtr fn, int arity, int break_point, const ParamDescriptor *parameters) {
    return define_method(env, name, lexical_scope, fn, arity, break_point, definition_defaults().visibility, parameters);
}

SymbolObject *ModuleObject::define_method(Env *env, SymbolObject *name, MethodFnPtr fn, int arity, int break_point, MethodVisibility visibility, const ParamDescriptor *parameters) {
    return define_method(env, name, env->lexical_scope(), fn, arity, break_point, visibility, parameters);
}

SymbolObject *ModuleObject::define_method(Env *env, SymbolObject *name, MethodFnPtr fn, int arity, int break_point, const ParamDescriptor *parameters) {
    return define_method(env, name, env->lexical_scope(), fn, arity, break_point, definition_defaults().visibility, parameters);
}

SymbolObject *ModuleObject::define_method(Env *env, SymbolObject *name, Block *block) {
    assert_not_frozen(env, this);
    Method *method = new Method { name->string(), this, block };
    install_method_body(env, name, method, definition_defaults().visibility);
    return name;
}

SymbolObject *ModuleObject::define_checked_method(Env *env, SymbolObject *name, CheckedMethodFnPtr fn, int arity) {
    return define_method(env, name, env->lexical_scope(), nullptr, arity, 0, definition_defaults().visibility, nullptr, fn);
}

extern "C" Rust::Status nat_rust_check_module_mutable(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *module = nat_llvm_unpack(receiver).as_module();
        module->assert_not_frozen(env, module);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_mutate_method_under_lock(Env *env, uint64_t receiver, SymbolObject *name, bool remove, bool require_inherited_lookup, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto *module = nat_llvm_unpack(receiver).as_module();
        if (require_inherited_lookup)
            module->assert_method_defined(env, name, module->find_method(env, name));
        if (!nat_rust_mutate_method_table(&module->m_methods, name, remove, static_cast<uint32_t>(MethodVisibility::Public)))
            env->raise_name_error(name, "method `{}' not defined in {}", name->string(), module->inspect_module());
        GlobalEnv::the()->increment_method_cache_version();
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

SymbolObject *ModuleObject::undefine_method(Env *env, SymbolObject *name) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_mutate_method_under_lock(env, nat_llvm_pack(this), name, false, false, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return name;
}

void ModuleObject::define_method(Env *env, SymbolObject *name, Method *method, MethodVisibility visibility) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    GlobalEnv::the()->increment_method_cache_version();
    nat_rust_method_table_set(&m_methods, name, method, static_cast<uint32_t>(visibility));
}

// Keep this layout in sync with TableMethod in src/method.rs.
struct TableMethod {
    Method *method;
    uint32_t visibility;
};

extern "C" bool nat_rust_find_method(ModuleObject *, SymbolObject *, SymbolObject *anchor_name, const Method *, bool *, Rust::MethodCache **, int version, ModuleObject **, TableMethod *) noexcept;

extern "C" ModuleObject *nat_rust_read_method_ancestor(ModuleObject *module, const Rust::MethodTable **table) noexcept {
    *table = module->is_origin_hollow() ? nullptr : module->methods_table();
    return module->chain_super();
}

// Returns the method and sets matching_class_or_module to its defining owner.
MethodInfo ModuleObject::find_method(Env *, SymbolObject *method_name, ModuleObject **matching_class_or_module, const Method *after_method, bool *after_method_found) {
    assert(!after_method || after_method_found);

    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    auto anchor_name = after_method ? SymbolObject::intern(after_method->name()) : nullptr;
    ModuleObject *matched = nullptr;
    auto *owner = matching_class_or_module ? &matched : nullptr;
    TableMethod entry;
    if (!nat_rust_find_method(this, method_name, anchor_name, after_method, after_method_found, &m_method_cache, GlobalEnv::the()->method_cache_version(), owner, &entry))
        return {};

    if (matched)
        *matching_class_or_module = matched->defined_class();
    auto visibility = static_cast<MethodVisibility>(entry.visibility);
    return entry.method ? MethodInfo(visibility, entry.method) : MethodInfo(visibility);
}

MethodInfo ModuleObject::find_method(Env *env, SymbolObject *method_name, const Method *after_method) {
    bool after_method_found = !after_method;
    return find_method(env, method_name, nullptr, after_method, &after_method_found);
}

void ModuleObject::assert_method_defined(Env *env, SymbolObject *name, MethodInfo method_info) {
    if (!method_info.is_defined()) {
        if (type() == Type::Class)
            env->raise_name_error(name, "undefined method '{}' for class '{}'", name->string(), inspect_module());
        else
            env->raise_name_error(name, "undefined method '{}' for module '{}'", name->string(), inspect_module());
    }
}

Value ModuleObject::instance_method(Env *env, Value name_value) {
    auto name = name_value.to_symbol(env, Value::Conversion::Strict);
    auto method_info = find_method(env, name);
    assert_method_defined(env, name, method_info);
    return UnboundMethodObject::create(this, method_info.method());
}

Value ModuleObject::public_instance_method(Env *env, Value name_value) {
    auto name = name_value.to_symbol(env, Value::Conversion::Strict);
    auto method_info = find_method(env, name);
    assert_method_defined(env, name, method_info);

    switch (method_info.visibility()) {
    case MethodVisibility::Public:
        return UnboundMethodObject::create(this, method_info.method());
    case MethodVisibility::Protected:
        if (type() == Type::Class)
            env->raise_name_error(name, "method `{}' for class `{}' is protected", name->string(), inspect_module());
        else
            env->raise_name_error(name, "method `{}' for module `{}' is protected", name->string(), inspect_module());
    case MethodVisibility::Private:
        if (type() == Type::Class)
            env->raise_name_error(name, "method `{}' for class `{}' is private", name->string(), inspect_module());
        else
            env->raise_name_error(name, "method `{}' for module `{}' is private", name->string(), inspect_module());
    default:
        NAT_UNREACHABLE();
    }
}

enum ReflectedMethodVisibility : uint8_t {
    ReflectedPrivate = 1 << static_cast<unsigned>(MethodVisibility::Private),
    ReflectedProtected = 1 << static_cast<unsigned>(MethodVisibility::Protected),
    ReflectedPublic = 1 << static_cast<unsigned>(MethodVisibility::Public),
};

struct MethodList {
    Env *env;
    ModuleObject *receiver;
};

extern "C" const Rust::MethodTable *nat_rust_methods_table(const ModuleObject *module) noexcept {
    return module->methods_table();
}

ArrayObject *ModuleObject::snapshot_method_names(uint32_t visibility_mask) const {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    const ModuleObject *volatile owner = this;
    auto *result = ArrayObject::create();
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_snapshot_method_names(owner->methods_table(), visibility_mask, result, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

extern "C" Rust::Status nat_rust_reflected_method_visibility(MethodList *list, SymbolObject *name, uint8_t *visibility, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto info = list->receiver->find_method(list->env, name);
        *visibility = info.is_defined() ? 1 << static_cast<unsigned>(info.visibility()) : 0;
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_collect_method_names(MethodList *, ModuleObject *, bool include_super, uint8_t visibility, ArrayObject *, std::exception_ptr *, uint64_t *) noexcept;

static Value collect_method_names(Env *env, ModuleObject *module, Optional<Value> inherit, uint8_t visibility) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *result = ArrayObject::create();
    MethodList list { env, module };
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_collect_method_names(&list, module, !inherit || inherit->is_truthy(), visibility, result, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

Value ModuleObject::instance_methods(Env *env, Optional<Value> inherit) {
    return collect_method_names(env, this, inherit, ReflectedPublic | ReflectedProtected);
}

Value ModuleObject::private_instance_methods(Env *env, Optional<Value> inherit) {
    return collect_method_names(env, this, inherit, ReflectedPrivate);
}

Value ModuleObject::protected_instance_methods(Env *env, Optional<Value> inherit) {
    return collect_method_names(env, this, inherit, ReflectedProtected);
}

Value ModuleObject::public_instance_methods(Env *env, Optional<Value> inherit) {
    return collect_method_names(env, this, inherit, ReflectedPublic);
}

extern "C" Rust::Status nat_rust_collect_ancestors(ModuleObject *, ArrayObject *, bool included_only, std::exception_ptr *, uint64_t *) noexcept;

// Keep these tags in sync with AncestorRelation in src/module_object.rs.
enum class AncestorRelation : int8_t {
    Descendant = -1,
    Same = 0,
    Ancestor = 1,
    Unrelated = 2,
};

extern "C" AncestorRelation nat_rust_compare_ancestors(ModuleObject *, ModuleObject *) noexcept;

extern "C" ModuleObject *nat_rust_read_ancestor(ModuleObject *module, ModuleObject **owner) noexcept {
    *owner = module->is_origin_hollow() ? nullptr : module->defined_class();
    return module->chain_super();
}

extern "C" bool nat_rust_is_module_owner(const ModuleObject *owner) noexcept {
    return owner->type() == Object::Type::Module;
}

extern "C" Rust::Status nat_rust_append_module(ArrayObject *result, ModuleObject *module, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        result->push(module);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_collect_nesting(LexicalScope *, ArrayObject *, std::exception_ptr *, uint64_t *) noexcept;

Value ModuleObject::nesting(Env *env) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *result = ArrayObject::create();
    auto *scope = env->caller()->lexical_scope();
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_collect_nesting(scope, result, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

extern "C" Rust::Status nat_rust_collect_constant_names(const ModuleObject *, const ModuleObject *object_boundary, bool inherit, ArrayObject *, std::exception_ptr *, uint64_t *) noexcept;

Value ModuleObject::constants(Env *, Optional<Value> inherit) const {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    const ModuleObject *volatile owner = this;
    auto *result = ArrayObject::create();
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_collect_constant_names(owner, GlobalEnv::the()->Object(), !inherit || inherit->is_truthy(), result, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

static ArrayObject *collect_ancestor_modules(ModuleObject *receiver, bool included_only) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto ancestors = ArrayObject::create();
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_collect_ancestors(receiver, ancestors, included_only, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return ancestors;
}

ArrayObject *ModuleObject::ancestors(Env *) {
    return collect_ancestor_modules(this, false);
}

bool ModuleObject::ancestors_includes(Env *, ModuleObject *module) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return nat_rust_ancestors_include(this, module);
}

static Value compare_module_ancestry(Env *env, ModuleObject *self, Value other, bool reverse, bool allow_equal) {
    if (!other.is_module())
        env->raise("TypeError", "compared with non class/module");
    auto other_mod = other.as_module();
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto relation = reverse ? nat_rust_compare_ancestors(other_mod, self) : nat_rust_compare_ancestors(self, other_mod);
    if (relation == AncestorRelation::Unrelated) return Value::nil();
    return relation == AncestorRelation::Descendant || (allow_equal && relation == AncestorRelation::Same)
        ? Value::True()
        : Value::False();
}

Value ModuleObject::lt(Env *env, Value other) {
    return compare_module_ancestry(env, this, other, /*reverse=*/false, /*allow_equal=*/false);
}

Value ModuleObject::lte(Env *env, Value other) {
    return compare_module_ancestry(env, this, other, /*reverse=*/false, /*allow_equal=*/true);
}

Value ModuleObject::gt(Env *env, Value other) {
    return compare_module_ancestry(env, this, other, /*reverse=*/true, /*allow_equal=*/false);
}

Value ModuleObject::gte(Env *env, Value other) {
    return compare_module_ancestry(env, this, other, /*reverse=*/true, /*allow_equal=*/true);
}

Value ModuleObject::cmp(Env *, Value other) {
    if (!other.is_module()) return Value::nil();
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto relation = nat_rust_compare_ancestors(this, other.as_module());
    if (relation == AncestorRelation::Unrelated) return Value::nil();
    return Value::integer(static_cast<int8_t>(relation));
}

bool ModuleObject::is_subclass_of(ModuleObject *other) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    return other != this && nat_rust_ancestors_include(chain_super(), other);
}

bool ModuleObject::is_method_defined(Env *env, Value name_value) {
    auto name = name_value.to_symbol(env, Value::Conversion::Strict);
    return !!find_method(env, name);
}

extern "C" const void *nat_rust_module_identity(const ModuleObject *module) noexcept {
    return module->m_identity;
}

Optional<String> ModuleObject::name() const {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    size_t length;
    auto *bytes = nat_rust_local_module_name(m_identity, &length);
    return bytes ? Optional<String>(String(bytes, length)) : Optional<String>();
}

void ModuleObject::set_name(String name) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_set_local_module_name(m_identity, name.c_str(), name.size());
}

ModuleObject *ModuleObject::owner() const {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return nat_rust_module_owner(m_identity);
}

extern "C" Rust::Status nat_rust_prepend_module_name(String *result, const ModuleObject *module, const char *name, size_t length, bool separator, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (separator)
            result->prepend("::");
        if (name)
            result->prepend(String(name, length));
        else if (module->type() == Object::Type::Class)
            result->prepend(String::format("#<Class:{}>", module->pointer_id()));
        else
            result->prepend(String::format("#<{}:{}>", module->klass()->inspect_module(), module->pointer_id()));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_format_module_name(const ModuleObject *, ModuleObject *, bool inspect, String *, std::exception_ptr *, uint64_t *) noexcept;

static Optional<String> format_module_name(const ModuleObject *module, bool inspect) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    String result;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_format_module_name(module, GlobalEnv::the()->Object(), inspect, &result, &native_exception, &payload);
    if (Rust::unwrap(status, payload, native_exception) == 0)
        return {};
    return result;
}

String ModuleObject::inspect_module() const {
    return format_module_name(this, true).value();
}

Value ModuleObject::inspect(Env *env) const {
    return StringObject::create(inspect_module());
}

Value ModuleObject::name(Env *env) const {
    auto result = format_module_name(this, false);
    return result ? Value(StringObject::create(std::move(result.value()))) : Value::nil();
}

String ModuleObject::backtrace_name() const {
    auto local_name = name();
    if (!local_name)
        return inspect_module();
    return String::format("<module:{}>", local_name.value());
}

extern "C" Rust::Status nat_rust_warn_attribute_boolean(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        env->verbose_warn("optional boolean argument is obsoleted");
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_attribute_name(Env *env, uint64_t argument, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *name = nat_llvm_unpack(argument).to_symbol(env, Value::Conversion::Strict);
        if (!name->is_local_name() && !name->is_constant_name())
            env->raise_name_error(name, "invalid attribute name '{}'", name->string());
        return nat_llvm_pack(name);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_run_attribute(Env *, uint64_t, SymbolObject *, const Args *, bool, std::exception_ptr *, uint64_t *) noexcept;

template <bool Writer>
static Rust::Status run_attribute_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *name = env->outer()->var_get("name", 0).as_symbol();
        return nat_rust_run_attribute(env, nat_llvm_pack(self), name, &args, Writer, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_install_attribute(Env *env, uint64_t receiver, SymbolObject *name, bool writer, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *module = nat_llvm_unpack(receiver).as_module();
        auto *method_name = writer ? SymbolObject::intern(String::format("{}=", name->string())) : name;
        auto *ivar_name = SymbolObject::intern(String::format("@{}", name->string()));
        OwnedPtr<Env> block_env { Env::create() };
        block_env->var_set("name", 0, true, ivar_name);
        auto body = writer ? run_attribute_checked<true> : run_attribute_checked<false>;
        auto *block = Block::create(std::move(block_env), module, nullptr, writer ? 1 : 0, false, Block::BlockType::Proc, nullptr, body);
        return nat_llvm_pack(module->define_method(env, method_name, block));
    },
        native_exception, payload);
}

// Keep these tags in sync with src/module_object.rs.
enum class AttributeOperation : uint32_t {
    Attr,
    Reader,
    Writer,
    Accessor,
};

extern "C" Rust::Status nat_rust_define_attributes(Env *, uint64_t, const Args *, size_t, AttributeOperation, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ModuleObject::attr_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_define_attributes(env, nat_llvm_pack(self), &args, args.size(), AttributeOperation::Attr, native_exception, payload);
}

Rust::Status ModuleObject::attr_reader_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_define_attributes(env, nat_llvm_pack(self), &args, args.size(), AttributeOperation::Reader, native_exception, payload);
}

Rust::Status ModuleObject::attr_writer_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_define_attributes(env, nat_llvm_pack(self), &args, args.size(), AttributeOperation::Writer, native_exception, payload);
}

Rust::Status ModuleObject::attr_accessor_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_define_attributes(env, nat_llvm_pack(self), &args, args.size(), AttributeOperation::Accessor, native_exception, payload);
}

Value ModuleObject::included_modules(Env *) {
    return collect_ancestor_modules(this, true);
}

bool ModuleObject::does_include_module(Env *env, Value module) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    module.assert_type(env, Object::Type::Module, "Module");
    auto *sought = module.as_module();
    return sought != this && nat_rust_ancestors_include(chain_super(), sought);
}

extern "C" Rust::Status nat_rust_define_method_name(Env *env, uint64_t name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(name).to_symbol(env, Value::Conversion::Strict));
    },
        native_exception, payload);
}

// Keep these tags in sync with src/module_object.rs.
enum class MethodBodyKind : uint32_t {
    Proc,
    Method,
    Invalid,
};

extern "C" MethodBodyKind nat_rust_read_method_body(uint64_t bits, void **body) noexcept {
    auto source = nat_llvm_unpack(bits);
    if (source.is_proc()) {
        *body = source.as_proc()->block();
        return MethodBodyKind::Proc;
    }
    if (source.is_method()) {
        *body = source.as_method()->method();
        return MethodBodyKind::Method;
    }
    if (source.is_unbound_method()) {
        *body = source.as_unbound_method()->method();
        return MethodBodyKind::Method;
    }
    return MethodBodyKind::Invalid;
}

extern "C" ModuleObject *nat_rust_method_body_owner(Method *method, bool *is_class, bool *is_singleton) noexcept {
    auto *owner = method->owner();
    *is_class = owner->type() == Object::Type::Class;
    *is_singleton = *is_class && static_cast<ClassObject *>(owner)->is_singleton();
    return owner;
}

extern "C" Rust::Status nat_rust_method_body_inherits(ModuleObject *receiver, ModuleObject *owner, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return receiver->is_subclass_of(owner);
    },
        native_exception, payload);
}

enum class MethodBodyError : uint32_t {
    Missing,
    Invalid,
    SingletonOwner,
    ClassOwner,
};

extern "C" Rust::Status nat_rust_method_body_error(Env *env, uint64_t source, ModuleObject *owner, MethodBodyError error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case MethodBodyError::Missing:
            env->raise("ArgumentError", "tried to create Proc object without a block");
        case MethodBodyError::Invalid:
            env->raise("TypeError", "wrong argument type {} (expected Proc/Method/UnboundMethod)", nat_llvm_unpack(source).klass()->inspect_module());
        case MethodBodyError::SingletonOwner:
            env->raise("TypeError", "can't bind singleton method to a different class");
        case MethodBodyError::ClassOwner:
            env->raise("TypeError", "bind argument must be a subclass of {}", owner->inspect_module());
        }
        NAT_UNREACHABLE();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_define_block_body(Env *env, uint64_t receiver, SymbolObject *name, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(receiver).as_module()->define_method(env, name, block));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_define_copied_method(Env *env, uint64_t receiver, SymbolObject *name, Method *method, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *module = nat_llvm_unpack(receiver).as_module();
        module->assert_not_frozen(env, module);
        auto *copy = Method::from_other(name->string(), module, method);
        module->install_method_body(env, name, copy, module->definition_defaults().visibility);
        return nat_llvm_pack(name);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_module_define_method(Env *, uint64_t receiver, uint64_t name, uint64_t source, bool has_source, Block *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ModuleObject::define_method_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        return nat_rust_module_define_method(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), nat_llvm_pack(args.at(1, Value::nil())), args.size() == 2, block, native_exception, payload);
    },
        native_exception, payload);
}

Value ModuleObject::define_method(Env *env, Value name, Optional<Value> method_arg, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_module_define_method(env, nat_llvm_pack(this), nat_llvm_pack(name), nat_llvm_pack(method_arg.value_or(Value::nil())), method_arg.has_value(), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::ModuleEvalScope **nat_rust_module_eval_slot() noexcept {
    return FiberObject::current()->module_eval_slot();
}

extern "C" Rust::Status nat_rust_module_eval_no_block(Env *env, bool eval, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        if (eval)
            env->raise("ArgumentError", "Natalie only supports module_eval with a block");
        env->raise_local_jump_error(Value::nil(), LocalJumpErrorType::None);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_module_evaluate(Env *, uint64_t receiver, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ModuleObject::module_eval_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_module_evaluate(env, nat_llvm_pack(self), nullptr, block, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ModuleObject::module_exec_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_module_evaluate(env, nat_llvm_pack(self), &args, block, native_exception, payload);
}

Value ModuleObject::module_eval(Env *env, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_module_evaluate(env, nat_llvm_pack(this), nullptr, block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ModuleObject::module_exec(Env *env, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = module_exec_checked(env, this, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_module_set_method_visibility(Env *, uint64_t, const Args *, size_t, uint32_t, bool class_method, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::ModuleEvalDefaults *nat_rust_method_definition_defaults(uint64_t receiver) noexcept {
    return &nat_llvm_unpack(receiver).as_module()->definition_defaults();
}

extern "C" Rust::Status nat_rust_method_args_array(const Args *args, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(args->to_array()); }, native_exception, payload);
}

static Rust::Status change_method_visibility_checked(Env *env, Value receiver, const Args &args, MethodVisibility visibility, bool class_method, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_module_set_method_visibility(env, nat_llvm_pack(receiver), &args, args.size(), static_cast<uint32_t>(visibility), class_method, native_exception, payload);
}

Rust::Status ModuleObject::private_method_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return change_method_visibility_checked(env, self, args, MethodVisibility::Private, false, native_exception, payload);
}

Rust::Status ModuleObject::protected_method_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return change_method_visibility_checked(env, self, args, MethodVisibility::Protected, false, native_exception, payload);
}

Rust::Status ModuleObject::public_method_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return change_method_visibility_checked(env, self, args, MethodVisibility::Public, false, native_exception, payload);
}

Rust::Status ModuleObject::private_class_method_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return change_method_visibility_checked(env, self, args, MethodVisibility::Private, true, native_exception, payload);
}

Rust::Status ModuleObject::public_class_method_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return change_method_visibility_checked(env, self, args, MethodVisibility::Public, true, native_exception, payload);
}

Value ModuleObject::change_method_visibility(Env *env, Args &args, MethodVisibility visibility, bool class_method) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = change_method_visibility_checked(env, this, args, visibility, class_method, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ModuleObject::private_method(Env *env, Args &&args) {
    return change_method_visibility(env, args, MethodVisibility::Private, false);
}

Value ModuleObject::protected_method(Env *env, Args &&args) {
    return change_method_visibility(env, args, MethodVisibility::Protected, false);
}

Value ModuleObject::public_method(Env *env, Args &&args) {
    return change_method_visibility(env, args, MethodVisibility::Public, false);
}

Value ModuleObject::private_class_method(Env *env, Args &&args) {
    return change_method_visibility(env, args, MethodVisibility::Private, true);
}

Value ModuleObject::public_class_method(Env *env, Args &&args) {
    return change_method_visibility(env, args, MethodVisibility::Public, true);
}

extern "C" Rust::Status nat_rust_update_named_method_visibility(Env *env, uint64_t receiver, SymbolObject *name, uint32_t visibility, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(receiver).as_module()->set_method_visibility(env, name, static_cast<MethodVisibility>(visibility));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

void ModuleObject::set_method_visibility(Env *env, SymbolObject *name, MethodVisibility visibility) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    auto method_info = find_method(env, name);
    assert_method_defined(env, name, method_info);
    GlobalEnv::the()->increment_method_cache_version();
    nat_rust_method_table_set(&m_methods, name, method_info.method(), static_cast<uint32_t>(visibility));
}

extern "C" Rust::Status nat_rust_check_module_function_receiver(Env *env, uint64_t owner, bool named, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *module = nat_llvm_unpack(owner).as_module();
        if (module->type() == Object::Type::Class)
            env->raise("TypeError", "module_function must be called for modules");
        if (named)
            module->assert_not_frozen(env, module);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_check_module_function_singleton(Env *env, uint64_t owner, uint64_t singleton, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(singleton).as_class()->assert_not_frozen(env, nat_llvm_unpack(owner));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_apply_resolved_module_function(Env *, uint64_t, SymbolObject *, Method *, bool copy, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_apply_module_function_under_lock(Env *env, uint64_t owner, SymbolObject *name, bool copy, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto *module = nat_llvm_unpack(owner).as_module();
        auto method = module->find_method(env, name);
        if (!method)
            method = GlobalEnv::the()->Object()->find_method(env, name);
        module->assert_method_defined(env, name, method);
        if (!copy && method.visibility() == MethodVisibility::Private)
            return Rust::Status::Ok;
        return nat_rust_apply_resolved_module_function(env, owner, name, method.method(), copy, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_module_function(Env *, uint64_t, const Args *, size_t, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ModuleObject::module_function_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_module_function(env, nat_llvm_pack(self), &args, args.size(), native_exception, payload);
}

Value ModuleObject::module_function(Env *env, Args &&args) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = module_function_checked(env, this, std::move(args), nullptr, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Keep these tags in sync with ConstantMutation in constant.rs.
enum class ConstantMutation : uint32_t {
    Remove,
    Private,
    Public,
    Deprecate,
};

extern "C" Rust::Status nat_rust_validate_constant_name(Env *env, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (!name->is_constant_name())
            env->raise_name_error(name, "wrong constant name {}", name->string());
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_constant_not_defined(Env *env, uint64_t owner, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto *module = nat_llvm_unpack(owner).as_module();
        env->raise_name_error(name, "constant {}::{} not defined", module->inspect_module(), name->string());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_warn_deprecated_constant(Env *env, uint64_t owner, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *module = nat_llvm_unpack(owner).as_module();
        if (module == GlobalEnv::the()->Object())
            env->deprecation_warn("constant ::{} is deprecated", name->string());
        else
            env->deprecation_warn("constant {}::{} is deprecated", module->inspect_module(), name->string());
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_apply_constant_mutation(Env *, uint64_t owner, Rust::Constants *, SymbolObject *, ConstantMutation, bool *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_apply_constant_mutation_locked(Env *env, uint64_t owner, SymbolObject *name, ConstantMutation operation, bool *deprecated, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto *module = nat_llvm_unpack(owner).as_module();
        return nat_rust_apply_constant_mutation(env, owner, module->constants_table(), name, operation, deprecated, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_mutate_constants(Env *, uint64_t owner, const Args *, size_t, ConstantMutation, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ModuleObject::deprecate_constant_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_mutate_constants(env, nat_llvm_pack(self), &args, args.size(), ConstantMutation::Deprecate, native_exception, payload);
}

Rust::Status ModuleObject::private_constant_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_mutate_constants(env, nat_llvm_pack(self), &args, args.size(), ConstantMutation::Private, native_exception, payload);
}

Rust::Status ModuleObject::public_constant_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_mutate_constants(env, nat_llvm_pack(self), &args, args.size(), ConstantMutation::Public, native_exception, payload);
}

Rust::Status ModuleObject::remove_const_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_mutate_constants(env, nat_llvm_pack(self), &args, args.size(), ConstantMutation::Remove, native_exception, payload);
    },
        native_exception, payload);
}

Value ModuleObject::alias_method(Env *env, Value new_name_value, Value old_name_value) {
    auto new_name = new_name_value.to_symbol(env, Value::Conversion::NullAllowed);
    if (!new_name) {
        env->raise("TypeError", "{} is not a symbol", new_name_value.inspected(env));
    }
    auto old_name = old_name_value.to_symbol(env, Value::Conversion::NullAllowed);
    if (!old_name) {
        env->raise("TypeError", "{} is not a symbol", old_name_value.inspected(env));
    }
    make_method_alias(env, new_name, old_name);
    return new_name;
}

Rust::Status ModuleObject::alias_method_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        args.ensure_argc_is(env, 2);
        return nat_llvm_pack(self.as_module()->alias_method(env, args[0], args[1]));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_module_mutate_methods(Env *, uint64_t, const Args *, size_t, bool remove, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_module_undefine_method(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ModuleObject::undefine_method_checked(Env *env, Value name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_module_undefine_method(env, nat_llvm_pack(this), nat_llvm_pack(name), native_exception, payload);
}

Rust::Status ModuleObject::remove_method_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_module_mutate_methods(env, nat_llvm_pack(self), &args, args.size(), true, native_exception, payload);
}

Rust::Status ModuleObject::undef_method_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_module_mutate_methods(env, nat_llvm_pack(self), &args, args.size(), false, native_exception, payload);
}

Value ModuleObject::remove_method(Env *env, Args &&args) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = remove_method_checked(env, this, std::move(args), nullptr, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ModuleObject::undef_method(Env *env, Args &&args) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = undef_method_checked(env, this, std::move(args), nullptr, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ModuleObject::ruby2_keywords(Env *env, Value name) {
    if (name.is_string()) {
        name = name.as_string()->to_sym(env);
    } else if (!name.is_symbol()) {
        env->raise("TypeError", "{} is not a symbol nor a string", name.inspected(env));
    }

    auto method_wrapper = [](Env *env, Value self, Args &&args, Block *block) -> Value {
        auto kwargs = args.has_keyword_hash() ? args.pop_keyword_hash() : HashObject::create();
        auto new_args = args.to_array_for_block(env, 0, -1, true);
        if (!kwargs->is_empty())
            new_args->push(HashObject::ruby2_keywords_hash(env, kwargs));
        auto old_method = env->outer()->var_get("old_method", 1).as_unbound_method();
        return old_method->bind_call(env, self, std::move(new_args), block);
    };

    OwnedPtr<Env> inner_env { Env::create(*env) };
    inner_env->var_set("old_method", 1, true, instance_method(env, name));
    undef_method(env, { name });
    define_method(env, name.as_symbol(), Block::create(std::move(inner_env), this, method_wrapper, -1));

    return Value::nil();
}

void ModuleObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto status = nat_rust_trace_module_owner(m_identity, &visitor, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
    }
    {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto status = nat_rust_trace_module_ancestry(m_ancestry, &visitor, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
    }
    if (m_constants) {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto status = nat_rust_trace_constant_table(m_constants, &visitor, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
    }
    if (m_methods) {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto status = nat_rust_trace_method_table(m_methods, &visitor, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
    }
    if (m_method_cache) {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto status = nat_rust_trace_method_cache(m_method_cache, &visitor, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
    }
    if (m_class_vars) {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto status = nat_rust_trace_cvars(m_class_vars, &visitor, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
    }
}

}
