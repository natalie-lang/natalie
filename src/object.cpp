#include "natalie.hpp"
#include "natalie/forward.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/method_visibility.hpp"
#include "natalie/rust_runtime.hpp"
#include <array>
#include <cctype>

namespace Natalie {

static_assert(sizeof(Rust::ObjectData) == 40 && alignof(Rust::ObjectData) == 8);
static_assert(offsetof(Rust::ObjectData, klass) == 0 && offsetof(Rust::ObjectData, type) == 8);
static_assert(offsetof(Rust::ObjectData, singleton_class) == 16 && offsetof(Rust::ObjectData, frozen) == 24);
static_assert(offsetof(Rust::ObjectData, ivars) == 32 && static_cast<int>(ObjectType::Collected) == 0);

extern "C" void nat_rust_init_object_data(Rust::ObjectData *, ClassObject *, ObjectType) noexcept;
extern "C" void nat_rust_copy_object_data(Rust::ObjectData *, const Rust::ObjectData *) noexcept;
extern "C" void nat_rust_move_object_data(Rust::ObjectData *, Rust::ObjectData *) noexcept;
extern "C" void nat_rust_copy_object_ivars(Rust::ObjectData *, const Rust::ObjectData *) noexcept;
extern "C" void nat_rust_dispose_object_data(Rust::ObjectData *) noexcept;
extern "C" void nat_rust_freeze_object_data(Rust::ObjectData *) noexcept;
extern "C" Rust::Status nat_rust_trace_object_data(const Rust::ObjectData *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_access_ivar_table(Env *, Rust::InstanceVariables **, SymbolObject *, uint64_t, Rust::IvarOperation, std::exception_ptr *, uint64_t *) noexcept;

Object::Object() {
    nat_rust_init_object_data(&m_data, GlobalEnv::the()->Object(), Type::Object);
}

Object::Object(ClassObject *klass)
    : Object { Type::Object, klass } { }

Object::Object(Type type) {
    nat_rust_init_object_data(&m_data, nullptr, type);
}

Object::Object(Type type, ClassObject *klass) {
    assert(klass);
    nat_rust_init_object_data(&m_data, klass, type);
}

Object::Object(const Object &other) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_copy_object_data(&m_data, &other.m_data);
}

Object &Object::operator=(Object &&other) {
    if (this != &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        nat_rust_move_object_data(&m_data, &other.m_data);
    }
    return *this;
}

Object::~Object() {
    nat_rust_dispose_object_data(&m_data);
}

using ConstructCell = Rust::Status (*)(uint64_t, std::exception_ptr *, uint64_t *) noexcept;

// Keep the layout in sync with NativeCellAllocator in src/object.rs.
struct NativeCellAllocator {
    ConstructCell construct;
    bool requires_initialize;
};

static_assert(sizeof(NativeCellAllocator) == 16 && offsetof(NativeCellAllocator, requires_initialize) == 8);

template <typename CellType>
static Rust::Status construct_cell(uint64_t klass, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(CellType::create(nat_llvm_unpack(klass).as_class())); }, native_exception, payload);
}

template <typename CellType>
static Rust::Status construct_cell_with_new(uint64_t klass, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(new CellType { nat_llvm_unpack(klass).as_class() }); }, native_exception, payload);
}

static constexpr auto native_cell_allocators = [] {
    using Type = ObjectType;
    std::array<NativeCellAllocator, static_cast<size_t>(Type::VoidP) + 1> table {};
    auto add = [&](Type type, ConstructCell construct, bool requires_initialize = false) {
        table[static_cast<size_t>(type)] = { construct, requires_initialize };
    };
    add(Type::Array, construct_cell<ArrayObject>);
    add(Type::Class, construct_cell<ClassObject>);
    add(Type::Complex, construct_cell<ComplexObject>);
    add(Type::Dir, construct_cell<DirObject>);
    add(Type::EncodingConverter, construct_cell_with_new<EncodingConverterObject>);
    add(Type::Enumerator, construct_cell<Object>);
    add(Type::EnumeratorArithmeticSequence, construct_cell_with_new<Enumerator::ArithmeticSequenceObject>, true);
    add(Type::Exception, construct_cell<ExceptionObject>);
    add(Type::Fiber, construct_cell<FiberObject>);
    add(Type::File, construct_cell<FileObject>);
    add(Type::FileStat, construct_cell<FileStatObject>);
    add(Type::Hash, construct_cell<HashObject>);
    add(Type::Io, construct_cell<IoObject>);
    add(Type::IoBuffer, construct_cell<IoBufferObject>);
    add(Type::MatchData, construct_cell<MatchDataObject>);
    add(Type::Module, construct_cell<ModuleObject>);
    add(Type::Object, construct_cell<Object>);
    add(Type::Proc, construct_cell<ProcObject>, true);
    add(Type::Random, construct_cell<RandomObject>);
    add(Type::Range, construct_cell<RangeObject>);
    add(Type::Regexp, construct_cell<RegexpObject>);
    add(Type::String, construct_cell<StringObject>);
    add(Type::Thread, construct_cell<ThreadObject>);
    add(Type::ThreadBacktraceLocation, construct_cell_with_new<Thread::Backtrace::LocationObject>);
    add(Type::ThreadGroup, construct_cell_with_new<ThreadGroupObject>);
    add(Type::ThreadMutex, construct_cell_with_new<Thread::MutexObject>);
    add(Type::Time, construct_cell<TimeObject>);
    add(Type::VoidP, construct_cell<VoidPObject>);
    return table;
}();

extern "C" const NativeCellAllocator *nat_rust_native_cell_allocators(size_t *count) noexcept {
    *count = native_cell_allocators.size();
    return native_cell_allocators.data();
}

