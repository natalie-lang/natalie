#pragma once

#include "natalie.hpp"

namespace Natalie {
Value binary_search_integer(Env *, Value, Value, Block *, bool = false);
Value binary_search_float(Env *, double, double, Block *, bool = false);

}
