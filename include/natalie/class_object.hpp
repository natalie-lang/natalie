#pragma once

#include <assert.h>

#include "natalie/block.hpp"
#include "natalie/env.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/module_object.hpp"
#include "natalie/object.hpp"

namespace Natalie {

namespace Rust {
    // Shared with src/class_object.rs for the native class accessors.
    struct ClassData {
        Object *attached_object;
        ObjectType object_type;
        bool singleton;
        bool initialized;
        bool iclass;
        void *allocation_hook;
    };
}

extern "C" const Rust::ClassData *nat_rust_class_data(const ClassObject *) noexcept;
extern "C" Rust::Status nat_rust_finish_subclass(ClassObject *, ClassObject *, ClassObject *, const String *, size_t, std::exception_ptr *, uint64_t *) noexcept;

class ClassObject : public ModuleObject {
public:
    static ClassObject *create();
    static ClassObject *create(ClassObject *klass);
    static ClassObject *create(const ClassObject &other);

    ClassObject *superclass(Env *);
    Rust::Status superclass_checked(Env *, std::exception_ptr *, uint64_t *) noexcept;

    ClassObject *subclass(Env *env, const char *name) {
        return subclass(env, name, object_type());
    }

    ClassObject *subclass(Env *env, const char *name, Type object_type) {
        return subclass(env, String(name), object_type);
    }

    ClassObject *subclass(Env *env, String name) {
        return subclass(env, name, object_type());
    }

    ClassObject *subclass(Env *, String, Type);
    static ClassObject *subclass_from_value(Env *, Value, const char *);

    void initialize_subclass(ClassObject *, Env *, String, Optional<Type> = {});
    void initialize_subclass_without_checks(ClassObject *, Env *, String, Optional<Type> = {});

    static ClassObject *bootstrap_class_class(Env *);
    static ClassObject *bootstrap_basic_object(Env *, ClassObject *);

    Type object_type() { return class_data().object_type; }
    void set_object_type(Type type) { class_data().object_type = type; }

    Value initialize(Env *, Optional<Value>, Block *);
    using AllocFunc = Value (*)(Env *, Value);
    AllocFunc alloc_func() const { return reinterpret_cast<AllocFunc>(class_data().allocation_hook); }
    void set_alloc_func(AllocFunc func) { class_data().allocation_hook = reinterpret_cast<void *>(func); }

    bool is_singleton() const { return class_data().singleton; }
    bool is_iclass_node() const { return class_data().iclass; }
    void mark_iclass_node() { class_data().iclass = true; }
    void set_is_singleton(bool is_singleton) { class_data().singleton = is_singleton; }

    // For a singleton class, the object/class/module it is the singleton of.
    // Cvars assigned inside `class << foo` blocks belong on the attached object,
    // matching Ruby's lexical-scope semantics for class variables.
    Object *attached_object() const { return class_data().attached_object; }
    void set_attached_object(Object *obj) { class_data().attached_object = obj; }

    void visit_children(Visitor &) const;

    String backtrace_name() const;

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<ClassObject {h} name=\"{}\">", this, name().value_or("none"));
    }

protected:
    ClassObject() = delete;

    // Rust::ClassData follows ModuleData.
    Rust::ClassData &class_data() const {
        return *reinterpret_cast<Rust::ClassData *>(reinterpret_cast<uintptr_t>(this) + sizeof(Object) + sizeof(ModuleData));
    }

    static constexpr size_t allocation_size = sizeof(Object) + sizeof(ModuleData) + sizeof(Rust::ClassData);
    static ClassObject *allocate_class(ClassObject *klass, size_t size);

private:
    friend const Rust::ClassData *nat_rust_class_data(const ClassObject *) noexcept;
    friend Rust::Status nat_rust_finish_subclass(ClassObject *, ClassObject *, ClassObject *, const String *, size_t, std::exception_ptr *, uint64_t *) noexcept;

    static ClassObject *validate_superclass(Env *, Value);
    ClassObject *allocate_subclass(Env *, String, Type);
    Rust::Status initialize_checked(Env *, Optional<Value>, Block *, std::exception_ptr *, uint64_t *) noexcept;
};

}
