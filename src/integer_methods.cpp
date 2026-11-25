#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <math.h>

namespace Natalie {

extern "C" Rust::Status nat_rust_format_integer(Env *, uint64_t, int, std::exception_ptr *, uint64_t *) noexcept;

extern "C" const uint32_t *nat_rust_bignum_words(uint64_t value, size_t *count, bool *negative) noexcept {
    auto *bigint = nat_llvm_unpack(value).integer().bigint_pointer();
    *negative = bigint->is_negative();
    return bigint->words(*count);
}

extern "C" Rust::Status nat_rust_integer_text_string(const char *bytes, size_t length, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(StringObject::create(String(bytes, length), Encoding::US_ASCII));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_invalid_integer_radix(Env *env, int radix, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ArgumentError", "invalid radix {}", radix);
    },
        native_exception, payload);
}

Rust::Status IntegerMethods::to_s_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto radix = args.size() == 0 ? 10 : convert_to_int(env, args[0]);
        return nat_rust_format_integer(env, nat_llvm_pack(self), radix, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status IntegerMethods::inspect_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_format_integer(env, nat_llvm_pack(self), 10, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_to_float(uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value IntegerMethods::to_f(Integer self) {
    return FloatObject::create(self.to_double());
}

Rust::Status IntegerMethods::to_f_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_integer_to_float(nat_llvm_pack(self), native_exception, payload);
    },
        native_exception, payload);
}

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

extern "C" Rust::Status nat_rust_integer_arithmetic_native(uint64_t left, uint64_t right, IntegerArithmetic operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto lhs = nat_llvm_unpack(left).integer();
        auto rhs = nat_llvm_unpack(right).integer();
        switch (operation) {
        case IntegerArithmetic::Add:
            return nat_llvm_pack(lhs + rhs);
        case IntegerArithmetic::Subtract:
            return nat_llvm_pack(lhs - rhs);
        case IntegerArithmetic::Multiply:
            return nat_llvm_pack(lhs * rhs);
        default:
            NAT_UNREACHABLE();
        }
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_truncated_divmod(uint64_t left, uint64_t right, uint64_t *quotient, uint64_t *remainder, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto lhs = nat_llvm_unpack(left).integer();
        auto rhs = nat_llvm_unpack(right).integer();
        BigInt raw_quotient;
        BigInt raw_remainder;
        BigInt::div_mod(raw_quotient, raw_remainder, lhs.to_bigint(), rhs.to_bigint());
        bool remainder_nonzero = raw_remainder != 0ll;
        if (quotient)
            *quotient = nat_llvm_pack(Integer(std::move(raw_quotient)));
        if (remainder)
            *remainder = nat_llvm_pack(Integer(std::move(raw_remainder)));
        return remainder_nonzero;
    },
        native_exception, payload);
}

static Rust::Status integer_arithmetic_checked(Env *env, Value self, const Args &args, size_t argc, IntegerArithmetic operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, argc);
        return nat_rust_integer_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(args.at(0, Value::nil())), operation, native_exception, payload);
    },
        native_exception, payload);
}

#define NAT_DEFINE_INTEGER_ARITHMETIC(name, argc, operation)                                                                                                    \
    Rust::Status IntegerMethods::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return integer_arithmetic_checked(env, self, args, argc, IntegerArithmetic::operation, native_exception, payload);                                      \
    }

NAT_DEFINE_INTEGER_ARITHMETIC(add, 1, Add)
NAT_DEFINE_INTEGER_ARITHMETIC(sub, 1, Subtract)
NAT_DEFINE_INTEGER_ARITHMETIC(mul, 1, Multiply)
NAT_DEFINE_INTEGER_ARITHMETIC(div, 1, Divide)
NAT_DEFINE_INTEGER_ARITHMETIC(mod, 1, Modulo)
NAT_DEFINE_INTEGER_ARITHMETIC(divmod, 1, Divmod)
NAT_DEFINE_INTEGER_ARITHMETIC(negate, 0, Negate)
NAT_DEFINE_INTEGER_ARITHMETIC(abs, 0, Absolute)
NAT_DEFINE_INTEGER_ARITHMETIC(succ, 0, Successor)
NAT_DEFINE_INTEGER_ARITHMETIC(pred, 0, Predecessor)

#undef NAT_DEFINE_INTEGER_ARITHMETIC

