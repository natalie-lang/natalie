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

extern "C" Rust::Status nat_rust_invoke_bound_method_missing(Env *env, uint64_t receiver, SymbolObject *name, Args *args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_method_call([&](auto *exit) { return nat_llvm_unpack(receiver)->method_missing_send(env, name, std::move(*args), block, exit); }, native_exception, payload);
}

Rust::Status MethodObject::call_checked(Env *env, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_call_bound_method(env, nat_llvm_pack(m_object), m_method, m_method_missing_name, &args, block, native_exception, payload);
}

Rust::Status MethodObject::invoke_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return self.as_method()->call_checked(env, std::move(args), block, native_exception, payload);
}

Value MethodObject::call(Env *env, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = call_checked(env, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status UnboundMethodObject::bind_call_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_at_least(env, 1);
        auto receiver = args.shift(env, true);
        auto bound = self.as_unbound_method()->bind(env, receiver);
        return MethodObject::invoke_checked(env, bound, std::move(args), block, native_exception, payload);
    },
        native_exception, payload);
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

bool MethodObject::eq(Env *env, Value other_value) {
    if (other_value.is_method()) {
        auto other = other_value.as_method();
        return m_object == other->m_object && (m_method == other->m_method || (m_method->original_method() && m_method->original_method() == other->m_method));
    } else {
        return false;
    }
}

Value MethodObject::ltlt(Env *env, Value other) {
    return to_proc(env)->ltlt(env, other);
}

Value MethodObject::gtgt(Env *env, Value other) {
    return to_proc(env)->gtgt(env, other);
}

Value MethodObject::hash() const {
    return Value::integer(HashKeyHandler<String>::hash(m_method->original_name()));
}

Value MethodObject::source_location() {
    auto method = m_method;

    if (m_method->original_method())
        method = m_method->original_method();

    if (!method->get_file())
        return Value::nil();

    return ArrayObject::create({ StringObject::create(method->get_file().value()), Value::integer(static_cast<nat_int_t>(method->get_line().value())) });
}

Value MethodObject::unbind(Env *env) {
    if (m_object->singleton_class()) {
        return UnboundMethodObject::create(m_object->singleton_class(), m_method);
    } else {
        return UnboundMethodObject::create(m_object.klass(), m_method);
    }
}

}
