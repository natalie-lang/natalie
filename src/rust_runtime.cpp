#include "natalie.hpp"

#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie::Rust {

uint64_t unwrap(Status status, uint64_t payload, const std::exception_ptr &native_exception) {
    switch (status) {
    case Status::Ok:
        return payload;
    case Status::RubyException:
        throw reinterpret_cast<ExceptionObject *>(payload);
    case Status::RubyThrow:
        throw reinterpret_cast<ThrowCatchException *>(payload);
    case Status::NativeException:
        std::rethrow_exception(native_exception);
    }
    std::terminate();
}

// Rethrows a native C++ exception that Rust captured for compiled code,
// which still unwinds C++ exceptions. `slot` is a std::exception_ptr that
// started zeroed.
extern "C" [[noreturn]] void nat_rust_rethrow_native_exception(std::exception_ptr *slot) {
    auto exception = *slot;
    slot->~exception_ptr();
    std::rethrow_exception(exception);
}

// Environment strings use the default internal encoding when one is set.
}