Value IntegerMethods::sub(Env *env, Integer self, Value other) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(other), IntegerArithmetic::Subtract, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value IntegerMethods::div(Env *env, Integer self, Value other) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(other), IntegerArithmetic::Divide, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_integer_fdiv(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status IntegerMethods::fdiv_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_integer_fdiv(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), native_exception, payload);
    },
        native_exception, payload);
}

Value IntegerMethods::fdiv(Env *env, Integer numerator, Integer denominator) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_fdiv(env, nat_llvm_pack(numerator), nat_llvm_pack(denominator), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_integer_power(Env *, uint64_t, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" bool nat_rust_bignum_magnitude_bit(uint64_t exponent, uint32_t index) noexcept {
    return nat_llvm_unpack(exponent).integer().bigint_pointer()->get_bit(index);
}

extern "C" Rust::Status nat_rust_complex_power_base(Env *env, uint64_t base, uint64_t exponent, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(exponent);
        if (value.is_rational() && value.as_rational()->denominator(env).integer() != 1)
            return nat_llvm_pack(ComplexObject::create(nat_llvm_unpack(base)));
        return nat_llvm_pack(Value::nil());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_raise_integer_error(Env *env, const char *type, const char *message, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise(type, "{}", message);
    },
        native_exception, payload);
}

Value IntegerMethods::pow(Env *env, Integer self, Integer exponent) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_power(env, nat_llvm_pack(self), nat_llvm_pack(exponent), nat_llvm_pack(Value::nil()), false, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status IntegerMethods::pow_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_integer_power(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), nat_llvm_pack(Value::nil()), false, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status IntegerMethods::powmod_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        return nat_rust_integer_power(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), nat_llvm_pack(args.at(1, Value::nil())), args.size() == 2, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_compare_integer(Env *, uint64_t, uint64_t, Rust::NumericComparison, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_try_coerce_integer_operands(Env *env, uint64_t *left, uint64_t *right, bool allow_nil, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto other = nat_llvm_unpack(*right);
        auto name = "coerce"_s;
        if (!other.respond_to(env, name)) {
            *payload = 0;
            return Rust::Status::Ok;
        }

        Rust::CheckedExit exit;
        auto pair = other.send(env, name, Args { nat_llvm_unpack(*left) }, nullptr, &exit);
        if (exit.status != Rust::Status::Ok) {
            *payload = exit.payload;
            return exit.status;
        }
        if (allow_nil && pair.is_nil()) {
            *payload = 0;
            return Rust::Status::Ok;
        }
        if (!pair.is_array() || pair.as_array()->size() != 2)
            env->raise("TypeError", "coerce must return [x, y]");

        *left = nat_llvm_pack((*pair.as_array())[0]);
        *right = nat_llvm_pack((*pair.as_array())[1]);
        *payload = 1;
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_comparison_error(Env *env, uint64_t right, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto value = nat_llvm_unpack(right);
        auto description = value.is_nil() || value.is_true() || value.is_false() || value.is_symbol()
            ? value.inspected(env)
            : value.klass()->inspect_module();
        env->raise("ArgumentError", "comparison of Integer with {} failed", description);
    },
        native_exception, payload);
}

#define NAT_DEFINE_INTEGER_COMPARISON(name, operation)                                                                                                          \
    Rust::Status IntegerMethods::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                       \
            args.ensure_argc_is(env, 1);                                                                                                                        \
            return nat_rust_compare_integer(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), Rust::NumericComparison::operation, native_exception, payload);   \
        },                                                                                                                                                      \
            native_exception, payload);                                                                                                                         \
    }

NAT_DEFINE_INTEGER_COMPARISON(cmp, Order)
NAT_DEFINE_INTEGER_COMPARISON(eq, Equal)
NAT_DEFINE_INTEGER_COMPARISON(lt, Less)
NAT_DEFINE_INTEGER_COMPARISON(lte, LessOrEqual)
NAT_DEFINE_INTEGER_COMPARISON(gt, Greater)
NAT_DEFINE_INTEGER_COMPARISON(gte, GreaterOrEqual)

#undef NAT_DEFINE_INTEGER_COMPARISON

