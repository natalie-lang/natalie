#pragma once

#include "natalie/forward.hpp"
#include <cstdint>
#include <exception>

namespace Natalie::Rust {

enum class Status : uint32_t {
    Ok = 0,
    RubyException = 1,
    RubyThrow = 2,
    NativeException = 3,
};

uint64_t unwrap(Status status, uint64_t payload, const std::exception_ptr &native_exception);

}
