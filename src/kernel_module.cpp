#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "natalie/thread_object.hpp"

#include <cmath>
#include <fcntl.h>
#include <spawn.h>
#include <stdio.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>

extern char **environ;

namespace Natalie {

static bool exception_argument_to_bool(Env *env, Optional<Value> exception_arg) {
    if (!exception_arg)
        return true;
    auto exception = exception_arg.value();
    if (!exception.is_false() && !exception.is_true())
        env->raise("ArgumentError", "expected true or false as exception: {}", exception.inspected(env));
    return exception.is_true();
}

// Keep these tags in sync with kernel_module.rs.
enum class CollectionConversion : uint8_t { Array,
    Hash,
    String };

extern "C" Rust::Status nat_rust_kernel_convert_collection(Env *, uint64_t, CollectionConversion, std::exception_ptr *, uint64_t *) noexcept;

// Keep these tags in sync with KernelExit in kernel_module.rs.
enum class KernelExit : uint8_t {
    Exit,
    ExitBang,
    Abort,
};

extern "C" Rust::Status nat_rust_kernel_exit(Env *, KernelExit, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_kernel_complex(Env *, uint64_t, uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_kernel_rational(Env *, uint64_t, uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_kernel_integer(Env *, uint64_t, uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

using NumericPairConversion = decltype(&nat_rust_kernel_complex);

Value KernelModule::Integer(Env *env, Value value, Optional<Value> base, Optional<Value> exception) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto raise = exception_argument_to_bool(env, exception);
    auto status = nat_rust_kernel_integer(env, nat_llvm_pack(value), nat_llvm_pack(base.value_or(Value::nil())), base.has_value(), raise, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value KernelModule::Integer(Env *env, Value value, nat_int_t base, bool exception) {
    return Integer(env, value, Optional<Value> { Value::integer(base) }, exception ? Value::True() : Value::False());
}

extern "C" Rust::Status nat_rust_kernel_float(Env *, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

Value KernelModule::Float(Env *env, Value value, bool exception) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_kernel_float(env, nat_llvm_pack(value), exception, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Keep these tags in sync with KernelOutput in kernel_module.rs.
enum class KernelOutput : uint8_t {
    P,
    Print,
    Puts,
};

extern "C" Rust::Status nat_rust_kernel_output(Env *, KernelOutput, const Args *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_kernel_raise(Env *, Args *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_raise_errno_code(Env *env, int code, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status { env->raise_errno(code); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_kernel_throw(Env *, uint64_t tag, uint64_t value, std::exception_ptr *, uint64_t *) noexcept;

// Keep these tags in sync with KernelObjectOperation in kernel_module.rs.
enum class KernelObjectOperation : uint8_t {
    Class,
    Extend,
    InitializeCopy,
};

extern "C" Rust::Status nat_rust_kernel_object_operation(Env *, KernelObjectOperation, uint64_t, const Args *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_install_singleton_method(Env *env, uint64_t receiver, uint64_t name, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(Object::define_singleton_method(env, nat_llvm_unpack(receiver), nat_llvm_unpack(name).as_symbol(), block));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_define_singleton_method(Env *, uint64_t receiver, uint64_t name, uint64_t source, bool has_source, Block *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_object_dup(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value KernelModule::dup(Env *env, Value self) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_object_dup(env, nat_llvm_pack(self), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

using Rust::IvarOperation;

extern "C" Object *nat_rust_ivar_receiver(uint64_t receiver) noexcept {
    auto self = nat_llvm_unpack(receiver);
    return self.has_instance_variables() ? self.object() : nullptr;
}

extern "C" Rust::Status nat_rust_coerce_ivar_name(Env *env, uint64_t name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return reinterpret_cast<uintptr_t>(Object::to_instance_variable_name(env, nat_llvm_unpack(name)));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_check_ivar_mutable(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto self = nat_llvm_unpack(receiver);
        self.assert_not_frozen(env);
        return reinterpret_cast<uintptr_t>(self.object());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_reflect_ivar(Env *, uint64_t receiver, uint64_t name, uint64_t value, IvarOperation, std::exception_ptr *, uint64_t *) noexcept;

bool KernelModule::is_a(Env *env, Value self, Value module) {
    if (!module.is_module())
        env->raise("TypeError", "class or module required");

    return self.is_a(env, module.as_module());
}

extern "C" Rust::Status nat_rust_stop_iteration_result(Env *env, uint64_t exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        GlobalEnv::the()->set_rescued(true);
        Rust::CheckedExit exit;
        auto result = Value { reinterpret_cast<ExceptionObject *>(exception) }.send(env, "result"_s, {}, nullptr, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_kernel_loop(Env *, uint64_t receiver, Block *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_kernel_tap(Env *, uint64_t receiver, Block *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_take_send_name(Env *env, Args *args, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        args->ensure_argc_at_least(env, 1);
        auto *name = args->shift(env, true).to_symbol(env, Value::Conversion::Strict);
        return reinterpret_cast<uintptr_t>(name);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_dynamic_send(Env *, uint64_t receiver, Args *, Block *, bool public_only, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_respond_to(Env *, uint64_t receiver, uint64_t name, bool include_all, std::exception_ptr *, uint64_t *) noexcept;

}
