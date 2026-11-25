#include "natalie.hpp"

namespace Natalie {

extern "C" IoBufferState *nat_rust_io_buffer_state(IoBufferObject *buffer) noexcept {
    return buffer->state();
}

extern "C" bool nat_rust_io_buffer_source_is_string(const Object *source) noexcept {
    return source->type() == Object::Type::String;
}

}
