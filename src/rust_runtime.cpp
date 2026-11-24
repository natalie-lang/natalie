#include "natalie/rust_runtime.hpp"
#include "natalie/llvm_runtime.hpp"

namespace Natalie::Rust {

extern "C" Status nat_rust_yield(Env *env, Block *block, const uint64_t *argument, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        auto args = argument ? Args { nat_llvm_unpack(*argument) } : Args {};
        return nat_llvm_pack(block->run(env, std::move(args), nullptr));
    },
        native_exception, payload);
}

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

}
