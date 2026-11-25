#include "natalie/rounding_mode.hpp"

#include <strings.h>

namespace Natalie {

int rounding_precision(Env *env, Optional<Value> argument) {
    if (!argument)
        return 0;
    auto integer = argument->to_int(env);
    if (integer.is_bignum() && (integer < LLONG_MIN || integer > LLONG_MAX))
        env->raise("RangeError", "bignum too big to convert into 'long'");
    auto number = integer.to_nat_int_t();
    if (number < INT_MIN || number > INT_MAX)
        env->raise("RangeError", "integer {} too {} to convert to 'int'", number, number < INT_MIN ? "small" : "big");
    return static_cast<int>(number);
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

}
