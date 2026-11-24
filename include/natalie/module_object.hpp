#pragma once

#include <assert.h>
#include <cstddef>
#include <string.h>

#include "natalie/constant.hpp"
#include "natalie/env.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/lexical_scope.hpp"
#include "natalie/macros.hpp"
#include "natalie/method_info.hpp"
#include "natalie/method_visibility.hpp"
#include "natalie/object.hpp"
#include "tm/optional.hpp"

namespace Natalie {

namespace Rust {
    struct ClassVariables;
    struct Constants;
    struct MethodCache;
    struct MethodTable;
    struct ModuleEvalDefaults {
        MethodVisibility visibility;
        bool module_function;
    };
}

using namespace TM;

extern "C" Rust::Status nat_rust_define_copied_method(Env *, uint64_t, SymbolObject *, Method *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_mutate_method_under_lock(Env *, uint64_t, SymbolObject *, bool, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::ModuleEvalDefaults *nat_rust_method_definition_defaults(uint64_t) noexcept;
extern "C" Rust::Status nat_rust_insert_mixin_node(ModuleObject *, ModuleObject *, ModuleObject *, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" const void *nat_rust_module_ancestry(const ModuleObject *) noexcept;
extern "C" void nat_rust_attach_constant_owner(ModuleObject *, ModuleObject *) noexcept;

class ModuleObject : public Object {
public:
    static ModuleObject *create() {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ModuleObject();
    }

    static ModuleObject *create(const char *name) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ModuleObject(name);
    }

    static ModuleObject *create(Type type, ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ModuleObject(type, klass);
    }

    static ModuleObject *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ModuleObject(klass);
    }

    static ModuleObject *create(const ModuleObject &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ModuleObject(other);
    }

    Object &operator=(Object &&other) = delete;
    ~ModuleObject() override;

    static Value nesting(Env *);

    Value initialize(Env *, Block *);
    static Rust::Status initialize_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    Value include(Env *, Args &&args);
    static Rust::Status include_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    void include_once(Env *, ModuleObject *);

    Value prepend(Env *, Args &&args);
    static Rust::Status prepend_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    void prepend_once(Env *, ModuleObject *);

    Value append_features(Env *, Value);
    Value prepend_features(Env *, Value);
    Value mixin_notification(Value) { return Value::nil(); }
    Value extend_object(Env *, Value);

    static Rust::Status autoload_query_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Rust::Status register_autoload_checked(Env *, SymbolObject *, Block *, StringObject *, std::exception_ptr *, uint64_t *) noexcept;

    Optional<Value> handle_missing_constant(Env *, Value, ConstLookupFailureMode);
    Rust::Status handle_missing_constant_checked(Env *, Value, ConstLookupFailureMode, Optional<Value> *, std::exception_ptr *, uint64_t *) noexcept;

    Constant *get_constant(SymbolObject *, ModuleObject **found_in_module);

    // Virtual accessors that an IClassObject overrides to forward to its wrapped module.
    // For all non-iclass modules these return the module's own storage.
    virtual const Rust::MethodTable *methods_table() const { return m_methods; }
    ArrayObject *snapshot_method_names(uint32_t visibility_mask) const;
    virtual Rust::Constants *&constants_table() { return m_constants; }
    virtual const Rust::Constants *constants_table() const { return m_constants; }
    virtual Rust::ClassVariables *&class_vars_table() { return m_class_vars; }
    virtual const Rust::ClassVariables *class_vars_table() const { return m_class_vars; }

    // For iclasses, returns the wrapped module; otherwise returns `this`. Use this
    // when reporting the owner of a method or constant to user code so that iclasses
    // never leak.
    virtual ModuleObject *defined_class() { return this; }

    virtual bool is_iclass() const { return false; }
    Constant *find_constant_in_class_hierarchy(SymbolObject *, bool include_object, ModuleObject **);

    Optional<Value> const_get(SymbolObject *) const;
    Value const_get(Env *, Value, Optional<Value> = {});
    static Rust::Status const_get_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value const_fetch(SymbolObject *) const;
    Value const_set(SymbolObject *, Value);
    Value const_set(SymbolObject *, MethodFnPtr, StringObject *);
    Value const_set(SymbolObject *, Block *, StringObject *);
    static Rust::Status const_set_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    void remove_const(SymbolObject *);
    static Rust::Status remove_const_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value constants(Env *, Optional<Value>) const;
    Value const_missing(Env *, Value);

    void make_method_alias(Env *, SymbolObject *, SymbolObject *);
    void method_alias(Env *, SymbolObject *, SymbolObject *);

    void prepare_body_env(Env *caller, Env &body_env);
    void reset_body_defaults();

    Optional<String> name() const {
        return m_name;
    }

    bool has_name() const { return m_name.has_value(); }

    void set_name(String name) {
        m_name = std::move(name);
    }

    void set_name(const char *name) {
        assert(name);
        m_name = String(name);
    }

    virtual ClassObject *superclass(Env *) { return chain_super(); }
    void set_superclass_DANGEROUSLY(ClassObject *superclass) { set_chain_super(superclass); }

    // Raw next-node pointer for walks that need to traverse iclass nodes (find_method,
    // ancestors, etc.). Differs from `superclass()` which skips iclasses.
    ClassObject *chain_super() const;
    void set_chain_super(ClassObject *);

    // Set on the first prepend into this module/class. Points at the origin iclass
    // that holds the original method table so prepended modules' `super` calls find it.
    ClassObject *origin() const;

    // True for a class that has been prepended into and is now a "hollow" wrapper
    // — chain walks should skip it and read from the origin iclass instead.
    bool is_origin_hollow() const;

    ModuleObject *owner() const { return m_owner; }

    Value included_modules(Env *);
    bool does_include_module(Env *, Value);

    virtual Optional<Value> cvar_get_maybe(Env *, SymbolObject *) override;
    virtual Value cvar_set(Env *, SymbolObject *, Value) override;

    // For a singleton class of a class/module, returns the attached object so
    // class variables track the lexical scope rather than landing on the singleton.
    ModuleObject *cvar_scope_target();
    static Rust::Status class_variable_defined_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status class_variable_get_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status class_variable_set_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    ArrayObject *class_variables(Optional<Value> = {});
    static Rust::Status remove_class_variable_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    Value define_method(Env *, Value, Optional<Value>, Block *);
    static Rust::Status define_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    SymbolObject *define_method(Env *, SymbolObject *, LexicalScope *, MethodFnPtr, int, int, MethodVisibility, const ParamDescriptor * = nullptr, CheckedMethodFnPtr = nullptr);
    SymbolObject *define_method(Env *, SymbolObject *, LexicalScope *, MethodFnPtr, int, int = 0, const ParamDescriptor * = nullptr);
    SymbolObject *define_method(Env *, SymbolObject *, MethodFnPtr, int, int, MethodVisibility, const ParamDescriptor * = nullptr);
    SymbolObject *define_method(Env *, SymbolObject *, MethodFnPtr, int, int = 0, const ParamDescriptor * = nullptr);
    SymbolObject *define_method(Env *, SymbolObject *, Block *);
    SymbolObject *define_checked_method(Env *, SymbolObject *, CheckedMethodFnPtr, int);
    SymbolObject *undefine_method(Env *, SymbolObject *);
    Rust::Status undefine_method_checked(Env *, Value, std::exception_ptr *, uint64_t *) noexcept;

    void define_method(Env *, SymbolObject *, Method *, MethodVisibility);
    MethodInfo find_method(Env *, SymbolObject *, ModuleObject ** = nullptr, const Method * = nullptr, bool * = nullptr);
    MethodInfo find_method(Env *, SymbolObject *, const Method *);
    void assert_method_defined(Env *, SymbolObject *, MethodInfo);

    Value instance_method(Env *, Value);
    Value public_instance_method(Env *, Value);

    Value instance_methods(Env *, Optional<Value>);
    Value private_instance_methods(Env *, Optional<Value>);
    Value protected_instance_methods(Env *, Optional<Value>);
    Value public_instance_methods(Env *, Optional<Value>);

    ArrayObject *ancestors(Env *);
    bool ancestors_includes(Env *, ModuleObject *);
    bool is_subclass_of(ModuleObject *);

    bool is_method_defined(Env *, Value);

    String inspect_module() const;
    Value inspect(Env *) const;
    Value name(Env *) const;
    Optional<String> name() { return m_name; }
    virtual String backtrace_name() const;

    ArrayObject *attr(Env *, Args &&);
    ArrayObject *attr_reader(Env *, Args &&);
    SymbolObject *attr_reader(Env *, Value);
    ArrayObject *attr_writer(Env *, Args &&);
    SymbolObject *attr_writer(Env *, Value);
    ArrayObject *attr_accessor(Env *, Args &&);

    static Value attr_reader_block_fn(Env *, Value, Args &&, Block *);
    static Value attr_writer_block_fn(Env *, Value, Args &&, Block *);

    Value module_eval(Env *, Block *);
    Value module_exec(Env *, Args &&, Block *);
    static Rust::Status module_eval_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status module_exec_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    Value private_method(Env *, Args &&) override;
    Value protected_method(Env *, Args &&) override;
    Value public_method(Env *, Args &&);
    Value private_class_method(Env *, Args &&);
    Value public_class_method(Env *, Args &&);
    static Rust::Status private_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status protected_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status public_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status private_class_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status public_class_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    void set_method_visibility(Env *, SymbolObject *, MethodVisibility);
    Value module_function(Env *, Args &&) override;
    static Rust::Status module_function_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    static Rust::Status deprecate_constant_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status private_constant_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status public_constant_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    static Rust::Status const_defined_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value alias_method(Env *, Value, Value);
    static Rust::Status alias_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value remove_method(Env *, Args &&);
    Value undef_method(Env *, Args &&);
    static Rust::Status remove_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status undef_method_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value ruby2_keywords(Env *, Value);

    bool eqeqeq(Env *env, Value other) {
        return other.is_a(env, this);
    }

    Value lt(Env *, Value);
    Value lte(Env *, Value);
    Value gt(Env *, Value);
    Value gte(Env *, Value);
    Value cmp(Env *, Value);

    virtual void visit_children(Visitor &) const override;

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<ModuleObject {h} name=\"{}\">", this, m_name.value_or("none"));
    }

private:
    Rust::Status const_get_path(Env *, Value, Optional<Value>, std::exception_ptr *, uint64_t *) noexcept;
    Constant *get_own_constant(SymbolObject *) const;
    ClassObject *as_class();

protected:
    ModuleObject();
    ModuleObject(const char *);
    ModuleObject(Type, ClassObject *);

