#pragma once

#include "natalie/forward.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"
#include <cstddef>

namespace Natalie {

class Thread::Backtrace::LocationObject : public Object {
public:
    LocationObject();
    LocationObject(ClassObject *klass);
    LocationObject(const String &source_location, const String &file, size_t line);
    LocationObject(const char *file, size_t file_len, const char *label, size_t label_len, size_t line);

    Value absolute_path(Env *) const;
    StringObject *inspect(Env *) const;
    Value lineno() const;
    Value path() const;
    Value label() const;
    StringObject *to_s() const;

    virtual void visit_children(Visitor &) const override;

private:
    // Capacity and alignment are checked by LocationData in Rust.
    alignas(8) std::byte m_data[24];
};

}
