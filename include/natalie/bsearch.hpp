#pragma once

#include "natalie.hpp"

namespace Natalie {
enum class BSearchCheckResult {
    SMALLER = 0,
    BIGGER = 1,
    EQUAL = 2
};

BSearchCheckResult binary_search_check(Env *, Value);
Value binary_search_integer(Env *, nat_int_t, nat_int_t, Block *, bool = false);
Value binary_search_float(Env *, double, double, Block *, bool = false);

}
