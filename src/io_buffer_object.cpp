#include "natalie.hpp"

namespace Natalie {

extern "C" bool nat_rust_io_buffer_source_is_string(const Object *source) noexcept {
    return source->type() == Object::Type::String;
}

}