extern "C" Rust::Status nat_rust_run_allocation_hook(Env *env, void *hook, uint64_t object, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        reinterpret_cast<ClassObject::AllocFunc>(hook)(env, nat_llvm_unpack(object));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

enum class AllocationError : uint32_t {
    Undefined,
    Singleton,
};

extern "C" Rust::Status nat_rust_allocation_error(Env *env, uint64_t klass_bits, AllocationError error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        if (error == AllocationError::Singleton)
            env->raise("TypeError", "can't create instance of singleton class");

        auto *klass = nat_llvm_unpack(klass_bits).as_class();
        env->raise("TypeError", "allocator undefined for {}", klass->inspect_module());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_invoke_initialize(Env *env, uint64_t object, Args *args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        Rust::CheckedExit exit;
        nat_llvm_unpack(object)->send(env, "initialize"_s, std::move(*args), block, MethodVisibility::Private, {}, &exit);
        *payload = exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_object_new(Env *, uint64_t klass, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_object_allocate(Env *, uint64_t klass, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status Object::new_checked(Env *env, Value klass, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_object_new(env, nat_llvm_pack(klass), &args, block, native_exception, payload);
}

Value Object::_new(Env *env, Value klass, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = new_checked(env, klass, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status Object::allocate_checked(Env *env, Value klass, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_object_allocate(env, nat_llvm_pack(klass), native_exception, payload);
    },
        native_exception, payload);
}

Value Object::allocate(Env *env, Value klass, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = allocate_checked(env, klass, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value Object::initialize(Env *env, Value self) {
    return Value::nil();
}

SymbolObject *Object::to_instance_variable_name(Env *env, Value name) {
    SymbolObject *symbol = name.to_symbol(env, Value::Conversion::Strict); // TypeError if not Symbol/String

    if (!symbol->is_ivar_name()) {
        if (name.is_string()) {
            env->raise_name_error(name.as_string(), "`{}' is not allowed as an instance variable name", symbol->string());
        } else {
            env->raise_name_error(symbol, "`{}' is not allowed as an instance variable name", symbol->string());
        }
    }

    return symbol;
}

void Object::set_singleton_class(ClassObject *klass) {
    klass->set_is_singleton(true);
    klass->set_attached_object(this);
    m_data.singleton_class = klass;
}

extern "C" Rust::Status nat_rust_singleton_unsupported(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "can't define singleton");
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_prepare_singleton_name(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&]() -> uint64_t {
        auto self = nat_llvm_unpack(receiver);
        if (self.is_module())
            return reinterpret_cast<uintptr_t>(new String { String::format("#<Class:{}>", self.as_module()->inspect_module()) });
        if (self.respond_to(env, "inspect"_s))
            return reinterpret_cast<uintptr_t>(new String { String::format("#<Class:{}>", self.inspected(env)) });
        return 0;
    },
        native_exception, payload);
}

extern "C" void nat_rust_drop_singleton_name(String *name) noexcept {
    delete name;
}

extern "C" void nat_rust_freeze_singleton_if_needed(uint64_t receiver, uint64_t singleton) noexcept {
    if (nat_llvm_unpack(receiver)->is_frozen())
        nat_llvm_unpack(singleton)->freeze();
}

extern "C" Rust::Status nat_rust_install_singleton(Env *env, uint64_t receiver, uint64_t singleton, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto self = nat_llvm_unpack(receiver);
        self->set_singleton_class(nat_llvm_unpack(singleton).as_class());
        nat_rust_freeze_singleton_if_needed(receiver, singleton);
        if (self.is_string() && self.as_string()->is_chilled()) {
            if (self.as_string()->chilled() == StringObject::Chilled::String) {
                env->deprecation_warn("literal string will be frozen in the future");
            } else {
                env->deprecation_warn("string returned by :{}.to_s will be frozen in the future", self.as_string()->string());
            }
        }
        return singleton;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_singleton_class(Env *, uint64_t receiver, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status Object::singleton_class_checked(Env *env, Value self, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_singleton_class(env, nat_llvm_pack(self), native_exception, payload);
}

Rust::Status Object::singleton_class_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return singleton_class_checked(env, self, native_exception, payload);
    },
        native_exception, payload);
}

ClassObject *Object::singleton_class(Env *env, Value self) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = singleton_class_checked(env, self, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_class();
}

ClassObject *Object::subclass(Env *env, Value superclass, const char *name) {
    return ClassObject::subclass_from_value(env, superclass, name);
}

void Object::extend_once(Env *env, ModuleObject *module) {
    singleton_class(env, this)->include_once(env, module);
}

static_assert(static_cast<int>(Object::ConstLookupSearchMode::NotStrict) == 0
    && static_cast<int>(Object::ConstLookupSearchMode::Strict) == 1
    && static_cast<int>(Object::ConstLookupSearchMode::StrictPrivate) == 2);
static_assert(static_cast<int>(Object::ConstLookupFailureMode::None) == 0
    && static_cast<int>(Object::ConstLookupFailureMode::Raise) == 1
    && static_cast<int>(Object::ConstLookupFailureMode::ConstMissing) == 2);

extern "C" ModuleObject *nat_rust_constant_namespace_class(uint64_t bits) noexcept {
    return nat_llvm_unpack(bits).klass();
}

extern "C" Constant *nat_rust_probe_compiled_constant(ModuleObject *, LexicalScope *, SymbolObject *, Object::ConstLookupSearchMode, ModuleObject *, ModuleObject *, ModuleObject **, void *) noexcept;

extern "C" Rust::Status nat_rust_probe_compiled_constant_locked(ModuleObject *scope, LexicalScope *lexical, SymbolObject *name, Object::ConstLookupSearchMode mode, ModuleObject *object, ModuleObject *basic_object, ModuleObject **owner, void *snapshot, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return reinterpret_cast<uintptr_t>(nat_rust_probe_compiled_constant(scope, lexical, name, mode, object, basic_object, owner, snapshot));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_raise_private_constant(Env *env, ModuleObject *scope, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        if (scope == GlobalEnv::the()->Object())
            env->raise_name_error(name, "private constant ::{} referenced", name->string());
        env->raise_name_error(name, "private constant {}::{} referenced", scope->inspect_module(), name->string());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_handle_missing_compiled_constant(Env *env, ModuleObject *scope, SymbolObject *name, Object::ConstLookupFailureMode failure_mode, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    Optional<Value> value;
    auto status = scope->handle_missing_constant_checked(env, name, failure_mode, &value, native_exception, payload);
    if (status == Rust::Status::Ok)
        *payload = nat_llvm_pack(value.value_or(Value::nil()));
    return status;
}

extern "C" Rust::Status nat_rust_read_compiled_constant(Env *, uint64_t, uint64_t, LexicalScope *, SymbolObject *, Object::ConstLookupSearchMode, Object::ConstLookupFailureMode, bool, ModuleObject *, ModuleObject *, bool *, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status read_compiled_constant(Env *env, Value ns, Value self, SymbolObject *name, Object::ConstLookupSearchMode search_mode, Object::ConstLookupFailureMode failure_mode, bool autoload, Optional<Value> *result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    auto *global = GlobalEnv::the();
    bool present = false;
    auto status = nat_rust_read_compiled_constant(env, nat_llvm_pack(ns), nat_llvm_pack(self), env->lexical_scope(), name, search_mode, failure_mode, autoload, global->Object(), global->BasicObject(), &present, native_exception, payload);
    if (status == Rust::Status::Ok)
        *result = present ? Optional<Value>(nat_llvm_unpack(*payload)) : Optional<Value>();
    return status;
}

Optional<Value> Object::const_find(Env *env, Value ns, SymbolObject *name, ConstLookupSearchMode search_mode, ConstLookupFailureMode failure_mode) {
    Optional<Value> result;
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = read_compiled_constant(env, ns, Value::nil(), name, search_mode, failure_mode, false, &result, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

Optional<Value> Object::const_find_with_autoload(Env *env, Value ns, Value self, SymbolObject *name, ConstLookupSearchMode search_mode, ConstLookupFailureMode failure_mode) {
    Optional<Value> result;
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = const_find_with_autoload_checked(env, ns, self, name, search_mode, failure_mode, &result, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

Rust::Status Object::const_find_with_autoload_checked(Env *env, Value ns, Value self, SymbolObject *name, ConstLookupSearchMode search_mode, ConstLookupFailureMode failure_mode, Optional<Value> *result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return read_compiled_constant(env, ns, self, name, search_mode, failure_mode, true, result, native_exception, payload);
}

Value Object::const_fetch(Value ns, SymbolObject *name) {
    if (ns.is_module())
        return ns.as_module()->const_fetch(name);

    return ns.klass()->const_fetch(name);
}

Value Object::const_set(Env *env, Value ns, SymbolObject *name, Value val) {
    if (ns.is_module())
        return ns.as_module()->const_set(name, val);
    else if (ns == GlobalEnv::the()->main_obj())
        return GlobalEnv::the()->Object()->const_set(name, val);
    else
        env->raise("TypeError", "{} is not a class/module", ns.inspected(env));
}

Value Object::const_set_not_strict(Env *env, SymbolObject *name, Value val) {
    auto scope_module = env->lexical_scope()
        ? env->lexical_scope()->module()
        : GlobalEnv::the()->Object();
    return scope_module->const_set(name, val);
}

Value Object::const_set(Env *env, Value ns, SymbolObject *name, MethodFnPtr autoload_fn, StringObject *autoload_path) {
    if (ns.is_module())
        return ns.as_module()->const_set(name, autoload_fn, autoload_path);
    else if (ns == GlobalEnv::the()->main_obj())
        return GlobalEnv::the()->Object()->const_set(name, autoload_fn, autoload_path);
    else
        env->raise("TypeError", "{} is not a class/module", ns.inspected(env));
}

Value Object::const_set(Env *env, Value ns, SymbolObject *name, Block *autoload_block, StringObject *autoload_path) {
    if (ns.is_module())
        return ns.as_module()->const_set(name, autoload_block, autoload_path);
    else if (ns == GlobalEnv::the()->main_obj())
        return GlobalEnv::the()->Object()->const_set(name, autoload_block, autoload_path);
    else
        env->raise("TypeError", "{} is not a class/module", ns.inspected(env));
}

extern "C" Rust::Status nat_rust_lookup_type_definition(Env *env, uint64_t ns, uint64_t self, SymbolObject *name, Object::ConstLookupSearchMode mode, bool *found, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    Optional<Value> result;
    auto status = Object::const_find_with_autoload_checked(env, nat_llvm_unpack(ns), nat_llvm_unpack(self), name, mode, Object::ConstLookupFailureMode::None, &result, native_exception, payload);
    if (status == Rust::Status::Ok) {
        *found = result.has_value();
        *payload = nat_llvm_pack(result.value_or(Value::nil()));
    }
    return status;
}

// Keep the tags in sync with src/object.rs.
enum class DefinitionKind : uint32_t {
    Other,
    Class,
    Module,
};

extern "C" DefinitionKind nat_rust_type_definition_kind(uint64_t bits) noexcept {
    auto value = nat_llvm_unpack(bits);
    if (value.is_class())
        return DefinitionKind::Class;
    if (value.is_module())
        return DefinitionKind::Module;
    return DefinitionKind::Other;
}

extern "C" Rust::Status nat_rust_type_definition_superclass(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_llvm_unpack(value).as_class()->superclass_checked(env, native_exception, payload);
}

enum class DefinitionError : uint32_t {
    ExpectedClass,
    ExpectedModule,
    SuperclassMismatch,
};

extern "C" Rust::Status nat_rust_type_definition_error(Env *env, SymbolObject *name, uint64_t value, DefinitionError error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case DefinitionError::ExpectedClass:
            env->raise("TypeError", "{} is not a class", name->string());
        case DefinitionError::ExpectedModule:
            env->raise("TypeError", "{} is not a module", name->string());
        case DefinitionError::SuperclassMismatch:
            env->raise("TypeError", "superclass mismatch for class {}", nat_llvm_unpack(value).as_class()->inspect_module());
        }
        NAT_UNREACHABLE();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_create_type_definition(Env *env, uint64_t ns, SymbolObject *name, uint64_t superclass, bool is_module, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *type = is_module
            ? ModuleObject::create(name->string().c_str())
            : Object::subclass(env, nat_llvm_unpack(superclass), name->string().c_str());
        Object::const_set(env, nat_llvm_unpack(ns), name, type);
        return nat_llvm_pack(type);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_define_type(Env *, uint64_t ns, uint64_t self, SymbolObject *, Object::ConstLookupSearchMode, uint64_t superclass, bool is_module, bool explicit_superclass, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status Object::define_type_checked(Env *env, Value ns, Value self, SymbolObject *name, ConstLookupSearchMode mode, Value superclass, bool is_module, bool explicit_superclass, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_define_type(env, nat_llvm_pack(ns), nat_llvm_pack(self), name, mode, nat_llvm_pack(superclass), is_module, explicit_superclass, native_exception, payload);
}

ClassObject *Object::define_class(Env *env, Value ns, Value self, SymbolObject *name, ConstLookupSearchMode search_mode, Value superclass) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = define_type_checked(env, ns, self, name, search_mode, superclass, false, superclass != GlobalEnv::the()->Object(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_class();
}

ModuleObject *Object::define_module(Env *env, Value ns, Value self, SymbolObject *name, ConstLookupSearchMode search_mode) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = define_type_checked(env, ns, self, name, search_mode, Value::nil(), true, false, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_module();
}

bool Object::ivar_defined(Env *env, Value self, SymbolObject *name) {
    if (!self.has_instance_variables())
        return false;
    return self->ivar_defined(env, name);
}

Value Object::ivar_get(Env *env, Value self, SymbolObject *name) {
    if (!self.has_instance_variables())
        return Value::nil();
    return self->ivar_get(env, name);
}

Value Object::ivar_set(Env *env, Value self, SymbolObject *name, Value val) {
    self.assert_not_frozen(env);
    return self->ivar_set(env, name, val);
}

extern "C" Rust::Status nat_rust_raise_missing_ivar(Env *env, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("NameError", "instance variable {} not defined", name->string());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_access_ivar(Env *env, Object *receiver, SymbolObject *name, uint64_t bits, Rust::IvarOperation operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        using Rust::IvarOperation;
        if (operation == IvarOperation::Set) {
            auto value = nat_llvm_unpack(bits);
            NAT_GC_GUARD_VALUE(value);
        }
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

        if (operation == IvarOperation::Set)
            receiver->assert_not_frozen(env);
        if (operation != IvarOperation::List && !name->is_ivar_name()) {
            if (operation == IvarOperation::Remove)
                env->raise("NameError", "`{}' is not allowed as an instance variable name", name->string());
            env->raise_name_error(name, "`{}' is not allowed as an instance variable name", name->string());
        }
        if (operation == IvarOperation::List && receiver && receiver->type() == Object::Type::Float)
            receiver = nullptr;

        // Listing can allocate while Rust borrows the table slot.
        Object *volatile owner = receiver;
        auto *table = receiver ? &receiver->m_data.ivars : nullptr;
        auto status = nat_rust_access_ivar_table(env, table, name, bits, operation, native_exception, payload);
        static_cast<void>(owner);
        return status;
    },
        native_exception, payload);
}

static Value access_object_ivar(Env *env, Object *receiver, SymbolObject *name, Value value, Rust::IvarOperation operation) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_access_ivar(env, receiver, name, nat_llvm_pack(value), operation, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool Object::ivar_defined(Env *env, SymbolObject *name) {
    return access_object_ivar(env, this, name, Value::nil(), Rust::IvarOperation::Defined).is_true();
}

Value Object::ivar_get(Env *env, SymbolObject *name) {
    return access_object_ivar(env, this, name, Value::nil(), Rust::IvarOperation::Get);
}

Value Object::ivar_remove(Env *env, SymbolObject *name) {
    return access_object_ivar(env, this, name, Value::nil(), Rust::IvarOperation::Remove);
}

Value Object::ivar_set(Env *env, SymbolObject *name, Value value) {
    return access_object_ivar(env, this, name, value, Rust::IvarOperation::Set);
}

Value Object::instance_variables(Env *env) {
    return access_object_ivar(env, this, nullptr, Value::nil(), Rust::IvarOperation::List);
}

Value Object::cvar_get(Env *env, SymbolObject *name) {
    if (auto original_self = instance_eval_original_self()) {
        // Get class variable in block definition scope
        return (*original_self)->cvar_get_or_raise(env, name);
    }
    return cvar_get_or_raise(env, name);
}

Value Object::cvar_get_or_raise(Env *env, SymbolObject *name) {
    auto val = cvar_get_maybe(env, name);
    if (val) {
        return val.value();
    } else {
        ModuleObject *module;
        if (type() == Type::Module || type() == Type::Class)
            module = static_cast<ModuleObject *>(this);
        else
            module = klass();
        env->raise_name_error(name, "uninitialized class variable {} in {}", name->string(), module->inspect_module());
    }
}

Optional<Value> Object::cvar_get_maybe(Env *env, SymbolObject *name) {
    return klass()->cvar_get_maybe(env, name);
}

Value Object::cvar_set(Env *env, SymbolObject *name, Value val) {
    return klass()->cvar_set(env, name, val);
}

extern "C" Rust::Status nat_rust_alias_unsupported(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "no klass to make alias");
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_method_alias(Env *, uint64_t receiver, uint64_t main_class, bool supported, bool module_body, SymbolObject *, SymbolObject *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status Object::method_alias_checked(Env *env, Value self, Value new_name, Value old_name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        new_name.assert_type(env, Type::Symbol, "Symbol");
        old_name.assert_type(env, Type::Symbol, "Symbol");
        auto main_class = self == GlobalEnv::the()->main_obj() ? Value(self.klass()) : Value::nil();
        auto module_body = self.is_module() && !instance_eval_original_self();
        return nat_rust_method_alias(env, nat_llvm_pack(self), nat_llvm_pack(main_class), self.can_have_singleton_class(), module_body, new_name.as_symbol(), old_name.as_symbol(), native_exception, payload);
    },
        native_exception, payload);
}

void Object::method_alias(Env *env, Value self, Value new_name, Value old_name) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = method_alias_checked(env, self, new_name, old_name, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

void Object::method_alias(Env *env, Value self, SymbolObject *new_name, SymbolObject *old_name) {
    method_alias(env, self, Value(new_name), Value(old_name));
}

void Object::singleton_method_alias(Env *env, Value self, SymbolObject *new_name, SymbolObject *old_name) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    ClassObject *klass = singleton_class(env, self);
    if (klass->is_frozen())
        env->raise("FrozenError", "can't modify frozen object: {}", self.to_s(env)->string());
    klass->method_alias(env, new_name, old_name);
}

SymbolObject *Object::define_singleton_method(Env *env, Value self, SymbolObject *name, MethodFnPtr fn, int arity, int break_point) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    ClassObject *klass = singleton_class(env, self);
    if (klass->is_frozen())
        env->raise("FrozenError", "can't modify frozen object: {}", self.to_s(env)->string());
    klass->define_method(env, name, fn, arity, break_point);
    return name;
}

SymbolObject *Object::define_singleton_method(Env *env, Value self, SymbolObject *name, Block *block) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    ClassObject *klass = singleton_class(env, self);
    if (klass->is_frozen())
        env->raise("FrozenError", "can't modify frozen object: {}", self.to_s(env)->string());
    klass->define_method(env, name, block);
    return name;
}

SymbolObject *Object::undefine_singleton_method(Env *env, Value self, SymbolObject *name) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    ClassObject *klass = singleton_class(env, self);
    klass->undefine_method(env, name);
    return name;
}

// Keep these tags in sync with src/object.rs.
enum class MethodDefinitionTarget : uint32_t {
    Module,
    Singleton,
    TopLevel,
    Class,
};

extern "C" MethodDefinitionTarget nat_rust_method_definition_target(bool is_module, bool instance_evaluation, bool top_level) noexcept;

static MethodDefinitionTarget method_definition_target(Value self) {
    return nat_rust_method_definition_target(self.is_module(), Object::instance_eval_original_self().has_value(), self == GlobalEnv::the()->main_obj());
}

SymbolObject *Object::define_method(Env *env, Value self, SymbolObject *name, MethodFnPtr fn, int arity, int break_point, const ParamDescriptor *parameters) {
    switch (method_definition_target(self)) {
    case MethodDefinitionTarget::Module:
        return self.as_module()->define_method(env, name, fn, arity, break_point, parameters);
    case MethodDefinitionTarget::Singleton:
        return define_singleton_method(env, self, name, fn, arity, break_point);
    case MethodDefinitionTarget::TopLevel:
        return GlobalEnv::the()->Object()->define_method(env, name, fn, arity, break_point, GlobalEnv::the()->top_level_method_visibility(), parameters);
    case MethodDefinitionTarget::Class:
        return self.klass()->define_method(env, name, fn, arity, break_point, parameters);
    }
    NAT_UNREACHABLE();
}

static SymbolObject *install_block_method(Env *env, Value self, SymbolObject *name, Block *block, bool apply_top_level_visibility) {
    switch (method_definition_target(self)) {
    case MethodDefinitionTarget::Module:
        return self.as_module()->define_method(env, name, block);
    case MethodDefinitionTarget::Singleton:
        return Object::define_singleton_method(env, self, name, block);
    case MethodDefinitionTarget::TopLevel:
        self.klass()->define_method(env, name, block);
        if (apply_top_level_visibility)
            self.klass()->set_method_visibility(env, name, GlobalEnv::the()->top_level_method_visibility());
        return name;
    case MethodDefinitionTarget::Class:
        return self.klass()->define_method(env, name, block);
    }
    NAT_UNREACHABLE();
}

SymbolObject *Object::define_method(Env *env, Value self, SymbolObject *name, Block *block) {
    return install_block_method(env, self, name, block, false);
}

Rust::Status Object::define_block_method_checked(Env *env, Value self, SymbolObject *name, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        install_block_method(env, self, name, block, true);
        *payload = NIL_VALUE;
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

SymbolObject *Object::undefine_method(Env *env, Value self, SymbolObject *name) {
    if (self.is_module())
        return self.as_module()->undefine_method(env, name);

    self.klass()->undefine_method(env, name);
    return name;
}

Value Object::main_obj_define_method(Env *env, Value name, Optional<Value> proc_or_unbound_method, Block *block) {
    return klass()->define_method(env, name, proc_or_unbound_method, block);
}

Value Object::main_obj_inspect(Env *) {
    return StringObject::create("main");
}

Value Object::main_obj_private(Env *env, Args &&args) {
    if (args.size() == 0) {
        GlobalEnv::the()->set_top_level_method_visibility(MethodVisibility::Private);
        return Value::nil();
    }
    return klass()->private_method(env, std::move(args));
}

Value Object::main_obj_protected(Env *env, Args &&args) {
    if (args.size() == 0) {
        GlobalEnv::the()->set_top_level_method_visibility(MethodVisibility::Protected);
        return Value::nil();
    }
    return klass()->protected_method(env, std::move(args));
}

Value Object::main_obj_public(Env *env, Args &&args) {
    if (args.size() == 0) {
        GlobalEnv::the()->set_top_level_method_visibility(MethodVisibility::Public);
        return Value::nil();
    }
    return klass()->public_method(env, std::move(args));
}

Value Object::main_obj_include(Env *env, Args &&args) {
    return klass()->include(env, std::move(args));
}

void Object::private_method(Env *env, SymbolObject *name) {
    private_method(env, Args { name });
}

void Object::protected_method(Env *env, SymbolObject *name) {
    protected_method(env, Args { name });
}

void Object::module_function(Env *env, SymbolObject *name) {
    module_function(env, Args { name });
}

Value Object::private_method(Env *env, Args &&args) {
    if (!is_main_object()) {
        printf("tried to call private_method on something that has no methods\n");
        abort();
    }
    return klass()->private_method(env, std::move(args));
}

Value Object::protected_method(Env *env, Args &&args) {
    if (!is_main_object()) {
        printf("tried to call protected_method on something that has no methods\n");
        abort();
    }
    return klass()->protected_method(env, std::move(args));
}

Value Object::module_function(Env *env, Args &&args) {
    printf("tried to call module_function on something that isn't a module\n");
    abort();
}

Value Object::send(Env *env, SymbolObject *name, Args &&args, Block *block, MethodVisibility visibility_at_least, Optional<Value> sent_from, Rust::CheckedExit *exit) {
    auto caller = sent_from.value_or(Value::nil());
    return Rust::dispatch_send(env, this, name, std::move(args), block, visibility_at_least, sent_from ? &caller : nullptr, exit);
}

extern "C" Rust::Status nat_rust_normalize_send_args(Args *args, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args->pop_empty_keyword_hash();
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_invoke_send_method(Env *env, Method *method, uint64_t receiver, Args *args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        Rust::CheckedExit exit;
        auto result = method->call(env, nat_llvm_unpack(receiver), std::move(*args), block, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

static Args prepend_missing_name(SymbolObject *name, const Args &args) {
    Vector<Value> new_args(args.size() + 1);
    new_args.push(name);
    for (size_t i = 0; i < args.size(); i++)
        new_args.push(args[i]);
    return Args(new_args, args.has_keyword_hash());
}

Value Object::method_missing_send(Env *env, SymbolObject *name, Args &&args, Block *block, Rust::CheckedExit *exit) {
    return send(env, "method_missing"_s, prepend_missing_name(name, args), block, MethodVisibility::Private, {}, exit);
}

extern "C" Rust::Status nat_rust_invoke_method_missing(Env *env, uint64_t bits, SymbolObject *name, Args *args, Block *block, bool immediate, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto receiver = nat_llvm_unpack(bits);
        Rust::CheckedExit exit;
        auto result = immediate
            ? receiver.send(env, "method_missing"_s, prepend_missing_name(name, *args), block, &exit)
            : receiver->method_missing_send(env, name, std::move(*args), block, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_raise_missing_method(Env *, uint64_t receiver, SymbolObject *, const Args *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status Object::method_missing_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        if (args.size() == 0)
            env->raise("ArgError", "no method name given");
        if (!args[0].is_symbol())
            env->raise("ArgError", "method name must be a Symbol but {} is given", args[0].klass()->inspect_module());

        auto name = args.shift(env).as_symbol();
        return nat_rust_raise_missing_method(env->caller(), nat_llvm_pack(self), name, &args, native_exception, payload);
    },
        native_exception, payload);
}

// The denial tags match MethodMissingReason and src/method.rs.
enum class MethodAccess : uint32_t {
    Private = 0,
    Protected,
    Undefined,
    Allowed,
};

static_assert(static_cast<int>(MethodVisibility::Private) == 0
    && static_cast<int>(MethodVisibility::Protected) == 1
    && static_cast<int>(MethodVisibility::Public) == 2);
static_assert(static_cast<uint32_t>(MethodMissingReason::Private) == static_cast<uint32_t>(MethodAccess::Private)
    && static_cast<uint32_t>(MethodMissingReason::Protected) == static_cast<uint32_t>(MethodAccess::Protected)
    && static_cast<uint32_t>(MethodMissingReason::Undefined) == static_cast<uint32_t>(MethodAccess::Undefined));

extern "C" MethodAccess nat_rust_missing_method_reason() noexcept {
    return static_cast<MethodAccess>(GlobalEnv::the()->method_missing_reason());
}

extern "C" void nat_rust_set_missing_method_reason(MethodAccess access) noexcept {
    GlobalEnv::the()->set_method_missing_reason(static_cast<MethodMissingReason>(access));
}

extern "C" Rust::Status nat_rust_lookup_send_method(Env *env, ModuleObject *scope, SymbolObject *name, MethodVisibility *visibility, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&]() -> uint64_t {
        assert(scope);
        auto info = scope->find_method(env, name);
        *visibility = info.visibility();
        return info.is_defined() ? reinterpret_cast<uintptr_t>(info.method()) : 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_resolve_send_method(Env *, uint64_t, SymbolObject *, MethodVisibility, const uint64_t *caller, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_protected_caller(Env *env, uint64_t caller, ModuleObject *receiver_class, bool *allowed, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        *allowed = nat_llvm_unpack(caller).is_a(env, receiver_class);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

Method *Object::find_method(Env *env, SymbolObject *method_name, MethodVisibility visibility_at_least, Optional<Value> sent_from) const {
    auto caller = sent_from ? nat_llvm_pack(sent_from.value()) : NIL_VALUE;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_resolve_send_method(env, nat_llvm_pack(const_cast<Object *>(this)), method_name, visibility_at_least, sent_from ? &caller : nullptr, &native_exception, &payload);
    return reinterpret_cast<Method *>(Rust::unwrap(status, payload, native_exception));
}

static_assert(static_cast<int>(ObjectType::Array) == 1 && static_cast<int>(ObjectType::Hash) == 18 && static_cast<int>(ObjectType::String) == 32);

static_assert(static_cast<int>(ObjectType::BigInt) == 2 && static_cast<int>(ObjectType::Module) == 24);
static_assert(static_cast<int>(ObjectType::Class) == 4 && static_cast<int>(ObjectType::Float) == 17 && static_cast<int>(ObjectType::Symbol) == 33);

extern "C" const void *nat_rust_read_object_data(const Object *object) noexcept {
    return &object->m_data;
}

using CopyCell = Rust::Status (*)(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

template <typename CellType>
static Rust::Status copy_cell(Env *, uint64_t source, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(CellType::create(*static_cast<const CellType *>(nat_llvm_unpack(source).object())));
    },
        native_exception, payload);
}

template <typename CellType>
static Rust::Status copy_cell_with_env(Env *env, uint64_t source, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(CellType::create(env, *static_cast<const CellType *>(nat_llvm_unpack(source).object())));
    },
        native_exception, payload);
}

static constexpr auto native_cell_copiers = [] {
    using Type = ObjectType;
    std::array<CopyCell, static_cast<size_t>(Type::VoidP) + 1> table {};
    auto add = [&](Type type, CopyCell copy) { table[static_cast<size_t>(type)] = copy; };
    add(Type::Array, copy_cell<ArrayObject>);
    add(Type::Class, copy_cell<ClassObject>);
    add(Type::Complex, copy_cell<ComplexObject>);
    add(Type::Exception, copy_cell<ExceptionObject>);
    add(Type::Float, copy_cell<FloatObject>);
    add(Type::Hash, copy_cell_with_env<HashObject>);
    add(Type::MatchData, copy_cell<MatchDataObject>);
    add(Type::Module, copy_cell<ModuleObject>);
    add(Type::Object, copy_cell<Object>);
    add(Type::Proc, copy_cell<ProcObject>);
    add(Type::Range, copy_cell<RangeObject>);
    add(Type::Rational, copy_cell<RationalObject>);
    add(Type::Regexp, copy_cell_with_env<RegexpObject>);
    add(Type::String, copy_cell<StringObject>);
    add(Type::Time, copy_cell<TimeObject>);
    add(Type::UnboundMethod, copy_cell<UnboundMethodObject>);
    return table;
}();

extern "C" const CopyCell *nat_rust_native_cell_copiers(size_t *count) noexcept {
    *count = native_cell_copiers.size();
    return native_cell_copiers.data();
}

extern "C" Rust::Status nat_rust_unsupported_copy(Env *env, uint64_t source, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "can't copy {}", nat_llvm_unpack(source).klass()->inspect_module());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_copy_instance_variables(uint64_t source, uint64_t copy, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(copy)->copy_instance_variables(nat_llvm_unpack(source));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_invoke_initialize_dup(Env *env, uint64_t source, uint64_t copy, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        Rust::CheckedExit exit;
        nat_llvm_unpack(copy).send(env, "initialize_dup"_s, { nat_llvm_unpack(source) }, nullptr, &exit);
        *payload = exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_duplicate_object_cell(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value Object::duplicate(Env *env) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_duplicate_object_cell(env, nat_llvm_pack(const_cast<Object *>(this)), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_clone_argument_error(Env *env, uint64_t value, bool unfreeze, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto *klass = nat_llvm_unpack(value).klass();
        if (unfreeze)
            env->raise("ArgumentError", "can't unfreeze {}", klass->inspect_module());
        env->raise("ArgumentError", "unexpected value for freeze: {}", klass->inspect_module());
    },
        native_exception, payload);
}

extern "C" void nat_rust_attach_cloned_singleton(uint64_t copy, uint64_t singleton) noexcept {
    nat_llvm_unpack(copy)->set_singleton_class(nat_llvm_unpack(singleton).as_class());
}

extern "C" void nat_rust_freeze_cloned_object(uint64_t copy) noexcept {
    nat_llvm_unpack(copy)->freeze();
}

extern "C" void nat_rust_copy_chilled_string_state(uint64_t source, uint64_t copy) noexcept {
    auto *original = nat_llvm_unpack(source).as_string();
    if (original->is_chilled())
        nat_llvm_unpack(copy).as_string()->set_chilled(original->chilled());
}

extern "C" Rust::Status nat_rust_invoke_initialize_clone(Env *env, uint64_t source, uint64_t copy, uint64_t freeze_bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto original = nat_llvm_unpack(source);
        auto clone = nat_llvm_unpack(copy);
        auto freeze = nat_llvm_unpack(freeze_bits);
        Rust::CheckedExit exit;
        if (freeze.is_nil()) {
            clone.send(env, "initialize_clone"_s, { original }, nullptr, &exit);
        } else {
            auto *keywords = HashObject::create();
            keywords->put(env, "freeze"_s, freeze);
            clone.send(env, "initialize_clone"_s, Args({ original, keywords }, true), nullptr, &exit);
        }
        *payload = exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_object_clone(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status Object::clone_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *keywords = args.pop_keyword_hash();
        auto freeze = keywords ? keywords->remove(env, "freeze"_s).value_or(Value::nil()) : Value::nil();
        args.ensure_argc_is(env, 0);
        env->ensure_no_extra_keywords(keywords);
        return nat_rust_object_clone(env, nat_llvm_pack(self), nat_llvm_pack(freeze), native_exception, payload);
    },
        native_exception, payload);
}

Value Object::clone(Env *env, Optional<Value> freeze_arg) {
    return clone_obj(env, this, freeze_arg);
}

Value Object::clone_obj(Env *env, Value self, Optional<Value> freeze_arg) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_object_clone(env, nat_llvm_pack(self), nat_llvm_pack(freeze_arg.value_or(Value::nil())), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

void Object::copy_instance_variables(const Value other) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    const auto *source = other.is_integer() || other.is_nil() || other.is_true() || other.is_false()
        ? nullptr
        : &other.object()->m_data;
    nat_rust_copy_object_ivars(&m_data, source);
}

const char *Object::defined(Env *env, SymbolObject *name, bool strict) {
    if (name->is_constant_name()) {
        Optional<Value> obj;
        if (strict) {
            if (type() == Type::Module || type() == Type::Class)
                obj = static_cast<ModuleObject *>(this)->const_get(name);
        } else {
            obj = Object::const_find(env, klass(), name, ConstLookupSearchMode::NotStrict, ConstLookupFailureMode::None);
        }
        if (obj) return "constant";
    } else if (name->is_global_name()) {
        auto obj = env->global_get(name);
        if (obj != Value::nil()) return "global-variable";
    } else if (name->is_ivar_name()) {
        auto obj = ivar_get(env, name);
        if (obj != Value::nil()) return "instance-variable";
    } else if (respond_to(env, name)) {
        return "method";
    }
    return nullptr;
}

Value Object::defined_obj(Env *env, SymbolObject *name, bool strict) {
    const char *result = defined(env, name, strict);
    if (result) {
        return StringObject::create(result);
    } else {
        return Value::nil();
    }
}

ProcObject *Object::to_proc(Env *env) {
    auto to_proc_symbol = "to_proc"_s;
    if (respond_to(env, to_proc_symbol)) {
        auto result = send(env, to_proc_symbol);
        if (!result.is_proc())
            env->raise("TypeError", "can't convert {} to Proc ({}#to_proc gives {})", klass()->inspect_module(), klass()->inspect_module(), result.klass()->inspected(env));
        return result.as_proc();
    } else {
        env->raise("TypeError", "no implicit conversion of {} into Proc", klass()->inspect_module());
    }
}

extern "C" void *nat_rust_singleton_object_data(ClassObject *klass) noexcept {
    return &klass->m_data;
}

void Object::freeze() {
    nat_rust_freeze_object_data(&m_data);
}

extern "C" Rust::InstanceEvalScope **nat_rust_instance_eval_slot() noexcept {
    return FiberObject::current()->instance_eval_slot();
}

extern "C" uint64_t nat_rust_instance_eval_original_self(const Rust::InstanceEvalScope *) noexcept;
extern "C" Rust::Status nat_rust_instance_evaluate(Env *, uint64_t receiver, uint64_t original_self, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;

Optional<Value> Object::instance_eval_original_self() {
    if (auto *fiber = tl_current_thread ? FiberObject::current() : nullptr) {
        if (auto *scope = *fiber->instance_eval_slot())
            return nat_llvm_unpack(nat_rust_instance_eval_original_self(scope));
    }
    return {};
}

Rust::Status Object::instance_eval_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (!block) {
            args.ensure_argc_between(env, 1, 3);
            env->raise("ArgumentError", "Natalie only supports instance_eval with a block");
        }
        args.ensure_argc_is(env, 0);
        return nat_rust_instance_evaluate(env, nat_llvm_pack(self), nat_llvm_pack(block->self()), nullptr, block, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status Object::instance_exec_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (!block)
            env->raise("LocalJumpError", "no block given");
        return nat_rust_instance_evaluate(env, nat_llvm_pack(self), nat_llvm_pack(block->self()), &args, block, native_exception, payload);
    },
        native_exception, payload);
}

Value Object::instance_eval(Env *env, Value self, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = instance_eval_checked(env, self, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value Object::instance_exec(Env *env, Value self, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = instance_exec_checked(env, self, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

void Object::assert_not_frozen(Env *env) {
    if (is_frozen()) {
        env->raise("FrozenError", "can't modify frozen {}: {}", klass()->inspect_module(), inspected(env));
    } else if (type() == Type::String && static_cast<StringObject *>(this)->is_chilled()) {
        if (static_cast<StringObject *>(this)->chilled() == StringObject::Chilled::String) {
            env->deprecation_warn("literal string will be frozen in the future");
        } else {
            env->deprecation_warn("string returned by :{}.to_s will be frozen in the future", static_cast<StringObject *>(this)->string());
        }
        static_cast<StringObject *>(this)->unset_chilled();
    }
}

void Object::assert_not_frozen(Env *env, Value receiver) {
    if (is_frozen()) {
        auto FrozenError = GlobalEnv::the()->Object()->const_fetch("FrozenError"_s);
        String message = String::format("can't modify frozen {}: {}", klass()->inspect_module(), inspected(env));
        auto kwargs = HashObject::create(env, { "receiver"_s, receiver });
        auto args = Args({ StringObject::create(message), kwargs }, true);
        ExceptionObject *error = FrozenError.send(env, "new"_s, std::move(args)).as_exception();
        env->raise_exception(error);
    }
}

bool Object::equal(Value self, Value other) {
    if (self.is_integer() && other.is_integer())
        return self.integer() == other.integer();
    else if (self.is_integer() || other.is_integer())
        return false;

    // We still need the pointer compare for the identical NaN equality
    if (self.is_float() && other.is_float())
        return self == other.object() || self.as_float()->to_double() == other.as_float()->to_double();

    return other == self;
}

bool Object::neq(Env *env, Value self, Value other) {
    return self.send(env, "=="_s, { other }).is_falsey();
}

String Object::dbg_inspect(int indent) const {
    auto name = klass()->name();
    return String::format("<{} {h}>", name.value_or("Object"), this);
}

Value Object::enum_for(Env *env, const char *method, Args &&args) {
    Vector<Value> args2(args.size() + 1);
    args2.push(SymbolObject::intern(method));
    for (size_t i = 0; i < args.size(); i++) {
        args2.push(args[i]);
    }
    return this->public_send(env, "enum_for"_s, Args(std::move(args2), args.has_keyword_hash()));
}

void Object::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_object_data(&m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

}
