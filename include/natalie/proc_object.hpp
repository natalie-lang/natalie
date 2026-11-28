#pragma once

#include <exception>

#include "natalie/args.hpp"
#include "natalie/forward.hpp"
#include "natalie/rust_runtime.hpp"
#include "natalie/value.hpp"

namespace Natalie {

// Procs are laid out by src/proc_object.rs. These wrap its entry points.

Value proc_new(Block *block, nat_int_t break_point = 0);
Value proc_call(Env *, Value proc, Args && = {}, Block * = nullptr);

inline Value proc_from_block_maybe(Block *block) {
    return block ? proc_new(block) : Value::nil();
}

}
