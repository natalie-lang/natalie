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

extern "C" Rust::Status nat_rust_call_method_object(Env *, uint64_t, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" const Method *nat_rust_method_object_method(uint64_t) noexcept;
extern "C" uint64_t nat_rust_method_object_receiver(uint64_t) noexcept;

ProcObject *method_object_to_proc(Env *env, Value method_object) {
    auto *method = nat_rust_method_object_method(nat_llvm_pack(method_object));
    auto receiver = nat_llvm_unpack(nat_rust_method_object_receiver(nat_llvm_pack(method_object)));
    auto closure = Env::create();
    closure->set_lexical_scope(method->lexical_scope());
    if (method->get_file()) {
        closure->set_file(method->get_file().value().c_str());
        closure->set_line(method->get_line().value_or(0));
    }
    closure->var_set("method", 0, true, method_object);
    auto checked_fn = [](Env *env, Value, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
        return Rust::capture_status([&] {
            auto object = env->outer()->var_get("method", 0);
            return nat_rust_call_method_object(env, nat_llvm_pack(object), &args, block, native_exception, payload);
        },
            native_exception, payload);
    };
    auto block = Block::create(*closure, receiver, nullptr, method->arity(), false, Block::BlockType::MethodProc, method->parameters(), checked_fn);
    return ProcObject::create(block);
}

extern "C" Rust::Status nat_rust_method_object_to_proc(Env *env, uint64_t method_object, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(method_object_to_proc(env, nat_llvm_unpack(method_object))); }, native_exception, payload);
}

extern "C" int32_t nat_rust_method_info(const Method *method, uint64_t *owner, const Method **original) noexcept {
    *owner = nat_llvm_pack(method->owner());
    *original = method->original_method();
    return static_cast<int32_t>(method->arity());
}

extern "C" Rust::Status nat_rust_method_symbol(const Method *method, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(SymbolObject::intern(method->name())); }, native_exception, payload);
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

}
