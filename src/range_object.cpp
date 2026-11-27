#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_range_to_a(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_new_arithmetic_sequence(Env *, uint64_t, uint64_t, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

}
