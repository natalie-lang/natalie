#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <math.h>

namespace Natalie {

extern "C" Rust::Status nat_rust_new_float(double, std::exception_ptr *, uint64_t *) noexcept;
extern "C" double nat_rust_float_value(uint64_t) noexcept;

Value float_new(double number) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_new_float(number, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

double float_value(Value value) {
    assert(value.is_float());
    return nat_rust_float_value(nat_llvm_pack(value));
}

// Keep these tags in sync with float_object.rs.
enum class FloatFormat : uint8_t {
    Display,
    Marshal,
};

extern "C" Rust::Status nat_rust_format_float(double, FloatFormat, std::exception_ptr *, uint64_t *) noexcept;

static Value format_float(double value, FloatFormat format) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_format_float(value, format, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value float_to_s(double number) {
    return format_float(number, FloatFormat::Display);
}

// Keep these tags in sync with float_object.rs.
}
