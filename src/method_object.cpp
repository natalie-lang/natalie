#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_call_bound_method(Env *, uint64_t receiver, const Method *, SymbolObject *, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_call_method_object(Env *, uint64_t, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" const Method *nat_rust_method_object_method(uint64_t) noexcept;
extern "C" uint64_t nat_rust_method_object_receiver(uint64_t) noexcept;

}
