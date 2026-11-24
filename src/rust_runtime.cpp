#include "natalie/rust_runtime.hpp"
#include "natalie/llvm_runtime.hpp"

namespace Natalie::Rust {

extern "C" Status nat_rust_push_args(size_t count, const uint64_t *arguments, size_t *start, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    *start = tl_current_arg_stack->size();
    return capture_status([&] {
        for (size_t i = 0; i < count; ++i)
            tl_current_arg_stack->push(nat_llvm_unpack(arguments[i]));
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" void nat_rust_pop_args(size_t start) noexcept {
    tl_current_arg_stack->set_size(start);
}

extern "C" Status nat_rust_yield(Env *env, Block *block, size_t start, size_t count, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        auto args = Args::borrow_stack_frame(start, count);
        return block->run_checked(env, std::move(args), nullptr, native_exception, payload);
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
