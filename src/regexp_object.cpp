#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_regexp(void *) noexcept;
extern "C" Rust::Status nat_rust_compile_regexp(void *, Env *, const StringObject *, int, EncodingObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_copy_regexp(void *, Env *, const RegexpObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_drop_regexp(void *) noexcept;
extern "C" regex_t *nat_rust_regexp_compiled(const void *) noexcept;
extern "C" const StringObject *nat_rust_regexp_pattern(const void *) noexcept;
extern "C" int nat_rust_regexp_options(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_regexp(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

RegexpObject::RegexpObject()
    : RegexpObject(GlobalEnv::the()->Regexp()) { }

RegexpObject::RegexpObject(ClassObject *klass)
    : Object { Object::Type::Regexp, klass } {
    nat_rust_init_regexp(m_data);
}

RegexpObject::RegexpObject(Env *env, const RegexpObject &other)
    : RegexpObject() {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_copy_regexp(m_data, env, &other, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

RegexpObject::RegexpObject(Env *env, const StringObject *pattern, int options, EncodingObject *encoding)
    : RegexpObject() {
    initialize_internal(env, pattern, options, encoding);
}

RegexpObject::RegexpObject(Env *env, const String pattern, int options, EncodingObject *encoding)
    : RegexpObject() {
    auto *snapshot = StringObject::create(pattern);
    snapshot->freeze();
    initialize_internal(env, snapshot, options, encoding);
}

RegexpObject::~RegexpObject() {
    nat_rust_drop_regexp(m_data);
}

regex_t *RegexpObject::compiled() const {
    return nat_rust_regexp_compiled(m_data);
}

const StringObject *RegexpObject::pattern() const {
    return nat_rust_regexp_pattern(m_data);
}

int RegexpObject::options() const {
    return nat_rust_regexp_options(m_data);
}

extern "C" Rust::Status nat_rust_regexp_read_options(Env *, const void *, bool, std::exception_ptr *, uint64_t *) noexcept;

static uint64_t read_regexp_options(Env *env, const void *state, bool casefold) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_read_options(env, state, casefold, &native_exception, &payload);
    return Rust::unwrap(status, payload, native_exception);
}

int RegexpObject::options(Env *env) const {
    return static_cast<int>(read_regexp_options(env, m_data, false));
}

bool RegexpObject::casefold(Env *env) const {
    return read_regexp_options(env, m_data, true);
}

extern "C" EncodingObject *nat_rust_regexp_encoding(const void *) noexcept;
extern "C" bool nat_rust_regexp_fixed_encoding(const void *) noexcept;

EncodingObject *RegexpObject::encoding() const {
    return nat_rust_regexp_encoding(m_data);
}

bool RegexpObject::is_fixed_encoding() const {
    return nat_rust_regexp_fixed_encoding(m_data);
}

void RegexpObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_regexp(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

static const auto ruby_encoding_lookup = []() {
    // No constructor with std::initializer_list, use a lambda to make a const value
    auto map = Hashmap<OnigEncoding, Encoding>();

    map.put(ONIG_ENCODING_ASCII, Encoding::US_ASCII);
    map.put(ONIG_ENCODING_ISO_8859_1, Encoding::ISO_8859_1);
    map.put(ONIG_ENCODING_ISO_8859_2, Encoding::ISO_8859_2);
    map.put(ONIG_ENCODING_ISO_8859_3, Encoding::ISO_8859_3);
    map.put(ONIG_ENCODING_ISO_8859_4, Encoding::ISO_8859_4);
    map.put(ONIG_ENCODING_ISO_8859_5, Encoding::ISO_8859_5);
    map.put(ONIG_ENCODING_ISO_8859_6, Encoding::ISO_8859_6);
    map.put(ONIG_ENCODING_ISO_8859_7, Encoding::ISO_8859_7);
    map.put(ONIG_ENCODING_ISO_8859_8, Encoding::ISO_8859_8);
    map.put(ONIG_ENCODING_ISO_8859_9, Encoding::ISO_8859_9);
    map.put(ONIG_ENCODING_ISO_8859_10, Encoding::ISO_8859_10);
    map.put(ONIG_ENCODING_ISO_8859_11, Encoding::ISO_8859_11);
    map.put(ONIG_ENCODING_ISO_8859_13, Encoding::ISO_8859_13);
    map.put(ONIG_ENCODING_ISO_8859_14, Encoding::ISO_8859_14);
    map.put(ONIG_ENCODING_ISO_8859_15, Encoding::ISO_8859_15);
    map.put(ONIG_ENCODING_ISO_8859_16, Encoding::ISO_8859_16);
    map.put(ONIG_ENCODING_UTF_8, Encoding::UTF_8);
    map.put(ONIG_ENCODING_UTF_16BE, Encoding::UTF_16BE);
    map.put(ONIG_ENCODING_UTF_16LE, Encoding::UTF_16LE);
    map.put(ONIG_ENCODING_UTF_32BE, Encoding::UTF_32BE);
    map.put(ONIG_ENCODING_UTF_32LE, Encoding::UTF_32LE);
    map.put(ONIG_ENCODING_EUC_JP, Encoding::EUC_JP);
    // ONIG_ENCODING_EUC_TW has no local encoding
    // ONIG_ENCODING_EUC_KR has no local encoding
    // ONIG_ENCODING_EUC_CN has no local encoding
    map.put(ONIG_ENCODING_SHIFT_JIS, Encoding::SHIFT_JIS);
    // ONIG_ENCODING_WINDOWS_31J has no local encoding
    map.put(ONIG_ENCODING_KOI8_R, Encoding::KOI8_R);
    map.put(ONIG_ENCODING_KOI8_U, Encoding::KOI8_U);
    map.put(ONIG_ENCODING_WINDOWS_1250, Encoding::Windows_1250);
    map.put(ONIG_ENCODING_WINDOWS_1251, Encoding::Windows_1251);
    map.put(ONIG_ENCODING_WINDOWS_1252, Encoding::Windows_1252);
    map.put(ONIG_ENCODING_WINDOWS_1253, Encoding::Windows_1253);
    map.put(ONIG_ENCODING_WINDOWS_1254, Encoding::Windows_1254);
    map.put(ONIG_ENCODING_WINDOWS_1257, Encoding::Windows_1257);
    // ONIG_ENCODING_BIG5 has no local encoding
    // ONIG_ENCODING_GB18030 has no local encoding

    return map;
}();

static const auto onig_encoding_lookup = []() {
    Vector<OnigEncoding> map { EncodingCount, nullptr };
    for (auto [onig_encoding, ruby_encoding] : ruby_encoding_lookup) {
        const auto index = static_cast<size_t>(ruby_encoding) - 1;
        assert(map.at(index) == nullptr);
        map[index] = onig_encoding;
    }
    return map;
}();

EncodingObject *RegexpObject::onig_encoding_to_ruby_encoding(const OnigEncoding encoding) {
    auto result = ruby_encoding_lookup.get(encoding);
    if (result != Encoding::NONE)
        return EncodingObject::get(result);

    // Use US_ASCII as the default
    return EncodingObject::get(Encoding::US_ASCII);
}

OnigEncoding RegexpObject::ruby_encoding_to_onig_encoding(NonNullPtr<const EncodingObject> encoding) {
    auto result = onig_encoding_lookup.at(static_cast<size_t>(encoding->num()) - 1);
    if (result) return result;

    // Use US_ASCII as the default
    return ONIG_ENCODING_ASCII;
}

extern "C" Rust::Status nat_rust_regexp_last_match(Env *, Env *, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

Value RegexpObject::last_match(Env *env, Optional<Value> ref) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_last_match(env, env->caller(), nat_llvm_pack(ref.value_or(Value::nil())), ref.has_value(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_regexp_quote(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value RegexpObject::quote(Env *env, Value string) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_quote(env, nat_llvm_pack(string), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_regexp_conversion(Env *env, uint64_t argument, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(argument);
        auto to_regexp = "to_regexp"_s;
        return nat_llvm_pack(value.respond_to(env, to_regexp) ? value.send(env, to_regexp) : Value::nil());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_conversion_error(Env *env, uint64_t argument, uint64_t converted, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto source = nat_llvm_unpack(argument).klass()->inspect_module();
        auto result = nat_llvm_unpack(converted).klass()->inspect_module();
        env->raise("TypeError", "can't convert {} to Regexp ({}#to_regexp gives {})", source, source, result);
    },
        native_exception, payload);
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
        return nat_llvm_pack(RegexpObject::create(env, string, options));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_union_encoding_error(Env *env, const EncodingObject *left, const EncodingObject *right, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        if (!right)
            env->raise("ArgumentError", "ASCII incompatible encoding: {}", left->name()->string());
        env->raise("ArgumentError", "incompatible encodings: {} and {}", left->name()->string(), right->name()->string());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_try_convert(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_regexp_union(Env *, const Args *, size_t, std::exception_ptr *, uint64_t *) noexcept;

Value RegexpObject::try_convert(Env *env, Value value) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_try_convert(env, nat_llvm_pack(value), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RegexpObject::regexp_union(Env *env, Args &&args) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_union(env, &args, args.size(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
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
        nat_llvm_unpack(regexp).as_regexp()->assert_not_frozen(env);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_initialize_string(Env *env, uint64_t source, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(source).to_str(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_initialize(void *, Env *, uint64_t, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value RegexpObject::initialize(Env *env, Value source, Optional<Value> option) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_initialize(m_data, env, nat_llvm_pack(this), nat_llvm_pack(source), nat_llvm_pack(option.value_or(Value::nil())), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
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
        const auto onig_encoding = encoding ? RegexpObject::ruby_encoding_to_onig_encoding(encoding) : ONIG_ENCODING_ASCII;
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

void RegexpObject::initialize_internal(Env *env, const StringObject *pattern, int options, EncodingObject *encoding) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_compile_regexp(m_data, env, pattern, options, encoding, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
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
    auto [valid, view] = encoding->next_char(string->string(), offset);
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

extern "C" Rust::Status nat_rust_render_regexp(Env *, const void *, EncodingObject *, bool, std::exception_ptr *, uint64_t *) noexcept;

static Value render_regexp(Env *env, const void *state, EncodingObject *encoding, bool inspect) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_render_regexp(env, state, encoding, inspect, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RegexpObject::inspect(Env *env) {
    if (!is_initialized())
        return KernelModule::inspect(env, this);
    return render_regexp(env, m_data, encoding(), true);
}

// Keep these tags in sync with regexp_object.rs.
enum class MatchOperation : uint8_t {
    Match,
    Predicate,
    CaseEqual,
    Index,
    LastLine,
};

extern "C" Rust::Status nat_rust_regexp_match(Env *, Env *, uint64_t, uint64_t, uint64_t, bool, MatchOperation, Block *, std::exception_ptr *, uint64_t *) noexcept;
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

extern "C" const void *nat_rust_regexp_state(const RegexpObject *regexp) noexcept {
    return regexp->m_data;
}

extern "C" Rust::Status nat_rust_regexp_match_result(RegexpObject *regexp, const StringObject *string, OnigRegion *region, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(MatchDataObject::create(region, string, regexp));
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

static Value regexp_match(Env *env, RegexpObject *pattern, Value subject, Optional<Value> start, Block *block, MatchOperation operation) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_regexp_match(env, env->caller(), nat_llvm_pack(pattern), nat_llvm_pack(subject), nat_llvm_pack(start.value_or(Value::nil())), start.has_value(), operation, block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RegexpObject::match(Env *env, Value other, Optional<Value> start, Block *block) {
    return regexp_match(env, this, other, start, block, MatchOperation::Match);
}

bool RegexpObject::eqeqeq(Env *env, Value other) {
    return regexp_match(env, this, other, {}, nullptr, MatchOperation::CaseEqual).is_truthy();
}

Value RegexpObject::eqtilde(Env *env, Value other) {
    return regexp_match(env, this, other, {}, nullptr, MatchOperation::Index);
}

Value RegexpObject::tilde(Env *env) {
    return regexp_match(env, this, Value::nil(), {}, nullptr, MatchOperation::LastLine);
}

Value RegexpObject::match_at_byte_offset(Env *env, StringObject *string, size_t offset, bool reverse) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_regexp_match_at_byte_offset(env, env->caller(), nat_llvm_pack(this), string, offset, reverse, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool RegexpObject::has_match(Env *env, Value other, Optional<Value> start) {
    return regexp_match(env, this, other, start, nullptr, MatchOperation::Predicate).is_truthy();
}

extern "C" EncodingObject *nat_rust_onig_to_ruby_encoding(OnigEncoding encoding) noexcept {
    return RegexpObject::onig_encoding_to_ruby_encoding(encoding);
}

extern "C" Rust::Status nat_rust_regexp_text(const char *bytes, size_t length, EncodingObject *encoding, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(StringObject::create(bytes, length, encoding));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_regexp_captures(Env *, const RegexpObject *, const void *, bool, std::exception_ptr *, uint64_t *) noexcept;

static Value collect_captures(Env *env, const RegexpObject *regexp, const void *state, bool grouped) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_captures(env, regexp, state, grouped, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RegexpObject::named_captures(Env *env) const {
    return collect_captures(env, this, m_data, true);
}

Value RegexpObject::names(Env *env) const {
    return collect_captures(env, this, m_data, false);
}

extern "C" bool nat_rust_regexp_equal(const RegexpObject *, const void *, const RegexpObject *, const void *) noexcept;
extern "C" Rust::Status nat_rust_regexp_equal_checked(Env *, const RegexpObject *, const void *, const RegexpObject *, const void *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_regexp_hash(Env *, const void *, std::exception_ptr *, uint64_t *) noexcept;

bool RegexpObject::operator==(const RegexpObject &other) const {
    return nat_rust_regexp_equal(this, m_data, &other, other.m_data);
}

bool RegexpObject::eq(Env *env, Value other) const {
    if (!other.is_regexp())
        return false;
    const auto *regexp = other.as_regexp();
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_equal_checked(env, this, m_data, regexp, regexp->m_data, &native_exception, &payload);
    return Rust::unwrap(status, payload, native_exception);
}

Value RegexpObject::hash(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_hash(env, m_data, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_regexp_search_region(Env *, const RegexpObject *, const void *, const StringObject *, ssize_t, OnigRegion *, OnigOptionType, bool, std::exception_ptr *, uint64_t *) noexcept;

long RegexpObject::search(Env *env, const StringObject *string, long start, OnigRegion *region, OnigOptionType options, bool reverse) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_search_region(env, this, m_data, string, start, region, options, reverse, &native_exception, &payload);
    return static_cast<long>(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_regexp_source(Env *, const RegexpObject *, const void *, std::exception_ptr *, uint64_t *) noexcept;

Value RegexpObject::source(Env *env) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_source(env, this, m_data, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RegexpObject::to_s(Env *env) const {
    assert_initialized(env);
    return render_regexp(env, m_data, encoding(), false);
}

String RegexpObject::dbg_inspect(int indent) const {
    return String::format("<RegexpObject {h} regex=/{}/>", this, pattern() ? pattern()->string() : String {});
}

}
