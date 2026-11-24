#include "natalie/llvm_runtime.hpp"
#include "natalie/throw_catch_exception.hpp"

#include <exception>

namespace Natalie {

enum class TapStatus : uint32_t {
    Ok = 0,
    MissingBlock = 1,
    RubyException = 2,
    RubyThrow = 3,
    NativeException = 4,
};

struct TapContext {
    Env *env;
    Block *block;
    std::exception_ptr native_exception;
};

extern "C" {
using TapYield = TapStatus(void *context, uint64_t receiver, uint64_t *payload) noexcept;

// Keep C++ unwinding on this side of the ABI. An abnormal outcome carries
// the original exception or jump so the legacy caller can resume unwinding.
static TapStatus yield_for_tap(void *context, uint64_t receiver, uint64_t *payload) noexcept {
    auto &tap = *static_cast<TapContext *>(context);
    try {
        Value args[] = { nat_llvm_unpack(receiver) };
        tap.block->run(tap.env, Args(1, args), nullptr);
        return TapStatus::Ok;
    } catch (ExceptionObject *exception) {
        *payload = reinterpret_cast<uintptr_t>(exception);
        return TapStatus::RubyException;
    } catch (ThrowCatchException *jump) {
        *payload = reinterpret_cast<uintptr_t>(jump);
        return TapStatus::RubyThrow;
    } catch (...) {
        tap.native_exception = std::current_exception();
        return TapStatus::NativeException;
    }
}

TapStatus nat_rust_kernel_tap(void *context, TapYield *yield, uint64_t receiver, uint64_t *payload) noexcept;
}

Value KernelModule::tap(Env *env, Value self, Block *block) {
    TapContext context { env, block, {} };
    uint64_t payload;
    switch (nat_rust_kernel_tap(&context, block ? yield_for_tap : nullptr, nat_llvm_pack(self), &payload)) {
    case TapStatus::Ok:
        return nat_llvm_unpack(payload);
    case TapStatus::MissingBlock:
        env->raise("LocalJumpError", "no block given (yield)");
    case TapStatus::RubyException:
        throw reinterpret_cast<ExceptionObject *>(payload);
    case TapStatus::RubyThrow:
        throw reinterpret_cast<ThrowCatchException *>(payload);
    case TapStatus::NativeException:
        std::rethrow_exception(context.native_exception);
    }
    std::terminate();
}

}
