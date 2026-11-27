#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" regex_t *nat_rust_regexp_compiled(const void *) noexcept;
extern "C" const StringObject *nat_rust_regexp_pattern(const void *) noexcept;

extern "C" void *nat_rust_regexp_state(uint64_t) noexcept;
extern "C" Rust::Status nat_rust_construct_regexp(uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_new_regexp(Env *, const StringObject *, int, EncodingObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" EncodingObject *nat_rust_regexp_encoding(const void *) noexcept;

static void *state_of(Value regexp) {
    assert(regexp.is_regexp());
    return nat_rust_regexp_state(nat_llvm_pack(regexp));
}

Value regexp_new(Env *env, const StringObject *pattern, int options, EncodingObject *encoding) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_new_regexp(env, pattern, options, encoding, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value regexp_new(Env *env, const String &pattern, int options, EncodingObject *encoding) {
    auto *snapshot = StringObject::create(pattern);
    snapshot->freeze();
    return regexp_new(env, snapshot, options, encoding);
}

Value regexp_compile(Env *env, ClassObject *klass, Value pattern, Optional<Value> flags) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_construct_regexp(klass ? nat_llvm_pack(klass) : 0, &native_exception, &payload);
    auto regexp = nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
    if (flags)
        regexp.send(env, "initialize"_s, { pattern, flags.value() });
    else
        regexp.send(env, "initialize"_s, { pattern });
    return regexp;
}

regex_t *regexp_compiled(Value regexp) {
    return nat_rust_regexp_compiled(state_of(regexp));
}

const StringObject *regexp_pattern(Value regexp) {
    return nat_rust_regexp_pattern(state_of(regexp));
}

EncodingObject *regexp_encoding(Value regexp) {
    return nat_rust_regexp_encoding(state_of(regexp));
}

void regexp_assert_initialized(Env *env, Value regexp) {
    if (!regexp_compiled(regexp))
        env->raise("TypeError", "uninitialized Regexp");
}

extern "C" OnigEncoding nat_rust_onig_encoding(const EncodingObject *) noexcept;

OnigEncoding ruby_encoding_to_onig_encoding(NonNullPtr<const EncodingObject> encoding) {
    return nat_rust_onig_encoding(encoding.operator->());
}

extern "C" Rust::Status nat_rust_regexp_quote(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value regexp_quote(Env *env, Value string) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_quote(env, nat_llvm_pack(string), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_regexp_union_array(Env *env, uint64_t argument, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(ArrayObject::try_convert(env, nat_llvm_unpack(argument)));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_union_append(uint64_t output, uint64_t part, const EncodingObject *separator, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *string = nat_llvm_unpack(output).as_string();
        if (separator) {
            if (separator->is_ascii_compatible() || separator->is_dummy())
                string->append_char('|');
            else
                string->append(separator->encode_codepoint(separator->from_unicode_codepoint('|')));
        }
        string->append(nat_llvm_unpack(part).as_string()->string());
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_union_compile(Env *env, uint64_t source, EncodingObject *encoding, int options, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *string = nat_llvm_unpack(source).as_string();
        string->set_encoding(encoding);
        string->freeze();
        return nat_llvm_pack(regexp_new(env, string, options));
    },
        native_exception, payload);
}

// Keep these tags in sync with regexp_object.rs.
enum class OptionError : uint8_t {
    Unknown,
    NullByte,
    IntegerRange,
};

extern "C" Rust::Status nat_rust_regexp_option_error(Env *env, uint64_t option, OptionError error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case OptionError::Unknown:
            env->raise("ArgumentError", "unknown regexp option: {}", nat_llvm_unpack(option).as_string()->string());
        case OptionError::NullByte:
            env->raise("ArgumentError", "string contains null byte");
        case OptionError::IntegerRange: {
            auto number = nat_llvm_unpack(option).integer().to_nat_int_t();
            env->raise("RangeError", "integer {} too {} to convert to 'int'", number, number < 0 ? "small" : "big");
        }
        }
        TM_UNREACHABLE();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_option_warning(Env *env, uint64_t option, bool ignored, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (ignored)
            env->warn("flags ignored");
        else if (GlobalEnv::the()->is_verbose())
            env->warn("expected true or false as ignorecase: {}", nat_llvm_unpack(option).inspected(env));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_assert_mutable(Env *env, uint64_t regexp, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(regexp)->assert_not_frozen(env);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

// Keep these tags in sync with regexp_object.rs.
enum class PatternError : uint8_t {
    AlreadyInitialized,
    Uninitialized,
    OutOfMemory,
    UnicodeList,
    UnicodeRange,
    UnicodeEscape,
    HexEscape,
    ShortEscape,
    BinarySource,
    BinaryUnicodeEscape,
};

static const char *pattern_error_message(PatternError error) {
    switch (error) {
    case PatternError::UnicodeList:
        return "invalid Unicode list";
    case PatternError::UnicodeRange:
        return "invalid Unicode range";
    case PatternError::UnicodeEscape:
        return "invalid Unicode escape";
    case PatternError::HexEscape:
        return "invalid hex escape";
    case PatternError::ShortEscape:
        return "too short escape sequence";
    case PatternError::BinarySource:
        return "/.../n has a non escaped non ASCII character in non ASCII-8BIT script";
    case PatternError::BinaryUnicodeEscape:
        return "incompatible character encoding";
    default:
        TM_UNREACHABLE();
    }
}

extern "C" Rust::Status nat_rust_regexp_pattern_error(Env *env, const StringObject *pattern, PatternError error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        if (error == PatternError::AlreadyInitialized)
            env->raise("TypeError", "already initialized regexp");
        if (error == PatternError::Uninitialized)
            env->raise("TypeError", "uninitialized Regexp");
        if (error == PatternError::OutOfMemory)
            throw std::bad_alloc {};
        env->raise("RegexpError", "{}: /{}/", pattern_error_message(error), pattern->string());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_snapshot(const StringObject *pattern, EncodingObject *encoding, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        const bool change_encoding = encoding && encoding != pattern->encoding();
        if (pattern->is_frozen() && !change_encoding)
            return reinterpret_cast<uintptr_t>(pattern);
        auto *snapshot = change_encoding ? StringObject::create(pattern->string(), encoding) : StringObject::create(*pattern);
        snapshot->freeze();
        return reinterpret_cast<uintptr_t>(snapshot);
    },
        native_exception, payload);
}

extern "C" bool nat_rust_regexp_pattern_is_ascii(const StringObject *pattern) noexcept {
    return pattern->is_ascii_only();
}

extern "C" EncodingObject *nat_rust_regexp_ascii_encoding(bool binary) noexcept {
    return EncodingObject::get(binary ? Encoding::ASCII_8BIT : Encoding::US_ASCII);
}

extern "C" Rust::Status nat_rust_onig_compile_regexp(Env *env, const StringObject *pattern, const OnigUChar *start, const OnigUChar *end, int options, EncodingObject *encoding, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        regex_t *regex;
        OnigErrorInfo error;
        const auto onig_encoding = encoding ? ruby_encoding_to_onig_encoding(encoding) : ONIG_ENCODING_ASCII;
        const auto result = onig_new(&regex, start, end, options, onig_encoding, ONIG_SYNTAX_DEFAULT, &error);
        if (result != ONIG_NORMAL) {
            OnigUChar message[ONIG_MAX_ERROR_MESSAGE_LEN];
            onig_error_code_to_str(message, result, &error);
            env->raise("RegexpError", "{}: /{}/", reinterpret_cast<const char *>(message), pattern->string());
        }
        return reinterpret_cast<uintptr_t>(regex);
    },
        native_exception, payload);
}

extern "C" bool nat_rust_regexp_ascii_compatible(const EncodingObject *encoding) noexcept {
    return encoding->is_ascii_compatible();
}

extern "C" bool nat_rust_regexp_quote_uses_ascii_bytes(const EncodingObject *encoding) noexcept {
    // Dummy encodings expose raw bytes without a character conversion.
    return encoding->is_ascii_compatible() || encoding->is_dummy();
}

extern "C" int nat_rust_regexp_quote_character(const StringObject *string, size_t *offset) noexcept {
    const auto encoding = string->encoding();
    auto [valid, view] = encoding->next_char(string->view(), offset);
    if (view.is_empty()) {
        ++*offset;
        return -1;
    }
    if (!valid)
        return -1;
    const auto codepoint = encoding->decode_codepoint(view);
    const auto ascii = nat_rust_regexp_quote_uses_ascii_bytes(encoding) ? codepoint : encoding->to_unicode_codepoint(codepoint);
    return ascii >= 0 && ascii < 128 ? ascii : -1;
}

extern "C" Rust::Status nat_rust_regexp_encode_ascii(const unsigned char *bytes, size_t length, const EncodingObject *encoding, char *out, size_t capacity, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        size_t offset = 0;
        for (size_t i = 0; i < length; ++i) {
            const auto encoded = encoding->encode_codepoint(encoding->from_unicode_codepoint(bytes[i]));
            if (encoded.length() > capacity - offset)
                throw std::bad_alloc {};
            memcpy(out + offset, encoded.c_str(), encoded.length());
            offset += encoded.length();
        }
        return offset;
    },
        native_exception, payload);
}

extern "C" bool nat_rust_regexp_valid_group(const regex_t *regexp, const OnigUChar *start, const OnigUChar *end, int options) noexcept {
    regex_t *inner;
    OnigErrorInfo error;
    const auto status = onig_new(&inner, start, end, options, onig_get_encoding(regexp), ONIG_SYNTAX_DEFAULT, &error);
    if (status != ONIG_NORMAL)
        return false;
    onig_free(inner);
    return true;
}

// Keep these tags in sync with regexp_object.rs.
extern "C" Rust::Status nat_rust_regexp_match_at_byte_offset(Env *, Env *, uint64_t, StringObject *, size_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_regexp_case_input(Env *env, uint64_t subject, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(subject);
        if (value.is_symbol())
            return nat_llvm_pack(value.as_symbol()->to_s(env));
        return nat_llvm_pack(StringObject::try_convert(env, value));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_last_line(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = env->global_get("$_"_s);
        return nat_llvm_pack(value.is_string() ? value : Value::nil());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_match_input(Env *env, uint64_t subject, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(subject);
        return nat_llvm_pack(value.is_symbol() ? value.as_symbol()->to_s(env) : value.to_str2(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_new_match_data(OnigRegion *, StringObject *, Object *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_regexp_match_result(Object *regexp, const StringObject *string, OnigRegion *region, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *subject = const_cast<StringObject *>(string);
        if (!subject->is_frozen()) {
            subject = StringObject::create(string->klass());
            subject->set_str(string->c_str(), string->bytesize());
            subject->set_encoding(string->encoding());
            subject->freeze();
        }
        uint64_t match = 0;
        auto status = nat_rust_new_match_data(region, subject, regexp, native_exception, &match);
        return Rust::unwrap(status, match, *native_exception);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_search_error(Env *env, ssize_t error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        OnigUChar message[ONIG_MAX_ERROR_MESSAGE_LEN];
        onig_error_code_to_str(message, error);
        env->raise("RuntimeError", reinterpret_cast<char *>(message));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_text(const char *bytes, size_t length, EncodingObject *encoding, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(StringObject::create(bytes, length, encoding));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_captures(Env *, const void *, const void *, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" bool nat_rust_regexp_equal(const void *, const void *, const void *, const void *) noexcept;
extern "C" Rust::Status nat_rust_regexp_hash(Env *, const void *, std::exception_ptr *, uint64_t *) noexcept;

Value regexp_names(Env *env, Value regexp) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_regexp_captures(env, regexp.object(), state_of(regexp), false, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool regexp_equal(Value left, Value right) {
    return nat_rust_regexp_equal(left.object(), state_of(left), right.object(), state_of(right));
}

Value regexp_hash(Env *env, Value regexp) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_hash(env, state_of(regexp), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
