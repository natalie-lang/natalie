#include "natalie/rust_runtime.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/throw_catch_exception.hpp"

namespace Natalie::Rust {

// Carry the original exception or jump back to the C++ caller without
// unwinding through Rust.
extern "C" Status nat_rust_yield_one(Env *env, Block *block, uint64_t argument, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    try {
        auto value = nat_llvm_unpack(argument);
        *payload = nat_llvm_pack(block->run(env, Args(1, &value), nullptr));
        return Status::Ok;
    } catch (ExceptionObject *exception) {
        *payload = reinterpret_cast<uintptr_t>(exception);
        return Status::RubyException;
    } catch (ThrowCatchException *jump) {
        *payload = reinterpret_cast<uintptr_t>(jump);
        return Status::RubyThrow;
    } catch (...) {
        *native_exception = std::current_exception();
        return Status::NativeException;
    }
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
