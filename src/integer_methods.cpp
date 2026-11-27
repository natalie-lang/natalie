#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <math.h>

namespace Natalie {

extern "C" Rust::Status nat_rust_format_integer(Env *, uint64_t, int, std::exception_ptr *, uint64_t *) noexcept;

Value IntegerMethods::to_f(Integer self) {
    return float_new(self.to_double());
}

// Keep the ABI tags in sync with integer_methods.rs.
enum class IntegerArithmetic : uint8_t {
    Add,
    Subtract,
    Multiply,
    Negate,
    Absolute,
    Successor,
    Predecessor,
    Divide,
    Modulo,
    Divmod,
};

extern "C" Rust::Status nat_rust_integer_arithmetic(Env *, uint64_t, uint64_t, IntegerArithmetic, std::exception_ptr *, uint64_t *) noexcept;

Value IntegerMethods::sub(Env *env, Integer self, Value other) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(other), IntegerArithmetic::Subtract, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value IntegerMethods::mod(Env *env, Integer self, Value other) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(other), IntegerArithmetic::Modulo, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value IntegerMethods::div(Env *env, Integer self, Value other) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(other), IntegerArithmetic::Divide, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Keep the ABI tags in sync with integer_methods.rs.
enum class IntegerIteration : uint8_t {
    Times,
    Upto,
    Downto,
};

extern "C" Rust::Status nat_rust_integer_iteration_size(Env *, uint64_t, uint64_t, IntegerIteration, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status integer_iteration_size_block(Env *env, Value self, Args &&, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto endpoint = env->outer()->var_get("endpoint", 0);
        auto mode = static_cast<IntegerIteration>(env->outer()->var_get("mode", 1).integer().to_nat_int_t());
        return nat_rust_integer_iteration_size(env, nat_llvm_pack(self), nat_llvm_pack(endpoint), mode, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_iteration_enumerator(Env *env, uint64_t receiver, uint64_t limit, IntegerIteration mode, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto self = nat_llvm_unpack(receiver);
        auto endpoint = nat_llvm_unpack(limit);
        auto closure = Env::create();
        closure->var_set("endpoint", 0, true, endpoint);
        closure->var_set("mode", 1, true, Value::integer(static_cast<int>(mode)));
        auto *size = Block::create(*closure, self, nullptr, 0, false, Block::BlockType::Proc, nullptr, integer_iteration_size_block);
        Rust::CheckedExit exit;
        auto method = mode == IntegerIteration::Times ? "times"_s : mode == IntegerIteration::Upto ? "upto"_s
                                                                                                   : "downto"_s;
        auto args = mode == IntegerIteration::Times ? Args { method } : Args { method, endpoint };
        auto result = self.send(env, "enum_for"_s, std::move(args), size, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

// Keep these tags in sync with integer_methods.rs.
enum class CharacterEncoding : uint8_t {
    Ascii,
    Binary,
    Utf8,
    Other,
};

extern "C" Rust::Status nat_rust_integer_chr(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

Value IntegerMethods::chr(Env *env, Integer self, Optional<Value> encoding) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_chr(env, nat_llvm_pack(self), nat_llvm_pack(encoding.value_or(Value::nil())), encoding.has_value(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

nat_int_t IntegerMethods::convert_to_nat_int_t(Env *env, Value arg) {
    auto integer = arg.to_int(env);
    return convert_to_native_type<nat_int_t>(env, integer);
}

int IntegerMethods::convert_to_int(Env *env, Value arg) {
    auto number = arg.to_int(env).to_nat_int_t_or_none();
    if (!number)
        env->raise("RangeError", "bignum too big to convert into 'long'");
    if (*number < INT_MIN || *number > INT_MAX)
        env->raise("RangeError", "integer {} too {} to convert to 'int'", *number, *number < INT_MIN ? "small" : "big");
    return static_cast<int>(*number);
}

}
