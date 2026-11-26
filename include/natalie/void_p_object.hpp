#pragma once

#include "natalie/forward.hpp"
#include "natalie/gc/cell.hpp"
#include "natalie/value.hpp"

namespace Natalie {

// Native data objects (Object type VoidP) hold a pointer for native code.
// src/void_p_object.rs lays them out; these wrap its entry points.

// Runs with the pointer when the object is collected, unless it's null.
using VoidPCleanup = void (*)(void *);

// Traces Ruby values the pointer refers to.
using VoidPVisit = void (*)(Value object, Cell::Visitor &);

Value void_p_create(void *pointer, VoidPCleanup cleanup = nullptr);
void *void_p_pointer(Value object);
void void_p_set_pointer(Value object, void *pointer);
void void_p_set_visit(Value object, VoidPVisit visit);

}
