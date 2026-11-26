#pragma once

#include "natalie/forward.hpp"
#include "natalie/value.hpp"

namespace Natalie {

// Floats are laid out by src/float_object.rs. These wrap its entry points.

Value float_new(double number);
double float_value(Value float_value);
Value float_to_s(double number);
void build_float_constants(ClassObject *klass);

}
