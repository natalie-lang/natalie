#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_call_bound_method(Env *, uint64_t receiver, const Method *, SymbolObject *, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;

template <typename Operation>
static Rust::Status capture_method_call(Operation call, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        Rust::CheckedExit exit;
        auto result = call(&exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_invoke_bound_method(Env *env, uint64_t receiver, const Method *method, Args *args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_method_call([&](auto *exit) { return method->call(env, nat_llvm_unpack(receiver), std::move(*args), block, exit); }, native_exception, payload);
}

Rust::Status MethodObject::call_checked(Env *env, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_call_bound_method(env, nat_llvm_pack(m_object), m_method, m_method_missing_name, &args, block, native_exception, payload);
}

Value MethodObject::call(Env *env, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = call_checked(env, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

ProcObject *MethodObject::to_proc(Env *env) {
    auto closure = Env::create();
    closure->set_lexical_scope(m_method->lexical_scope());
    if (m_method->get_file()) {
        closure->set_file(m_method->get_file().value().c_str());
        closure->set_line(m_method->get_line().value_or(0));
    }
    closure->var_set("method", 0, true, this);
    auto checked_fn = [](Env *env, Value, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
        return Rust::capture_status([&] {
            auto *method = env->outer()->var_get("method", 0).as_method();
            return method->call_checked(env, std::move(args), block, native_exception, payload);
        },
            native_exception, payload);
    };
    auto block = Block::create(*closure, m_object, nullptr, m_method->arity(), false, Block::BlockType::MethodProc, m_method->parameters(), checked_fn);
    return ProcObject::create(block);
}

Value MethodObject::ltlt(Env *env, Value other) {
    return to_proc(env)->ltlt(env, other);
}

Value MethodObject::gtgt(Env *env, Value other) {
    return to_proc(env)->gtgt(env, other);
}

struct MethodParts {
    uint64_t receiver;
    uint64_t module_or_class;
    uint64_t owner;
    const Method *method;
    const Method *original;
    SymbolObject *missing_name;
    int32_t arity;
};

extern "C" void nat_rust_method_object_parts(AbstractMethodObject *object, MethodParts *parts) noexcept {
    auto *method = object->method();
    Value receiver = Value::nil();
    Value module_or_class = Value::nil();
    SymbolObject *missing_name = nullptr;
    if (object->type() == Object::Type::Method) {
        auto *bound = static_cast<MethodObject *>(object);
        receiver = bound->receiver();
        missing_name = bound->missing_name();
    } else {
        module_or_class = static_cast<UnboundMethodObject *>(object)->module_or_class();
    }
    *parts = { nat_llvm_pack(receiver), nat_llvm_pack(module_or_class), nat_llvm_pack(method->owner()), method, method->original_method(), missing_name, static_cast<int32_t>(method->arity()) };
}

extern "C" uint64_t nat_rust_method_object_name(AbstractMethodObject *object) noexcept {
    return nat_llvm_pack(SymbolObject::intern(object->method()->name()));
}

extern "C" Rust::Status nat_rust_method_object_create(uint64_t receiver, Method *method, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(MethodObject::create(nat_llvm_unpack(receiver), method)); }, native_exception, payload);
}

extern "C" uint64_t nat_rust_args_shift_first(Env *env, Args *args) noexcept {
    return nat_llvm_pack(args->shift(env, true));
}

extern "C" Rust::Status nat_rust_method_text(const Method *method, uint8_t kind, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        switch (kind) {
        case 0:
            return nat_llvm_pack(StringObject::create(method->name()));
        case 1:
            return nat_llvm_pack(StringObject::create(method->original_name()));
        default:
            if (!method->get_file())
                return nat_llvm_pack(Value::nil());
            return nat_llvm_pack(StringObject::create(method->get_file().value()));
        }
    },
        native_exception, payload);
}

extern "C" size_t nat_rust_method_line(const Method *method) noexcept {
    return method->get_line().value_or(0);
}

extern "C" Rust::Status nat_rust_unbound_method_create(ModuleObject *module, Method *method, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(UnboundMethodObject::create(module, method)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_method_object_create_missing(uint64_t receiver, Method *method, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(MethodObject::create(nat_llvm_unpack(receiver), method, name)); }, native_exception, payload);
}

}
