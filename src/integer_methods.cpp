#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <math.h>

namespace Natalie {

extern "C" Rust::Status nat_rust_format_integer(Env *, uint64_t, int, std::exception_ptr *, uint64_t *) noexcept;

// Keep the ABI tags in sync with integer_methods.rs.
enum class IntegerArithmetic : uint8_t {
    Add,
    Subtract,
    Multiply,
    Negate,
    Absolute,
    Successor,
    Predecessor,
    Divide,
    Modulo,
    Divmod,
};

extern "C" Rust::Status nat_rust_integer_arithmetic(Env *, uint64_t, uint64_t, IntegerArithmetic, std::exception_ptr *, uint64_t *) noexcept;

// Keep the ABI tags in sync with integer_methods.rs.
enum class IntegerIteration : uint8_t {
    Times,
    Upto,
    Downto,
};

extern "C" Rust::Status nat_rust_integer_iteration_size(Env *, uint64_t, uint64_t, IntegerIteration, std::exception_ptr *, uint64_t *) noexcept;

// Keep these tags in sync with integer_methods.rs.
enum class CharacterEncoding : uint8_t {
    Ascii,
    Binary,
    Utf8,
    Other,
};

extern "C" Rust::Status nat_rust_integer_chr(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

int IntegerMethods::convert_to_int(Env *env, Value arg) {
    auto number = arg.to_int(env).to_nat_int_t_or_none();
    if (!number)
        env->raise("RangeError", "bignum too big to convert into 'long'");
    if (*number < INT_MIN || *number > INT_MAX)
        env->raise("RangeError", "integer {} too {} to convert to 'int'", *number, *number < INT_MIN ? "small" : "big");
    return static_cast<int>(*number);
}

}
