#include "natalie/rounding_mode.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <strings.h>

namespace Natalie {

int rounding_precision(Env *env, Optional<Value> argument) {
    return argument ? IntegerMethods::convert_to_int(env, *argument) : 0;
}

Rust::DecimalRounding rounding_mode_from_value(Env *env, Optional<Value> value_arg) {
    auto value = value_arg.value_or(Value::nil());
    if (value.is_nil())
        return Rust::DecimalRounding::HalfUp;

    auto string = value.is_symbol() ? Value(value.as_symbol()->to_s(env)) : StringObject::try_convert(env, value);
    if (!string.is_nil()) {
        auto *mode = string.as_string();
        mode->assert_ascii_compatible_encoding(env);
        auto length = mode->bytesize();
        auto *text = mode->c_str();
        if (length == 2 && strncasecmp(text, "up", length) == 0)
            return Rust::DecimalRounding::HalfUp;
        if (length == 4 && strncasecmp(text, "down", length) == 0)
            return Rust::DecimalRounding::HalfDown;
        if (length == 4 && strncasecmp(text, "even", length) == 0)
            return Rust::DecimalRounding::HalfEven;
    }
    env->raise("ArgumentError", "invalid rounding mode: {}", value.to_s(env)->string());
}

extern "C" Rust::Status nat_rust_rounding_precision(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return static_cast<uint64_t>(static_cast<int64_t>(rounding_precision(env, nat_llvm_unpack(value))));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_rounding_mode(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return static_cast<uint64_t>(rounding_mode_from_value(env, nat_llvm_unpack(value)));
    },
        native_exception, payload);
}

}
