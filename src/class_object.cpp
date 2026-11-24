#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

static_assert(sizeof(Rust::ClassData) == 24 && alignof(Rust::ClassData) == 8);
static_assert(offsetof(Rust::ClassData, attached_object) == 0 && offsetof(Rust::ClassData, object_type) == 8);
static_assert(offsetof(Rust::ClassData, singleton) == 12 && offsetof(Rust::ClassData, initialized) == 13);
static_assert(offsetof(Rust::ClassData, allocation_hook) == 16);

extern "C" void nat_rust_init_class_data(Rust::ClassData *, ObjectType) noexcept;
extern "C" void nat_rust_copy_class_data(Rust::ClassData *, const Rust::ClassData *) noexcept;
extern "C" void nat_rust_mark_class_initialized(Rust::ClassData *, ObjectType) noexcept;
extern "C" Rust::Status nat_rust_trace_class_data(const Rust::ClassData *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

ClassObject::ClassObject(ClassObject *klass)
    : ModuleObject { Object::Type::Class, klass } {
    nat_rust_init_class_data(&m_class_data, Type::Object);
}

ClassObject::ClassObject(const ClassObject &other)
    : ModuleObject { other } {
    nat_rust_copy_class_data(&m_class_data, &other.m_class_data);
}

extern "C" const Rust::ClassData *nat_rust_class_data(const ClassObject *klass) noexcept {
    return &klass->m_class_data;
}

extern "C" Rust::Status nat_rust_uninitialized_class(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "uninitialized class");
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_class_superclass(Env *, const Rust::ClassData *, ClassObject *parent, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ClassObject::superclass_checked(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return nat_rust_class_superclass(env, &m_class_data, chain_super(), native_exception, payload);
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

extern "C" const Rust::ClassData *nat_rust_read_superclass_data(uint64_t value) noexcept {
    auto superclass = nat_llvm_unpack(value);
    return superclass.is_class() ? nat_rust_class_data(superclass.as_class()) : nullptr;
}

// Keep these tags in sync with src/class_object.rs.
enum class ClassInitializationError : uint32_t {
    AlreadyInitialized,
    NonClassSuperclass,
    ClassSuperclass,
    SingletonSuperclass,
};

extern "C" Rust::Status nat_rust_class_initialization_error(Env *env, uint64_t superclass_bits, ClassInitializationError error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case ClassInitializationError::AlreadyInitialized:
            env->raise("TypeError", "already initialized class");
        case ClassInitializationError::NonClassSuperclass:
            env->raise("TypeError", "superclass must be an instance of Class (given an instance of {})", nat_llvm_unpack(superclass_bits).klass()->inspect_module());
        case ClassInitializationError::ClassSuperclass:
            env->raise("TypeError", "can't make subclass of Class");
        case ClassInitializationError::SingletonSuperclass:
            env->raise("TypeError", "can't make subclass of singleton class");
        }
        NAT_UNREACHABLE();
    },
        native_exception, payload);
}

extern "C" ClassObject *nat_rust_subclass_parent(ClassObject *parent, const Rust::ClassData **data) noexcept {
    *data = nat_rust_class_data(parent);
    return parent->singleton_class();
}

extern "C" Rust::Status nat_rust_create_singleton_subclass(ClassObject *parent_singleton, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(ClassObject::create(parent_singleton));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_finish_subclass(ClassObject *subclass, ClassObject *parent, ClassObject *singleton, const String *name, size_t singleton_depth, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (singleton)
            subclass->set_singleton_class(singleton);
        if (name && !name->is_empty()) {
            String full_name;
            for (size_t depth = 0; depth < singleton_depth; ++depth)
                full_name.append("#<Class:");
            full_name.append(*name);
            full_name.append_char('>', singleton_depth);
            subclass->set_name(std::move(full_name));
        }
        subclass->set_chain_super(parent);
        return reinterpret_cast<uintptr_t>(&subclass->m_class_data);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_validate_superclass(Env *, uint64_t superclass, uint64_t class_class, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_class_initialize(Env *, uint64_t self, const Rust::ClassData *, uint64_t superclass, uint64_t class_class, Block *, std::exception_ptr *, uint64_t *) noexcept;

ClassObject *ClassObject::validate_superclass(Env *env, Value superclass) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_validate_superclass(env, nat_llvm_pack(superclass), nat_llvm_pack(GlobalEnv::the()->Class()), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_class();
}

Rust::Status ClassObject::initialize_checked(Env *env, Optional<Value> superclass, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    auto *global = GlobalEnv::the();
    return nat_rust_class_initialize(env, nat_llvm_pack(this), &m_class_data, nat_llvm_pack(superclass.value_or(global->Object())), nat_llvm_pack(global->Class()), block, native_exception, payload);
}

Rust::Status ClassObject::initialize_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        Optional<Value> superclass;
        if (args.size() != 0)
            superclass = args[0];
        return self.as_class()->initialize_checked(env, superclass, block, native_exception, payload);
    },
        native_exception, payload);
}

Value ClassObject::initialize(Env *env, Optional<Value> superclass, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = initialize_checked(env, superclass, block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

ClassObject *ClassObject::subclass(Env *env, String name, Type object_type) {
    validate_superclass(env, this);
    return allocate_subclass(env, std::move(name), object_type);
}

ClassObject *ClassObject::subclass_from_value(Env *env, Value superclass, const char *name) {
    auto *parent = validate_superclass(env, superclass);
    return parent->allocate_subclass(env, name, parent->object_type());
}

ClassObject *ClassObject::allocate_subclass(Env *env, String name, Type object_type) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    ClassObject *subclass = ClassObject::create(klass());
    initialize_subclass_without_checks(subclass, env, std::move(name), object_type);
    return subclass;
}

void ClassObject::initialize_subclass(ClassObject *subclass, Env *env, String name, Optional<Type> object_type) {
    validate_superclass(env, this);
    initialize_subclass_without_checks(subclass, env, std::move(name), object_type);
}

extern "C" Rust::Status nat_rust_initialize_subclass(ClassObject *, ClassObject *, const String *, ObjectType, bool has_type, std::exception_ptr *, uint64_t *) noexcept;

void ClassObject::initialize_subclass_without_checks(ClassObject *subclass, Env *env, const String name, Optional<Type> object_type) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_initialize_subclass(subclass, this, &name, object_type.value_or(Type::Object), object_type.has_value(), &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

ClassObject *ClassObject::bootstrap_class_class(Env *env) {
    ClassObject *Class = new ClassObject {
        reinterpret_cast<ClassObject *>(-1)
    };
    Class->set_klass(Class);
    nat_rust_mark_class_initialized(&Class->m_class_data, Type::Class);
    Class->set_name("Class");
    return Class;
}

ClassObject *ClassObject::bootstrap_basic_object(Env *env, ClassObject *Class) {
    ClassObject *BasicObject = ClassObject::create();
    BasicObject->set_klass(Class);
    nat_rust_mark_class_initialized(&BasicObject->m_class_data, Type::Object);
    BasicObject->set_name("BasicObject");
    auto singleton = ClassObject::create(Class);
    Class->initialize_subclass_without_checks(singleton, env, "#<Class:BasicObject>");
    BasicObject->set_singleton_class(singleton);
    return BasicObject;
}

String ClassObject::backtrace_name() const {
    auto local_name = name();
    if (!local_name)
        return inspect_module();
    return String::format("<class:{}>", local_name.value());
}

void ClassObject::visit_children(Visitor &visitor) const {
    ModuleObject::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_trace_class_data(&m_class_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

}
