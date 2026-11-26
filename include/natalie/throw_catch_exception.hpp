#pragma once

#include "natalie/forward.hpp"
#include "natalie/value.hpp"
#include <cstddef>

namespace Natalie {

class ThrowCatchException;

class ThrowCatchException : public Cell {
    friend struct ObjectLayout;

public:
    ThrowCatchException(Value name, Optional<Value> value = {});
    ~ThrowCatchException();

    ThrowCatchException(const ThrowCatchException &) = delete;
    ThrowCatchException &operator=(const ThrowCatchException &) = delete;

    Value get_name() const;
    Optional<Value> get_value() const;

    void visit_children(Visitor &visitor) const;

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<ThrowCatchException {h}>", this);
    }

private:
    // Capacity and alignment are checked by ThrowData in Rust.
    alignas(8) std::byte m_data[24];
};

}
