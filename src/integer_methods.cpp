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

extern "C" bool nat_rust_bignum_magnitude_bit(uint64_t exponent, uint32_t index) noexcept {
    return nat_llvm_unpack(exponent).integer().bigint_pointer()->get_bit(index);
}

extern "C" Rust::Status nat_rust_raise_integer_error(Env *env, const char *type, const char *message, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise(type, "{}", message);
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

// Keep the ABI tags in sync with integer_methods.rs.
enum class IntegerIteration : uint8_t {
    Times,
    Upto,
    Downto,
};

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

Value IntegerMethods::chr(Env *env, Integer self, Optional<Value> encoding) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_integer_chr(env, nat_llvm_pack(self), nat_llvm_pack(encoding.value_or(Value::nil())), encoding.has_value(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_integer_sqrt_domain_error(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto domain_error = fetch_nested_const({ "Math"_s, "DomainError"_s });
        auto message = StringObject::create("Numerical argument is out of domain - \"isqrt\"");
        env->raise_exception(ExceptionObject::create(domain_error.as_class(), message));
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
