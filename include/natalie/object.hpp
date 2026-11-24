#pragma once

#include <assert.h>

#include "natalie/constant.hpp"
#include "natalie/env.hpp"
#include "natalie/forward.hpp"
#include "natalie/gc.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/method_visibility.hpp"
#include "natalie/object_type.hpp"
#include "natalie/value.hpp"
#include "tm/optional.hpp"

namespace Natalie {

namespace Rust {
    struct InstanceVariables;
    enum class IvarOperation : uint32_t;

    // Shared with src/object.rs for the native object accessors.
    struct ObjectData {
        ClassObject *klass;
        ObjectType type;
        ClassObject *singleton_class;
        bool frozen;
        InstanceVariables *ivars;
    };
}

extern "C" {
#include "onigmo.h"
}

extern "C" Rust::Status nat_rust_allocate_object_cell(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_access_ivar(Env *, Object *, SymbolObject *, uint64_t, Rust::IvarOperation, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void *nat_rust_singleton_object_data(ClassObject *) noexcept;

class Object : public Cell {
public:
    using Type = ObjectType;

    enum class ConstLookupSearchMode {
        NotStrict,
        Strict,
        StrictPrivate,
    };

    enum class ConstLookupFailureMode {
        None,
        Raise,
        ConstMissing,
    };

    static Object *create() {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new Object();
    }

    static Object *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new Object(klass);
    }

    static Object *create(Type type) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new Object(type);
    }

    static Object *create(Type type, ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new Object(type, klass);
    }

    static Object *create(const Object &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new Object(other);
    }

    Object &operator=(const Object &) = delete;

    Object &operator=(Object &&);
    virtual ~Object() override;

    static Value _new(Env *, Value, Args &&, Block *);
    static Rust::Status new_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Value allocate(Env *, Value, Args &&, Block *);
    static Rust::Status allocate_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    Type type() const { return m_data.type; }
    ClassObject *klass() const { return m_data.klass; }

    static Value initialize(Env *, Value);

    static SymbolObject *to_instance_variable_name(Env *, Value);

    ClassObject *singleton_class() const { return m_data.singleton_class; }
    static ClassObject *singleton_class(Env *, Value);
    static Rust::Status singleton_class_checked(Env *, Value, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status singleton_class_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    static ClassObject *subclass(Env *env, Value superklass, const char *name);

    void set_singleton_class(ClassObject *);

    void extend_once(Env *, ModuleObject *);

    static Optional<Value> const_find(Env *, Value, SymbolObject *, ConstLookupSearchMode = ConstLookupSearchMode::Strict, ConstLookupFailureMode = ConstLookupFailureMode::ConstMissing);
    static Optional<Value> const_find_with_autoload(Env *, Value, Value, SymbolObject *, ConstLookupSearchMode = ConstLookupSearchMode::Strict, ConstLookupFailureMode = ConstLookupFailureMode::ConstMissing);
    static Rust::Status const_find_with_autoload_checked(Env *, Value, Value, SymbolObject *, ConstLookupSearchMode, ConstLookupFailureMode, Optional<Value> *, std::exception_ptr *, uint64_t *) noexcept;

    static Value const_fetch(Value, SymbolObject *);
    static Value const_set(Env *, Value, SymbolObject *, Value);
    static Value const_set_not_strict(Env *, SymbolObject *, Value);
    static Value const_set(Env *, Value, SymbolObject *, MethodFnPtr, StringObject *);
    static Value const_set(Env *, Value, SymbolObject *, Block *, StringObject *);

    static ClassObject *define_class(Env *, Value, Value, SymbolObject *, ConstLookupSearchMode, Value);
    static ModuleObject *define_module(Env *, Value, Value, SymbolObject *, ConstLookupSearchMode);
    static Rust::Status define_type_checked(Env *, Value, Value, SymbolObject *, ConstLookupSearchMode, Value, bool is_module, bool explicit_superclass, std::exception_ptr *, uint64_t *) noexcept;

    static bool ivar_defined(Env *, Value, SymbolObject *);
    static Value ivar_get(Env *, Value, SymbolObject *);
    static Value ivar_set(Env *, Value, SymbolObject *, Value);

    bool ivar_defined(Env *, SymbolObject *);
    Value ivar_get(Env *, SymbolObject *);
    Value ivar_remove(Env *, SymbolObject *);
    Value ivar_set(Env *, SymbolObject *, Value);

    Value instance_variables(Env *);

    Value cvar_get(Env *, SymbolObject *);
    Value cvar_get_or_raise(Env *, SymbolObject *);
    virtual Optional<Value> cvar_get_maybe(Env *, SymbolObject *);
    virtual Value cvar_set(Env *, SymbolObject *, Value);

    static SymbolObject *define_method(Env *, Value, SymbolObject *, MethodFnPtr, int, int = 0, const ParamDescriptor * = nullptr);
    static SymbolObject *define_method(Env *, Value, SymbolObject *, Block *);
    static Rust::Status define_block_method_checked(Env *, Value, SymbolObject *, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static SymbolObject *undefine_method(Env *, Value, SymbolObject *);

    static SymbolObject *define_singleton_method(Env *, Value, SymbolObject *, MethodFnPtr, int, int = 0);
    static SymbolObject *define_singleton_method(Env *, Value, SymbolObject *, Block *);
    static SymbolObject *undefine_singleton_method(Env *, Value, SymbolObject *);

    Value main_obj_define_method(Env *, Value, Optional<Value>, Block *);
    Value main_obj_inspect(Env *);
    Value main_obj_private(Env *, Args &&);
    Value main_obj_protected(Env *, Args &&);
    Value main_obj_public(Env *, Args &&);
    Value main_obj_include(Env *, Args &&);

    virtual Value private_method(Env *, Args &&);
    virtual Value protected_method(Env *, Args &&);
    virtual Value module_function(Env *, Args &&);

    void private_method(Env *, SymbolObject *);
    void protected_method(Env *, SymbolObject *);
    void module_function(Env *, SymbolObject *);

    static void method_alias(Env *, Value, Value, Value);
    static void method_alias(Env *, Value, SymbolObject *, SymbolObject *);
    static Rust::Status method_alias_checked(Env *, Value, Value, Value, std::exception_ptr *, uint64_t *) noexcept;
    static void singleton_method_alias(Env *, Value, SymbolObject *, SymbolObject *);

    static nat_int_t object_id(const Value self) { return self.object_id(); }

    static Value itself(Value self) { return self; }

    String pointer_id() const {
        char buf[100]; // ought to be enough for anybody ;-)
        snprintf(buf, 100, "%p", this);
        return buf;
    }

    Value public_send(Env *env, SymbolObject *name, Args &&args = {}, Block *block = nullptr, Optional<Value> sent_from = {}, Rust::CheckedExit *exit = nullptr) {
        return send(env, name, std::move(args), block, MethodVisibility::Public, sent_from, exit);
    }

    Value send(Env *, SymbolObject *, Args && = {}, Block * = nullptr, MethodVisibility = MethodVisibility::Private, Optional<Value> = {}, Rust::CheckedExit * = nullptr);
    Value method_missing_send(Env *, SymbolObject *, Args &&, Block *, Rust::CheckedExit * = nullptr);
    static Rust::Status method_missing_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    Method *find_method(Env *, SymbolObject *, MethodVisibility, Optional<Value>) const;

    Value duplicate(Env *) const;
    Value clone(Env *env, Optional<Value> freeze = {});
    static Value clone_obj(Env *env, Value self, Optional<Value> freeze = {});

    void copy_instance_variables(Value);

    bool respond_to(Env *env, SymbolObject *name) { return Value(this).respond_to(env, name); }

    const char *defined(Env *, SymbolObject *, bool);
    Value defined_obj(Env *, SymbolObject *, bool = false);

    virtual ProcObject *to_proc(Env *);

    bool is_main_object() const { return this == GlobalEnv::the()->main_obj(); }

    void freeze();
    bool is_frozen() const { return type() == Type::Float || m_data.frozen; }

    static bool not_truthy(Value self) {
        return self.is_falsey();
    }

    static bool eq(Env *, Value self, Value other) { return other == self; }
    static bool equal(Value, Value);
    static bool neq(Env *env, Value self, Value other);

    static Value instance_eval(Env *, Value, Args &&, Block *);
    static Value instance_exec(Env *, Value, Args &&, Block *);
    static Rust::Status instance_eval_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status instance_exec_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Optional<Value> instance_eval_original_self();

    void assert_not_frozen(Env *);
    void assert_not_frozen(Env *, Value);

    String inspected(Env *env) { return Value(this).inspected(env); }

    Value enum_for(Env *env, const char *method, Args &&args = {});

    virtual void visit_children(Visitor &visitor) const override;

    virtual String dbg_inspect(int indent = 0) const override;

protected:
    Object();
    Object(ClassObject *);
    Object(Type);
    Object(Type, ClassObject *);
    Object(const Object &);

    void set_klass(ClassObject *klass) { m_data.klass = klass; }

private:
    friend Rust::Status nat_rust_allocate_object_cell(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
    friend Rust::Status nat_rust_access_ivar(Env *, Object *, SymbolObject *, uint64_t, Rust::IvarOperation, std::exception_ptr *, uint64_t *) noexcept;
    friend void *nat_rust_singleton_object_data(ClassObject *) noexcept;
    static Optional<Value> create_instance(ClassObject *);

    Rust::ObjectData m_data;
};

}
