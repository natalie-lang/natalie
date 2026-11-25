#pragma once

#include "natalie.hpp"

namespace Natalie {

namespace Rust {

    // Keep these tags in sync with DecimalRounding in src/integer_methods.rs.
    enum class DecimalRounding : uint8_t {
        Floor,
        Ceil,
        Truncate,
        HalfUp,
        HalfDown,
        HalfEven,
    };

}

int rounding_precision(Env *, Optional<Value>);
Rust::DecimalRounding rounding_mode_from_value(Env *, Optional<Value>);

}
