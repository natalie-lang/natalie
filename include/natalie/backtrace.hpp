#pragma once

#include "natalie/env.hpp"
#include "natalie/forward.hpp"
#include "natalie/gc.hpp"
#include <cstddef>

namespace Natalie {
class Backtrace : public Cell {
public:
    Backtrace();
    ~Backtrace() override;

    Backtrace(const Backtrace &) = delete;
    Backtrace &operator=(const Backtrace &) = delete;

    void add_item(Env *env, const String &file, size_t line);
    ArrayObject *to_ruby_array();
    ArrayObject *to_ruby_backtrace_locations_array();

    TM::String dbg_inspect(int indent = 0) const override;

private:
    ArrayObject *render(bool locations);

    // Capacity and alignment are checked by BacktraceData in Rust.
    alignas(8) std::byte m_data[24];
};

}
