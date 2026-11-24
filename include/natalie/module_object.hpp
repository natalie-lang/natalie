#pragma once

#include <assert.h>
#include <functional>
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
#include "tm/ordered_hashmap.hpp"

namespace Natalie {

using namespace TM;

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

    static Value nesting(Env *);

    Value initialize(Env *, Block *);

    Value include(Env *, Args &&args);
    void include_once(Env *, ModuleObject *);

    Value prepend(Env *, Args &&args);
    void prepend_once(Env *, ModuleObject *);

    Value extend_object(Env *, Value);

    Value is_autoload(Env *, Value) const;

    Optional<Value> handle_missing_constant(Env *, Value, ConstLookupFailureMode);

    Constant *get_constant(SymbolObject *name, ModuleObject **found_in_module) {
        auto constant = constants_table().get(name);
        if (found_in_module && constant)
            *found_in_module = defined_class();
        return constant;
    }

    // Virtual accessors that an IClassObject overrides to forward to its wrapped module.
    // For all non-iclass modules these return the module's own storage.
    virtual TM::Hashmap<SymbolObject *, MethodInfo> &methods_table() { return m_methods; }
    virtual const TM::Hashmap<SymbolObject *, MethodInfo> &methods_table() const { return m_methods; }
    virtual TM::Hashmap<SymbolObject *, Constant *> &constants_table() { return m_constants; }
    virtual const TM::Hashmap<SymbolObject *, Constant *> &constants_table() const { return m_constants; }
    virtual TM::OrderedHashmap<SymbolObject *, Optional<Value>> &class_vars_table() { return m_class_vars; }
    virtual const TM::OrderedHashmap<SymbolObject *, Optional<Value>> &class_vars_table() const { return m_class_vars; }

    // For iclasses, returns the wrapped module; otherwise returns `this`. Use this
    // when reporting the owner of a method or constant to user code so that iclasses
    // never leak.
    virtual ModuleObject *defined_class() { return this; }

    virtual bool is_iclass() const { return false; }
    Constant *find_constant_in_modules(Env *, SymbolObject *, ConstLookupSearchMode, ModuleObject **);
    Constant *find_constant_in_class_hierarchy(Env *, SymbolObject *, ConstLookupSearchMode, bool, ModuleObject **);

    Optional<Value> const_get(SymbolObject *) const;
    Value const_get(Env *, Value, Optional<Value> = {});
    Value const_fetch(SymbolObject *) const;
    Value const_set(SymbolObject *, Value);
    Value const_set(SymbolObject *, MethodFnPtr, StringObject *);
    Value const_set(SymbolObject *, Block *, StringObject *);
    Value const_set(Env *, Value, Value);

    void remove_const(SymbolObject *);
    Value remove_const(Env *, Value);
    Value constants(Env *, Optional<Value>) const;
    Value const_missing(Env *, Value);

    void make_method_alias(Env *, SymbolObject *, SymbolObject *);
    void method_alias(Env *, SymbolObject *, SymbolObject *);

    void prepare_body_env(Env *caller, Env &body_env);
    void reset_body_defaults();

    Optional<String> name() const {
        return m_name;
    }

    void set_name(String name) {
        m_name = std::move(name);
    }

    void set_name(const char *name) {
        assert(name);
        m_name = String(name);
    }

    virtual ClassObject *superclass(Env *) { return m_superclass; }
    void set_superclass_DANGEROUSLY(ClassObject *superclass) { m_superclass = superclass; }

    // Raw next-node pointer for walks that need to traverse iclass nodes (find_method,
    // ancestors, etc.). Differs from `superclass()` which skips iclasses.
    ClassObject *chain_super() const { return m_superclass; }
    void set_chain_super(ClassObject *s) { m_superclass = s; }

    // Set on the first prepend into this module/class. Points at the origin iclass
    // that holds the original method table so prepended modules' `super` calls find it.
    ClassObject *origin() const { return m_origin; }
    void set_origin(ClassObject *origin) { m_origin = origin; }

    // True for a class that has been prepended into and is now a "hollow" wrapper
    // — chain walks should skip it and read from the origin iclass instead.
    bool is_origin_hollow() const;

    ModuleObject *owner() const { return m_owner; }

    void included_modules(Env *, ArrayObject *);
    Value included_modules(Env *);
    bool does_include_module(Env *, Value);