Value IntegerMethods::cmp(Env *env, Integer self, Value other) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_compare_integer(env, nat_llvm_pack(self), nat_llvm_pack(other), Rust::NumericComparison::Order, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Keep the ABI tags in sync with integer_methods.rs.
enum class IntegerIteration : uint8_t {
    Times,
    Upto,
    Downto,
};

extern "C" Rust::Status nat_rust_iterate_integer(Env *, uint64_t, uint64_t, IntegerIteration, Block *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_integer_iteration_size(Env *, uint64_t, uint64_t, IntegerIteration, std::exception_ptr *, uint64_t *) noexcept;

extern "C" int32_t nat_rust_compare_integers(uint64_t left, uint64_t right) noexcept {
    auto lhs = nat_llvm_unpack(left).integer();
    auto rhs = nat_llvm_unpack(right).integer();
    return (lhs > rhs) - (lhs < rhs);
}

extern "C" Rust::Status nat_rust_offset_iteration_integer(uint64_t value, int32_t offset, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(nat_llvm_unpack(value).integer() + Integer(offset)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_count_iteration_integers(uint64_t low, uint64_t high, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(high).integer() - nat_llvm_unpack(low).integer() + Integer(1));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_iteration_rational_limit(uint64_t endpoint, bool descending, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(endpoint);
        if (!value.is_rational())
            return nat_llvm_pack(Value::nil());
        auto *rational = value.as_rational();
        auto numerator = rational->numerator(nullptr).integer();
        auto denominator = rational->denominator(nullptr).integer();
        auto quotient = numerator.div_c(denominator);
        if (numerator.is_negative() != descending && !numerator.modulo_c(denominator).is_zero())
            quotient += descending ? 1 : -1;
        return nat_llvm_pack(quotient);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_iteration_past_endpoint(Env *env, uint64_t current, uint64_t endpoint, bool descending, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&]() -> uint64_t {
        return nat_llvm_unpack(current).send(env, descending ? "<"_s : ">"_s, { nat_llvm_unpack(endpoint) }).is_truthy();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_iteration_dynamic_size(Env *env, uint64_t start, uint64_t endpoint, bool descending, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto first = nat_llvm_unpack(start);
        auto last = nat_llvm_unpack(endpoint);
        auto span = last.send(env, "-"_s, { first });
        auto quotient = span.send(env, "div"_s, { Value::integer(descending ? -1 : 1) });
        return nat_llvm_pack(quotient.send(env, "+"_s, { Value::integer(1) }));
    },
        native_exception, payload);
}

static Rust::Status integer_iteration_size_block(Env *env, Value self, Args &&, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto endpoint = env->outer()->var_get("endpoint", 0);
        auto mode = static_cast<IntegerIteration>(env->outer()->var_get("mode", 1).integer().to_nat_int_t());
        return nat_rust_integer_iteration_size(env, nat_llvm_pack(self), nat_llvm_pack(endpoint), mode, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_iteration_enumerator(Env *env, uint64_t receiver, uint64_t limit, IntegerIteration mode, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto self = nat_llvm_unpack(receiver);
        auto endpoint = nat_llvm_unpack(limit);
        auto closure = Env::create();
        closure->var_set("endpoint", 0, true, endpoint);
        closure->var_set("mode", 1, true, Value::integer(static_cast<int>(mode)));
        auto *size = Block::create(*closure, self, nullptr, 0, false, Block::BlockType::Proc, nullptr, integer_iteration_size_block);
        Rust::CheckedExit exit;
        auto method = mode == IntegerIteration::Times ? "times"_s : mode == IntegerIteration::Upto ? "upto"_s
                                                                                                   : "downto"_s;
        auto args = mode == IntegerIteration::Times ? Args { method } : Args { method, endpoint };
        auto result = self.send(env, "enum_for"_s, std::move(args), size, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

static Rust::Status integer_iteration_checked(Env *env, Value self, const Args &args, Block *block, IntegerIteration mode, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, mode == IntegerIteration::Times ? 0 : 1);
        return nat_rust_iterate_integer(env, nat_llvm_pack(self), nat_llvm_pack(args.at(0, Value::nil())), mode, block, native_exception, payload);
    },
        native_exception, payload);
}

#define NAT_DEFINE_INTEGER_ITERATION(name, mode)                                                                                                                     \
    Rust::Status IntegerMethods::name##_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return integer_iteration_checked(env, self, args, block, IntegerIteration::mode, native_exception, payload);                                                 \
    }

NAT_DEFINE_INTEGER_ITERATION(times, Times)
NAT_DEFINE_INTEGER_ITERATION(upto, Upto)
NAT_DEFINE_INTEGER_ITERATION(downto, Downto)

#undef NAT_DEFINE_INTEGER_ITERATION

// Keep the ABI tags in sync with integer_methods.rs.
enum class IntegerBits : uint8_t {
    And,
    Or,
    Xor,
    Complement,
    Left,
    Right,
    Length,
    Size,
    All,
    Any,
    None,
    Even,
    Odd,
    Zero,
};

extern "C" Rust::Status nat_rust_integer_bits(Env *, uint64_t, uint64_t, IntegerBits, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_integer_from_words(const uint32_t *words, int count, bool negative, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(Integer(BigInt(words, count, negative)));
    },
        native_exception, payload);
}

[[noreturn]] static void raise_integer_coercion_error(Env *env, Value value) {
    if (value.is_nil() || value.is_true() || value.is_false() || value.is_symbol() || value.is_float())
        env->raise("TypeError", "{} can't be coerced into Integer", value.inspected(env));
    env->raise("TypeError", "{} can't be coerced into Integer", value.klass()->inspect_module());
}

extern "C" Rust::Status nat_rust_integer_coercion_error(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        raise_integer_coercion_error(env, nat_llvm_unpack(value));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_bitwise_delegate(Env *env, uint64_t left, uint64_t right, const char *method, uint64_t original, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto lhs = nat_llvm_unpack(left);
        auto *symbol = SymbolObject::intern(method);
        if (!lhs.respond_to(env, symbol))
            raise_integer_coercion_error(env, nat_llvm_unpack(original));
        return nat_llvm_pack(lhs.send(env, symbol, { nat_llvm_unpack(right) }));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_shift_count(Env *env, uint64_t count, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(nat_llvm_unpack(count).to_int(env)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_shift_too_wide(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("RangeError", "shift width too big");
    },
        native_exception, payload);
}

extern "C" uint32_t nat_rust_integer_magnitude_bits(uint64_t number, bool *negative_power_of_two) noexcept {
    auto *bigint = nat_llvm_unpack(number).integer().bigint_pointer();
    auto width = bigint->bitlength();
    if (negative_power_of_two)
        *negative_power_of_two = bigint->is_negative() && bigint->count_trailing_zeros() == width - 1;
    return static_cast<uint32_t>(width);
}

static Rust::Status integer_bits_checked(Env *env, Value self, const Args &args, size_t argc, IntegerBits operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, argc);
        return nat_rust_integer_bits(env, nat_llvm_pack(self), nat_llvm_pack(argc == 0 ? Value::nil() : args[0]), operation, native_exception, payload);
    },
        native_exception, payload);
}

#define NAT_DEFINE_INTEGER_BITS(name, argc, operation)                                                                                                          \
    Rust::Status IntegerMethods::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return integer_bits_checked(env, self, args, argc, IntegerBits::operation, native_exception, payload);                                                  \
    }

NAT_DEFINE_INTEGER_BITS(bitwise_and, 1, And)
NAT_DEFINE_INTEGER_BITS(bitwise_or, 1, Or)
NAT_DEFINE_INTEGER_BITS(bitwise_xor, 1, Xor)
NAT_DEFINE_INTEGER_BITS(complement, 0, Complement)
NAT_DEFINE_INTEGER_BITS(left_shift, 1, Left)
NAT_DEFINE_INTEGER_BITS(right_shift, 1, Right)
NAT_DEFINE_INTEGER_BITS(bit_length, 0, Length)
NAT_DEFINE_INTEGER_BITS(size, 0, Size)
NAT_DEFINE_INTEGER_BITS(allbits, 1, All)
NAT_DEFINE_INTEGER_BITS(anybits, 1, Any)
NAT_DEFINE_INTEGER_BITS(nobits, 1, None)
NAT_DEFINE_INTEGER_BITS(even, 0, Even)
NAT_DEFINE_INTEGER_BITS(odd, 0, Odd)
NAT_DEFINE_INTEGER_BITS(zero, 0, Zero)

#undef NAT_DEFINE_INTEGER_BITS

Value IntegerMethods::coerce(Env *env, Value self, Value arg) {
    ArrayObject *ary = ArrayObject::create();
    if (arg.is_integer()) {
        ary->push(arg);
        ary->push(self);
    } else if (arg.is_string()) {
        ary->push(self.send(env, "Float"_s, { arg }));
        ary->push(self.send(env, "to_f"_s));
    } else {
        if (!arg.is_nil() && !arg.is_float() && arg.respond_to(env, "to_f"_s)) {
            arg = arg.send(env, "to_f"_s);
        }
        if (!arg.is_float())
            env->raise("TypeError", "can't convert {} into Float", arg.inspected(env));

        ary->push(arg);
        ary->push(self.send(env, "to_f"_s));
    }
    return ary;
}

extern "C" Rust::Status nat_rust_integer_rounding(Env *, uint64_t, int, Rust::DecimalRounding, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status directed_integer_rounding(Env *env, Value self, const Args &args, Rust::DecimalRounding mode, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto precision = rounding_precision(env, args.maybe_at(0));
        return nat_rust_integer_rounding(env, nat_llvm_pack(self), precision, mode, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status IntegerMethods::floor_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return directed_integer_rounding(env, self, args, Rust::DecimalRounding::Floor, native_exception, payload);
}

Rust::Status IntegerMethods::ceil_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return directed_integer_rounding(env, self, args, Rust::DecimalRounding::Ceil, native_exception, payload);
}

Rust::Status IntegerMethods::truncate_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return directed_integer_rounding(env, self, args, Rust::DecimalRounding::Truncate, native_exception, payload);
}

Rust::Status IntegerMethods::round_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1, true);
        auto *half_key = "half"_s;
        args.check_keyword_args(env, {}, { half_key }, Args::KeywordRestType::None);
        if (args.size(false) == 0) {
            *payload = nat_llvm_pack(self);
            return Rust::Status::Ok;
        }
        auto precision = rounding_precision(env, args[0]);
        auto mode = rounding_mode_from_value(env, args.keyword_arg(env, half_key));
        return nat_rust_integer_rounding(env, nat_llvm_pack(self), precision, mode, native_exception, payload);
    },
        native_exception, payload);
}

