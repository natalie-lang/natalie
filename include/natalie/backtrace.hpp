#pragma once

#include "natalie/env.hpp"
#include "natalie/forward.hpp"
#include "natalie/gc.hpp"
#include <cstddef>

namespace Natalie {
class Backtrace : public Cell {
    friend struct ObjectLayout;

public:
    Backtrace();
    ~Backtrace();

    Backtrace(const Backtrace &) = delete;
    Backtrace &operator=(const Backtrace &) = delete;

    static Backtrace *capture(Env *);
    ArrayObject *to_ruby_array();
    ArrayObject *to_ruby_backtrace_locations_array();

    TM::String dbg_inspect(int indent = 0) const;

private:
    ArrayObject *render(bool locations, size_t start, size_t count);

    // Capacity and alignment are checked by BacktraceData in Rust.
    alignas(8) std::byte m_data[24];

public:
    const void *data() const { return m_data; }
};

}
