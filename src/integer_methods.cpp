#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <math.h>

namespace Natalie {

Value IntegerMethods::to_s(Env *env, Integer self, Optional<Value> base_value) {
    if (self == 0)
        return StringObject::create("0");

    nat_int_t base = 10;
    if (base_value) {
        base = convert_to_nat_int_t(env, base_value.value());

        if (base < 2 || base > 36) {
            env->raise("ArgumentError", "invalid radix {}", base);
        }
    }

    if (base == 10)
        return StringObject::create(self.to_string(), Encoding::US_ASCII);

    auto str = StringObject::create("", Encoding::US_ASCII);
    auto num = self;
    bool negative = false;
    if (num < 0) {
        negative = true;
        num *= -1;
    }
    while (num > 0) {
        auto digit = num % base;
        char c;
        if (digit >= 0 && digit <= 9)
            c = digit.to_nat_int_t() + '0';
        else
            c = digit.to_nat_int_t() + 'a' - 10;
        str->prepend_char(env, c);
        num /= base;
    }
    if (negative)
        str->prepend_char(env, '-');
    return str;
}

Value IntegerMethods::to_f(Integer self) {
    return FloatObject::create(self.to_double());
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

Value IntegerMethods::div(Env *env, Integer self, Value arg) {
    if (arg.is_float()) {
        double result = self / arg.as_float()->to_double();
        if (isnan(result))
            return FloatObject::nan();
        return FloatObject::create(result);
    } else if (!arg.is_integer()) {
        auto [lhs, rhs] = Natalie::coerce(env, arg, self);
        if (!lhs.is_integer())
            return lhs.send(env, "/"_s, { rhs });
        arg = rhs;
    }
    arg.assert_integer(env);

    auto other = arg.integer();
    if (other == 0)
        env->raise("ZeroDivisionError", "divided by 0");

    return self / other;
}

Value IntegerMethods::mod(Env *env, Integer self, Value arg) {
    Integer argument;
    if (arg.is_float()) {
        auto f = FloatObject::create(self.to_double());
        return f->mod(env, arg);
    } else if (!arg.is_integer()) {
        auto [lhs, rhs] = Natalie::coerce(env, arg, self);
        if (!lhs.is_integer())
            return lhs.send(env, "%"_s, { rhs });
        arg = rhs;
    }

    arg.assert_integer(env);
    argument = arg.integer();

    if (argument == 0)
        env->raise("ZeroDivisionError", "divided by 0");

    return self % argument;
}

Value IntegerMethods::pow(Env *env, Integer self, Integer arg) {
    if (self == 0 && arg < 0)
        env->raise("ZeroDivisionError", "divided by 0");

    // NATFIXME: If a negative number is passed we want to return a Rational
    if (arg < 0) {
        auto denominator = Natalie::pow(self, -arg);
        return RationalObject::create(Value::integer(1), denominator);
    }

    if (arg == 0)
        return Value::integer(1);
    else if (arg == 1)
        return self;

    if (self == 0)
        return Value::integer(0);
    else if (self == 1)
        return Value::integer(1);
    else if (self == -1)
        return Value::integer(arg % 2 ? 1 : -1);

    // NATFIXME: Ruby has a really weird max bignum value that is calculated by the words needed to store a bignum
    // The calculation that we do is pretty much guessed to be in the direction of ruby. However, we should do more research about this limit...
    size_t length = self.to_string().length();
    constexpr const size_t BIGINT_LIMIT = 8 * 1024 * 1024;
    if (length > BIGINT_LIMIT || length * arg > (nat_int_t)BIGINT_LIMIT)
        env->raise("ArgumentError", "exponent is too large");

    return Natalie::pow(self, arg);
}

Value IntegerMethods::pow(Env *env, Integer self, Value arg) {
    if (arg.is_integer())
        return pow(env, self, arg.integer());

    if ((arg.is_float() || arg.is_rational()) && self < 0) {
        auto comp = ComplexObject::create(self);
        return comp->send(env, "**"_s, { arg });
    }

    if (arg.is_float()) {
        auto f = FloatObject::create(self.to_double());
        return f->pow(env, arg);
    }

    if (!arg.is_integer()) {
        auto [lhs, rhs] = Natalie::coerce(env, arg, self);
        if (!lhs.is_integer())
            return lhs.send(env, "**"_s, { rhs });
        arg = rhs;
    }

    arg.assert_integer(env);

    return pow(env, self, arg.integer());
}

Value IntegerMethods::powmod(Env *env, Integer self, Value exponent, Optional<Value> mod) {
    if (exponent.is_integer() && exponent.integer().is_negative() && mod)
        env->raise("RangeError", "2nd argument not allowed when first argument is negative");

    auto powd = pow(env, self, exponent);

    if (!mod)
        return powd;

    if (!mod->is_integer())
        env->raise("TypeError", "2nd argument not allowed unless all arguments are integers");

    auto modi = mod->integer();
    if (modi.is_zero())
        env->raise("ZeroDivisionError", "cannot divide by zero");

    return powd.integer() % modi;
}

Value IntegerMethods::cmp(Env *env, Integer self, Value arg) {
    auto is_comparable_with = [](Value arg) -> bool {
        return arg.is_integer() || (arg.is_float() && !arg.as_float()->is_nan());
    };

    // Check if we might want to coerce the value
    if (!is_comparable_with(arg)) {
        auto [lhs, rhs] = Natalie::coerce(env, arg, self, Natalie::CoerceInvalidReturnValueMode::Allow);
        if (!is_comparable_with(lhs))
            return lhs.send(env, "<=>"_s, { rhs });
        arg = rhs;
    }

    // Check if comparable
    if (!is_comparable_with(arg))
        return Value::nil();

    if (lt(env, self, arg)) {
        return Value::integer(-1);
    } else if (eq(env, self, arg)) {
        return Value::integer(0);
    } else {
        return Value::integer(1);
    }
}

bool IntegerMethods::eq(Env *env, Integer self, Value other) {
    if (other.is_integer())
        return self == other.integer();

    if (other.is_float()) {
        auto *f = other.as_float();
        return !f->is_nan() && self == f->to_double();
    }

    if (!other.is_integer()) {
        auto [lhs, rhs] = Natalie::coerce(env, other, self);
        if (!lhs.is_integer())
            return lhs.send(env, "=="_s, { rhs }).is_truthy();
        other = rhs;
    }

    if (other.is_integer())
        return self == other.integer();

    return other.send(env, "=="_s, { self }).is_truthy();
}

bool IntegerMethods::lt(Env *env, Integer self, Value other) {
    if (other.is_float()) {
        if (other.as_float()->is_nan())
            return false;
        return self < other.as_float()->to_double();
    }

    if (!other.is_integer()) {
        auto [lhs, rhs] = Natalie::coerce(env, other, self);
        if (!lhs.is_integer())
            return lhs.send(env, "<"_s, { rhs }).is_truthy();
        other = rhs;
    }

    if (other.is_integer())
        return self < other.integer();

    if (other.respond_to(env, "coerce"_s)) {
        auto result = Natalie::coerce(env, other, self);
        return result.first.send(env, "<"_s, { result.second }).is_truthy();
    }

    env->raise("ArgumentError", "comparison of Integer with {} failed", other.inspected(env));
}

bool IntegerMethods::lte(Env *env, Integer self, Value other) {
    if (other.is_float()) {
        if (other.as_float()->is_nan())
            return false;
        return self <= other.as_float()->to_double();
    }

    if (!other.is_integer()) {
        auto [lhs, rhs] = Natalie::coerce(env, other, self);
        if (!lhs.is_integer())
            return lhs.send(env, "<="_s, { rhs }).is_truthy();
        other = rhs;
    }

    if (other.is_integer())
        return self <= other.integer();

    if (other.respond_to(env, "coerce"_s)) {
        auto result = Natalie::coerce(env, other, self);
        return result.first.send(env, "<="_s, { result.second }).is_truthy();
    }

    env->raise("ArgumentError", "comparison of Integer with {} failed", other.inspected(env));
}

bool IntegerMethods::gt(Env *env, Integer self, Value other) {
    if (other.is_float()) {
        if (other.as_float()->is_nan())
            return false;
        return self > other.as_float()->to_double();
    }

    if (!other.is_integer()) {
        auto [lhs, rhs] = Natalie::coerce(env, other, self, Natalie::CoerceInvalidReturnValueMode::Raise);
        if (!lhs.is_integer())
            return lhs.send(env, ">"_s, { rhs }).is_truthy();
        other = rhs;
    }

    if (other.is_integer())
        return self > other.integer();

    if (other.respond_to(env, "coerce"_s)) {
        auto result = Natalie::coerce(env, other, self);
        return result.first.send(env, ">"_s, { result.second }).is_truthy();
    }

    env->raise("ArgumentError", "comparison of Integer with {} failed", other.inspected(env));
}

bool IntegerMethods::gte(Env *env, Integer self, Value other) {
    if (other.is_float()) {
        if (other.as_float()->is_nan())
            return false;
        return self >= other.as_float()->to_double();
    }

    if (!other.is_integer()) {
        auto [lhs, rhs] = Natalie::coerce(env, other, self, Natalie::CoerceInvalidReturnValueMode::Raise);
        if (!lhs.is_integer())
            return lhs.send(env, ">="_s, { rhs }).is_truthy();
        other = rhs;
    }

    if (other.is_integer())
        return self >= other.integer();

    if (other.respond_to(env, "coerce"_s)) {
        auto result = Natalie::coerce(env, other, self);
        return result.first.send(env, ">="_s, { result.second }).is_truthy();
    }

    env->raise("ArgumentError", "comparison of Integer with {} failed", other.inspected(env));
}

// Keep the ABI tags in sync with integer_methods.rs.
enum class IntegerIteration : uint8_t {
    Times,
    Upto,
    Downto,
};

extern "C" Rust::Status nat_rust_iterate_integer(Env *, uint64_t, uint64_t, IntegerIteration, Block *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_integer_iteration_size(Env *, uint64_t, uint64_t, IntegerIteration, std::exception_ptr *, uint64_t *) noexcept;

extern "C" int32_t nat_rust_compare_iteration_integers(uint64_t left, uint64_t right) noexcept {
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
};

extern "C" Rust::Status nat_rust_integer_bits(Env *, uint64_t, uint64_t, IntegerBits, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_integer_bitwise_native(uint64_t left, uint64_t right, IntegerBits operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto lhs = nat_llvm_unpack(left).integer();
        if (operation == IntegerBits::Complement)
            return nat_llvm_pack(~lhs);
        auto rhs = nat_llvm_unpack(right).integer();
        switch (operation) {
        case IntegerBits::And:
            return nat_llvm_pack(lhs & rhs);
        case IntegerBits::Or:
            return nat_llvm_pack(lhs | rhs);
        case IntegerBits::Xor:
            return nat_llvm_pack(lhs ^ rhs);
        default:
            NAT_UNREACHABLE();
        }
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

extern "C" Rust::Status nat_rust_integer_shift_native(uint64_t number, uint64_t shift, bool left, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(number).integer().to_bigint();
        if (left)
            value <<= shift;
        else
            value >>= shift;
        return nat_llvm_pack(Integer(std::move(value)));
    },
        native_exception, payload);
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

Value IntegerMethods::ceil(Env *env, Integer self, Optional<Value> arg) {
    if (!arg)
        return self;

    arg->assert_integer(env);

    auto precision = arg->integer().to_nat_int_t();
    if (precision >= 0)
        return self;

    double f = ::pow(10, precision);
    auto result = ::ceil(self.to_nat_int_t() * f) / f;

    return Value::integer(result);
}

Value IntegerMethods::floor(Env *env, Integer self, Optional<Value> arg) {
    if (!arg)
        return self;

    arg->assert_integer(env);

    auto precision = arg->integer().to_nat_int_t();
    if (precision >= 0)
        return self;

    double f = ::pow(10, precision);
    auto result = ::floor(self.to_nat_int_t() * f) / f;

    return Value::integer(result);
}

Value IntegerMethods::gcd(Env *env, Integer self, Value divisor) {
    divisor.assert_integer(env);
    return Natalie::gcd(self, divisor.integer());
}

Value IntegerMethods::chr(Env *env, Integer self, Optional<Value> encoding_arg) {
    if (self.is_bignum())
        env->raise("RangeError", "bignum out of char range");
    else if (self < 0 || self > (nat_int_t)UINT_MAX)
        env->raise("RangeError", "{} out of char range", self.to_string());

    Value encoding;
    if (encoding_arg) {
        encoding = encoding_arg.value();
        if (!encoding.is_encoding()) {
            encoding.assert_type(env, Object::Type::String, "String");
            encoding = EncodingObject::find(env, encoding);
        }
    } else if (self <= 127) {
        encoding = EncodingObject::get(Encoding::US_ASCII);
    } else if (self < 256) {
        encoding = EncodingObject::get(Encoding::ASCII_8BIT);
    } else if (EncodingObject::default_internal()) {
        encoding = EncodingObject::default_internal();
    } else {
        env->raise("RangeError", "{} out of char range", self.to_string());
    }

    auto encoding_obj = encoding.as_encoding();
    if (!encoding_obj->in_encoding_codepoint_range(self.to_nat_int_t()))
        env->raise("RangeError", "{} out of char range", self.to_string());

    if (!encoding_obj->valid_codepoint(self.to_nat_int_t())) {
        auto hex = String();
        hex.append_sprintf("0x%X", self.to_nat_int_t());

        auto encoding_name = encoding_obj->name()->string();
        env->raise("RangeError", "invalid codepoint {} in {}", hex, encoding_name);
    }

    auto encoded = encoding_obj->encode_codepoint(self.to_nat_int_t());
    return StringObject::create(encoded, encoding_obj);
}

Value IntegerMethods::sqrt(Env *env, Value arg) {
    auto argument = arg.to_int(env);

    if (argument < 0) {
        auto domain_error = fetch_nested_const({ "Math"_s, "DomainError"_s });
        auto message = StringObject::create("Numerical argument is out of domain - \"isqrt\"");
        auto exception = ExceptionObject::create(domain_error.as_class(), message);
        env->raise_exception(exception);
    }

    return Natalie::sqrt(argument);
}

Value IntegerMethods::round(Env *env, Integer self, Optional<Value> ndigits, Optional<Value> half) {
    if (!ndigits)
        return self;

    int digits = convert_to_int(env, ndigits.value());
    RoundingMode rounding_mode = rounding_mode_from_value(env, half);

    if (digits >= 0)
        return self;

    auto result = self;
    auto dividend = Natalie::pow(Integer(10), -digits);

    auto dividend_half = dividend / 2;
    auto remainder = result.modulo_c(dividend);
    auto remainder_abs = Natalie::abs(remainder);

    if (remainder_abs < dividend_half) {
        result -= remainder;
    } else if (remainder_abs > dividend_half) {
        result += dividend - remainder;
    } else {
        switch (rounding_mode) {
        case RoundingMode::Up:
            result += remainder;
            break;
        case RoundingMode::Down:
            result -= remainder;
            break;
        case RoundingMode::Even:
            auto digit = result.modulo_c(dividend * 10).div_c(dividend);
            if (digit % 2 == 0) {
                result -= remainder;
            } else {
                result += remainder;
            }
            break;
        }
    }

    return result;
}

Value IntegerMethods::truncate(Env *env, Integer self, Optional<Value> ndigits) {
    if (!ndigits)
        return self;

    int digits = convert_to_int(env, ndigits.value());

    if (digits >= 0)
        return self;

    auto result = self;
    auto dividend = Natalie::pow(Integer(10), -digits);
    auto remainder = result.modulo_c(dividend);

    return result - remainder;
}

Value IntegerMethods::ref(Env *env, Integer self, Value offset_obj, Optional<Value> size_obj) {
    auto from_offset_and_size = [self, env](Optional<nat_int_t> offset_or_empty, Optional<nat_int_t> size_or_empty = {}) -> Value {
        auto offset = offset_or_empty.value_or(0);

        if (!size_or_empty.has_value() && offset < 0)
            return Value::integer(0);

        auto size = size_or_empty.value_or(1);

        Integer result;
        if (offset < 0)
            result = self << -offset;
        else
            result = self >> offset;

        if (size >= 0)
            result = result & ((1 << size) - 1);

        if (result != 0 && !offset_or_empty.has_value())
            env->raise("ArgumentError", "The beginless range for Integer#[] results in infinity");

        return result;
    };

    if (!size_obj && offset_obj.is_range()) {
        auto range = offset_obj.as_range();

        Optional<nat_int_t> begin;
        if (!range->begin().is_nil()) {
            auto begin_obj = range->begin().to_int(env);
            begin = begin_obj.to_nat_int_t();
        }

        Optional<nat_int_t> end;
        if (!range->end().is_nil()) {
            auto end_obj = range->end().to_int(env);
            end = end_obj.to_nat_int_t();
        }

        Optional<nat_int_t> size;
        if (!end || (begin && end.value() < begin.value()))
            size = -1;
        else if (end)
            size = end.value() - begin.value_or(0) + 1;

        return from_offset_and_size(begin, size);
    } else {
        auto offset_integer = offset_obj.to_int(env);
        if (offset_integer.is_bignum())
            return Value::integer(0);

        auto offset = offset_integer.to_nat_int_t();

        Optional<nat_int_t> size;
        if (size_obj) {
            auto size_integer = size_obj->to_int(env);
            if (size_integer.is_bignum())
                env->raise("RangeError", "shift width too big");

            size = size_integer.to_nat_int_t();
        }

        return from_offset_and_size(offset, size);
    }
}

nat_int_t IntegerMethods::convert_to_nat_int_t(Env *env, Value arg) {
    auto integer = arg.to_int(env);
    return convert_to_native_type<nat_int_t>(env, integer);
}

int IntegerMethods::convert_to_int(Env *env, Value arg) {
    auto result = convert_to_nat_int_t(env, arg);

    if (result < std::numeric_limits<int>::min())
        env->raise("RangeError", "integer {} too small to convert to 'int'");
    else if (result > std::numeric_limits<int>::max())
        env->raise("RangeError", "integer {} too big to convert to 'int'");

    return (int)result;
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