static Value round_integer(Env *env, Integer self, Optional<Value> argument, Rust::DecimalRounding mode) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto precision = rounding_precision(env, argument);
    auto status = nat_rust_integer_rounding(env, nat_llvm_pack(self), precision, mode, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value IntegerMethods::floor(Env *env, Integer self, Optional<Value> argument) {
    return round_integer(env, self, argument, Rust::DecimalRounding::Floor);
}

Value IntegerMethods::truncate(Env *env, Integer self, Optional<Value> argument) {
    return round_integer(env, self, argument, Rust::DecimalRounding::Truncate);
}

// Keep the ABI tags in sync with integer_methods.rs.
enum class IntegerGcdOperation : uint8_t {
    Gcd,
    Lcm,
    GcdLcm,
};

extern "C" Rust::Status nat_rust_integer_gcd(Env *, uint64_t, uint64_t, IntegerGcdOperation, std::exception_ptr *, uint64_t *) noexcept;

#define NAT_DEFINE_INTEGER_GCD(name, operation)                                                                                                                 \
    Rust::Status IntegerMethods::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                       \
            args.ensure_argc_is(env, 1);                                                                                                                        \
            return nat_rust_integer_gcd(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), IntegerGcdOperation::operation, native_exception, payload);           \
        },                                                                                                                                                      \
            native_exception, payload);                                                                                                                         \
    }

