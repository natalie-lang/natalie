#pragma once

#include "natalie/array_storage.hpp"
#include "natalie/gc.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

// Rust allocates, traces, and releases these (nat_rust_allocate_local_variables,
// nat_rust_trace_rust_cell).
class LocalVariables : public Cell {
    friend struct ObjectLayout;

public:
    LocalVariables() = delete;

    ArrayStorage *storage() { return &m_values; }

    String dbg_inspect(int indent = 0) const {
        return String::format("<LocalVariables {h} size={}>", this, m_values.size());
    }

private:
    ArrayStorage m_values;
};

}
