#include "natalie/rounding_mode.hpp"

#include <strings.h>

namespace Natalie {

RoundingMode rounding_mode_from_value(Env *env, Optional<Value> value_arg, RoundingMode default_rounding_mode) {
    auto value = value_arg.value_or(Value::nil());
    if (value.is_nil())
        return default_rounding_mode;

    auto string = value.is_symbol() ? Value(value.as_symbol()->to_s(env)) : StringObject::try_convert(env, value);
    if (!string.is_nil()) {
        auto *mode = string.as_string();
        mode->assert_ascii_compatible_encoding(env);
        auto length = mode->bytesize();
        auto *text = mode->c_str();
        if (length == 2 && strncasecmp(text, "up", length) == 0)
            return RoundingMode::Up;
        if (length == 4 && strncasecmp(text, "down", length) == 0)
            return RoundingMode::Down;
        if (length == 4 && strncasecmp(text, "even", length) == 0)
            return RoundingMode::Even;
    }
    env->raise("ArgumentError", "invalid rounding mode: {}", value.to_s(env)->string());
}

}
