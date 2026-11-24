#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_uninitialized_class(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "uninitialized class");
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_class_superclass(Env *, ClassObject *parent, bool initialized, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ClassObject::superclass_checked(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return nat_rust_class_superclass(env, chain_super(), m_is_initialized, native_exception, payload);
    },
        native_exception, payload);
}

ClassObject *ClassObject::superclass(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = superclass_checked(env, &native_exception, &payload);
    auto parent = nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
    return parent.is_nil() ? nullptr : parent.as_class();
}

Value ClassObject::initialize(Env *env, Optional<Value> superclass_arg, Block *block) {
    if (m_is_initialized)
        env->raise("TypeError", "already initialized class");
    auto superclass = superclass_arg.value_or(GlobalEnv::the()->Object());
    if (!superclass.is_class())
        env->raise("TypeError", "superclass must be an instance of Class (given an instance of {})", superclass.klass()->inspect_module());
    superclass.as_class()->initialize_subclass(this, env, "", superclass.as_class()->object_type());
    ModuleObject::initialize(env, block);
    return this;
}

ClassObject *ClassObject::subclass(Env *env, String name, Type object_type) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    ClassObject *subclass = ClassObject::create(klass());
    initialize_subclass(subclass, env, name, object_type);
    return subclass;
}

void ClassObject::initialize_subclass(ClassObject *subclass, Env *env, String name, Optional<Type> object_type) {
    if (this == GlobalEnv::the()->Class())
        env->raise("TypeError", "can't make subclass of Class");
    if (m_is_singleton)
        env->raise("TypeError", "can't make subclass of singleton class");
    initialize_subclass_without_checks(subclass, env, name, object_type);
}

void ClassObject::initialize_subclass_without_checks(ClassObject *subclass, Env *env, const String name, Optional<Type> object_type) {
    if (singleton_class()) {
        String singleton_name;
        if (!name.is_empty())
            singleton_name = String::format("#<Class:{}>", name);
        auto my_singleton_class = singleton_class();
        ClassObject *singleton = ClassObject::create(my_singleton_class);
        my_singleton_class->initialize_subclass_without_checks(singleton, env, singleton_name, my_singleton_class->object_type());
        subclass->set_singleton_class(singleton);
    }
    if (!name.is_empty())
        subclass->set_name(name);
    subclass->m_superclass = this;
    if (!object_type)
        object_type = m_object_type;
    subclass->m_object_type = *object_type;
    subclass->m_is_initialized = true;
}

ClassObject *ClassObject::bootstrap_class_class(Env *env) {
    ClassObject *Class = new ClassObject {
        reinterpret_cast<ClassObject *>(-1)
    };
    Class->m_klass = Class;
    Class->m_object_type = Type::Class;
    Class->m_is_initialized = true;
    Class->set_name("Class");
    return Class;
}

ClassObject *ClassObject::bootstrap_basic_object(Env *env, ClassObject *Class) {
    ClassObject *BasicObject = ClassObject::create();
    BasicObject->m_klass = Class;
    BasicObject->m_superclass = nullptr;
    BasicObject->m_is_initialized = true;
    BasicObject->set_name("BasicObject");
    auto singleton = ClassObject::create(Class);
    Class->initialize_subclass_without_checks(singleton, env, "#<Class:BasicObject>");
    BasicObject->set_singleton_class(singleton);
    return BasicObject;
}

String ClassObject::backtrace_name() const {
    if (!m_name)
        return inspect_module();
    return String::format("<class:{}>", m_name.value());
}

void ClassObject::visit_children(Visitor &visitor) const {
    ModuleObject::visit_children(visitor);
    visitor.visit(m_attached_object);
}

}