NAT_DEFINE_INTEGER_GCD(gcd, Gcd)
NAT_DEFINE_INTEGER_GCD(lcm, Lcm)
NAT_DEFINE_INTEGER_GCD(gcdlcm, GcdLcm)

#undef NAT_DEFINE_INTEGER_GCD

Value IntegerMethods::gcd(Env *env, Integer self, Value divisor) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_gcd(env, nat_llvm_pack(self), nat_llvm_pack(divisor), IntegerGcdOperation::Gcd, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Keep these tags in sync with integer_methods.rs.
enum class CharacterEncoding : uint8_t {
    Ascii,
    Binary,
    Utf8,
    Other,
};

extern "C" Rust::Status nat_rust_integer_chr(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" EncodingObject *nat_rust_default_internal_encoding() noexcept {
    return EncodingObject::default_internal();
}

extern "C" CharacterEncoding nat_rust_chr_encoding_kind(const EncodingObject *encoding) noexcept {
    switch (encoding->num()) {
    case Encoding::US_ASCII:
        return CharacterEncoding::Ascii;
    case Encoding::ASCII_8BIT:
        return CharacterEncoding::Binary;
    case Encoding::UTF_8:
        return CharacterEncoding::Utf8;
    default:
        return CharacterEncoding::Other;
    }
}

extern "C" bool nat_rust_chr_codepoint_in_range(const EncodingObject *encoding, uint32_t codepoint) noexcept {
    return encoding->in_encoding_codepoint_range(codepoint);
}

extern "C" bool nat_rust_chr_valid_codepoint(const EncodingObject *encoding, uint32_t codepoint) noexcept {
    return encoding->valid_codepoint(codepoint);
}

extern "C" Rust::Status nat_rust_chr_error(Env *env, int64_t codepoint, const EncodingObject *encoding, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        if (!encoding)
            env->raise("RangeError", "{} out of char range", codepoint);
        String hex;
        hex.append_sprintf("0x%X", static_cast<unsigned int>(codepoint));
        env->raise("RangeError", "invalid codepoint {} in {}", hex, encoding->name_string());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_chr_from_bytes(const char *bytes, size_t length, EncodingObject *encoding, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(StringObject::create(String(bytes, length), encoding));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_encode_chr(EncodingObject *encoding, uint32_t codepoint, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(StringObject::create(encoding->encode_codepoint(codepoint), encoding));
    },
        native_exception, payload);
}

Rust::Status IntegerMethods::chr_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        return nat_rust_integer_chr(env, nat_llvm_pack(self), nat_llvm_pack(args.at(0, Value::nil())), args.size() == 1, native_exception, payload);
    },
        native_exception, payload);
}