    ModuleObject(ClassObject *klass)
        : ModuleObject { Type::Module, klass } { }

    ModuleObject(const ModuleObject &);

    Rust::Constants *m_constants { nullptr };
    Optional<String> m_name {};
    // Capacity and alignment are checked by ModuleAncestry in Rust.
    alignas(void *) std::byte m_ancestry[5 * sizeof(void *)];
    ModuleObject *m_owner { nullptr };
    Rust::MethodCache *m_method_cache { nullptr };
    Rust::MethodTable *m_methods { nullptr };
    Rust::ClassVariables *m_class_vars { nullptr };
    Rust::ModuleEvalDefaults &definition_defaults();
    Value change_method_visibility(Env *, Args &, MethodVisibility, bool class_method);
    void install_method_body(Env *, SymbolObject *, Method *, MethodVisibility);
    friend Rust::Status nat_rust_define_copied_method(Env *, uint64_t, SymbolObject *, Method *, std::exception_ptr *, uint64_t *) noexcept;
    friend Rust::Status nat_rust_mutate_method_under_lock(Env *, uint64_t, SymbolObject *, bool, bool, std::exception_ptr *, uint64_t *) noexcept;
    friend Rust::ModuleEvalDefaults *nat_rust_method_definition_defaults(uint64_t) noexcept;
    friend Rust::Status nat_rust_insert_mixin_node(ModuleObject *, ModuleObject *, ModuleObject *, bool, std::exception_ptr *, uint64_t *) noexcept;
    friend const void *nat_rust_module_ancestry(const ModuleObject *) noexcept;
    friend void nat_rust_attach_constant_owner(ModuleObject *, ModuleObject *) noexcept;
    Rust::ModuleEvalDefaults m_definition_defaults { MethodVisibility::Public, false };
};

}
