#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" ConverterState *nat_rust_converter_state(EncodingConverterObject *converter) noexcept {
    return converter->state();
}

extern "C" EncodingObject *nat_rust_encoding_object(size_t number) noexcept {
    return EncodingObject::get(static_cast<Encoding>(number));
}

extern "C" EncodingObject *nat_rust_converter_default_internal() noexcept {
    return EncodingObject::default_internal();
}

// Looks up an encoding the way Encoding.find does, or only by name. Returns
// null when there is none.
extern "C" Rust::Status nat_rust_converter_find_encoding(Env *env, uint64_t encoding, bool by_name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(encoding);
        EncodingObject *result = nullptr;
        if (value.is_encoding()) {
            result = value.as_encoding();
        } else if (by_name) {
            result = EncodingObject::find_encoding_by_name(env, value.to_str(env)->string());
        } else {
            auto found = EncodingObject::find(env, value);
            if (found.is_encoding())
                result = found.as_encoding();
        }
        return reinterpret_cast<uintptr_t>(result);
    },
        native_exception, payload);
}

}