Value IntegerMethods::chr(Env *env, Integer self, Optional<Value> encoding) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_chr(env, nat_llvm_pack(self), nat_llvm_pack(encoding.value_or(Value::nil())), encoding.has_value(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_integer_sqrt(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_integer_sqrt_domain_error(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto domain_error = fetch_nested_const({ "Math"_s, "DomainError"_s });
        auto message = StringObject::create("Numerical argument is out of domain - \"isqrt\"");
        env->raise_exception(ExceptionObject::create(domain_error.as_class(), message));
    },
        native_exception, payload);
}

Rust::Status IntegerMethods::sqrt_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_integer_sqrt(env, nat_llvm_pack(args[0]), native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_integer_ref(Env *, uint64_t, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status IntegerMethods::ref_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        return nat_rust_integer_ref(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), nat_llvm_pack(args.at(1, Value::nil())), args.size() == 2, native_exception, payload);
    },
        native_exception, payload);
}

nat_int_t IntegerMethods::convert_to_nat_int_t(Env *env, Value arg) {
    auto integer = arg.to_int(env);
    return convert_to_native_type<nat_int_t>(env, integer);
}

int IntegerMethods::convert_to_int(Env *env, Value arg) {
    auto number = arg.to_int(env).to_nat_int_t_or_none();
    if (!number)
        env->raise("RangeError", "bignum too big to convert into 'long'");
    if (*number < INT_MIN || *number > INT_MAX)
        env->raise("RangeError", "integer {} too {} to convert to 'int'", *number, *number < INT_MIN ? "small" : "big");
    return static_cast<int>(*number);
}

gid_t IntegerMethods::convert_to_gid(Env *env, Value arg) {
    if (arg.is_nil()) return (gid_t)(-1); // special case for nil
    auto result = convert_to_nat_int_t(env, arg);
    // this lower limit may look incorrect but experimentally matches MRI behavior
    if (result < std::numeric_limits<int>::min())
        env->raise("RangeError", "integer {} too small to convert to 'unsigned int'", result);
    else if (result > std::numeric_limits<unsigned int>::max())
        env->raise("RangeError", "integer {} too big to convert to 'unsigned int'", result);
    return (gid_t)result;
}

uid_t IntegerMethods::convert_to_uid(Env *env, Value arg) {
    if (arg.is_nil()) return (uid_t)(-1); // special case for nil
    auto result = convert_to_nat_int_t(env, arg);
    // this lower limit may look incorrect but experimentally matches MRI behavior
    if (result < std::numeric_limits<int>::min())
        env->raise("RangeError", "integer {} too small to convert to 'unsigned int'", result);
    else if (result > std::numeric_limits<unsigned int>::max())
        env->raise("RangeError", "integer {} too big to convert to 'unsigned int'", result);
    return (uid_t)result;
}

}
