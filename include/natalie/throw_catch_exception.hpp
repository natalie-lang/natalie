#pragma once

#include "natalie/forward.hpp"
#include "natalie/value.hpp"
#include <cstddef>
#include <cstdint>
#include <cstring>

namespace Natalie {

extern "C" uint64_t nat_rust_throw_data_tag(const void *) noexcept;
extern "C" bool nat_rust_throw_data_value(const void *, uint64_t *) noexcept;

// A handle for throw exits, which Rust allocates. The accessors are inline
// so native extensions don't depend on a C++ object file.
class ThrowCatchException : public Cell {
    friend struct ObjectLayout;

public:
    ThrowCatchException() = delete;
    ThrowCatchException(const ThrowCatchException &) = delete;
    ThrowCatchException &operator=(const ThrowCatchException &) = delete;

    Value get_name() const {
        return from_bits(nat_rust_throw_data_tag(m_data));
    }

    Optional<Value> get_value() const {
        uint64_t bits;
        if (!nat_rust_throw_data_value(m_data, &bits))
            return {};
        return from_bits(bits);
    }

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<ThrowCatchException {h}>", this);
    }

private:
    static Value from_bits(uint64_t bits) {
        Value value;
        memcpy(static_cast<void *>(&value), &bits, sizeof(value));
        return value;
    }

    // Capacity and alignment are checked by ThrowData in Rust.
    alignas(8) std::byte m_data[24];
};

}