    virtual Optional<Value> cvar_get_maybe(Env *, SymbolObject *) override;
    virtual Value cvar_set(Env *, SymbolObject *, Value) override;

    // For a singleton class of a class/module, returns the attached object so
    // class variables track the lexical scope rather than landing on the singleton.
    ModuleObject *cvar_scope_target();
    bool class_variable_defined(Env *, Value);
    Value class_variable_get(Env *, Value);
    Value class_variable_set(Env *, Value, Value);
    ArrayObject *class_variables(Optional<Value> = {}) const;
    Value remove_class_variable(Env *, Value);

    Value define_method(Env *, Value, Optional<Value>, Block *);
    SymbolObject *define_method(Env *, SymbolObject *, LexicalScope *, MethodFnPtr, int, int, MethodVisibility, const ParamDescriptor * = nullptr);
    SymbolObject *define_method(Env *, SymbolObject *, LexicalScope *, MethodFnPtr, int, int = 0, const ParamDescriptor * = nullptr);
    SymbolObject *define_method(Env *, SymbolObject *, MethodFnPtr, int, int, MethodVisibility, const ParamDescriptor * = nullptr);
    SymbolObject *define_method(Env *, SymbolObject *, MethodFnPtr, int, int = 0, const ParamDescriptor * = nullptr);
    SymbolObject *define_method(Env *, SymbolObject *, Block *);
    SymbolObject *undefine_method(Env *, SymbolObject *);

    void methods(Env *, ArrayObject *, bool = true);
    void define_method(Env *, SymbolObject *, Method *, MethodVisibility);
    MethodInfo find_method(Env *, SymbolObject *, ModuleObject ** = nullptr, const Method * = nullptr, bool * = nullptr);
    MethodInfo find_method(Env *, SymbolObject *, const Method *);
    void assert_method_defined(Env *, SymbolObject *, MethodInfo);

    Value instance_method(Env *, Value);
    Value public_instance_method(Env *, Value);

    Value instance_methods(Env *, Optional<Value>, std::function<bool(MethodVisibility)>);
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

    Value private_method(Env *, Args &&) override;
    Value protected_method(Env *, Args &&) override;
    Value public_method(Env *, Args &&);
    Value private_class_method(Env *, Args &&);
    Value public_class_method(Env *, Args &&);
    void set_method_visibility(Env *, Args &&, MethodVisibility);
    void set_method_visibility(Env *, SymbolObject *, MethodVisibility);
    Value module_function(Env *, Args &&) override;

    Value deprecate_constant(Env *, Args &&);
    Value private_constant(Env *, Args &&);
    Value public_constant(Env *, Args &&);

    bool const_defined(Env *, Value, Optional<Value> = {});
    Value alias_method(Env *, Value, Value);
    Value remove_method(Env *, Args &&);
    Value undef_method(Env *, Args &&);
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
    ClassObject *as_class();

    void cache_method(SymbolObject *, MethodInfo, Env *);

    void splice_module_chain(ModuleObject *source, ModuleObject *insertion, bool search_super);

protected:
    ModuleObject();
    ModuleObject(const char *);
    ModuleObject(Type, ClassObject *);

    ModuleObject(ClassObject *klass)
        : ModuleObject { Type::Module, klass } { }

    ModuleObject(const ModuleObject &other)
        : Object { other.type(), other.klass() }
        , m_constants { other.m_constants }
        , m_superclass { other.m_superclass }
        , m_owner { other.m_owner }
        , m_methods { other.m_methods }
        , m_class_vars { other.m_class_vars } { }

    TM::Hashmap<SymbolObject *, Constant *> m_constants {};
    Optional<String> m_name {};
    ClassObject *m_superclass { nullptr };
    ClassObject *m_origin { nullptr };
    ModuleObject *m_owner { nullptr };
    TM::Hashmap<SymbolObject *, MethodInfo> m_method_cache {};
    int m_method_cache_version { 0 };
    TM::Hashmap<SymbolObject *, MethodInfo> m_methods {};
    TM::OrderedHashmap<SymbolObject *, Optional<Value>> m_class_vars {};
    // Every iclass currently wrapping this module in some other class's super chain.
    // Used to propagate late includes/prepends back into already-including classes.
    // Strong-references each iclass and (transitively) its includer class — a class
    // that includes a module is kept alive as long as the module is.
    Vector<IClassObject *> m_iclasses {};
    MethodVisibility m_method_visibility { MethodVisibility::Public };
    bool m_module_function { false };
};

}
