#pragma once

#include "natalie/forward.hpp"
#include "natalie/value.hpp"

namespace Natalie {

// Floats are laid out by src/float_object.rs. These wrap its entry points.

double float_value(Value float_value);
Value float_to_s(double number);

}
