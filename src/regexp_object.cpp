#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <memory>

namespace Natalie {

extern "C" void nat_rust_init_regexp(void *) noexcept;
extern "C" Rust::Status nat_rust_compile_regexp(void *, Env *, const StringObject *, int, EncodingObject *, std::exception_ptr *, uint64_t *) noexcept;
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
    other.assert_initialized(env);
    initialize_internal(env, other.pattern(), other.options());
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

EncodingObject *RegexpObject::encoding() const {
    auto *regex = compiled();
    if (!regex)
        return EncodingObject::get(Encoding::ASCII_8BIT);

    auto *encoding = onig_encoding_to_ruby_encoding(onig_get_encoding(regex));
    if (encoding->num() == Encoding::US_ASCII && is_fixed_encoding() && pattern()->encoding()->num() == Encoding::ASCII_8BIT)
        return EncodingObject::get(Encoding::ASCII_8BIT);
    return encoding;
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

Value RegexpObject::last_match(Env *env, Optional<Value> ref) {
    auto match = env->caller()->last_match();
    if (ref && match.is_match_data())
        return match.as_match_data()->ref(env, ref.value());
    return match;
}

extern "C" Rust::Status nat_rust_regexp_quote(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value RegexpObject::quote(Env *env, Value string) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_quote(env, nat_llvm_pack(string), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RegexpObject::try_convert(Env *env, Value value) {
    if (!value.is_regexp() && value.respond_to(env, "to_regexp"_s)) {
        auto result = value.send(env, "to_regexp"_s);
        if (!result.is_regexp()) {
            auto value_class_name = value.klass()->name().value_or("Object");
            env->raise("TypeError", "can't convert {} to Regexp ({}#to_regexp gives {})", value_class_name, value_class_name, result.klass()->name().value_or("Object"));
        }
        return result;
    } else if (!value.is_regexp())
        return Value::nil();
    return value;
}

Value RegexpObject::regexp_union(Env *env, Args &&args) {
    auto patterns = args.size() == 1 && args[0].is_array() ? args[0].as_array() : args.to_array();
    if (patterns->is_empty())
        return RegexpObject::literal(env, "(?!)");
    String out;
    for (auto pattern : *patterns) {
        if (!out.is_empty())
            out.append_char('|');
        if (pattern.respond_to(env, "to_regexp"_s)) {
            pattern = pattern.send(env, "to_regexp"_s);
        } else if (pattern.is_symbol()) {
            pattern = pattern.to_s(env);
        }
        if (pattern.is_regexp()) {
            if (patterns->size() == 1)
                return pattern;
            out.append(pattern.as_regexp()->to_s(env).as_string()->string());
        } else {
            pattern = pattern.to_str(env);
            auto quoted = RegexpObject::quote(env, pattern);
            out.append(quoted.as_string()->string());
        }
    }
    return RegexpObject::create(env, out);
}

Value RegexpObject::initialize(Env *env, Value pattern, Optional<Value> opts_arg) {
    assert_not_frozen(env);

    if (is_initialized())
        env->raise("TypeError", "already initialized regexp");

    if (pattern.is_regexp()) {
        auto other = pattern.as_regexp();
        if (opts_arg && !opts_arg->is_nil())
            env->warn("flags ignored");
        other->assert_initialized(env);
        initialize_internal(env, other->pattern(), other->options());
        return this;
    }

    nat_int_t options = 0;
    if (opts_arg) {
        auto opts = opts_arg.value();
        if (opts.is_integer()) {
            options = opts.integer().to_nat_int_t();
        } else if (opts.is_string()) {
            for (auto c : *opts.as_string()) {
                if (c == "i") {
                    options |= RegexOpts::IgnoreCase;
                } else if (c == "m") {
                    options |= RegexOpts::MultiLine;
                } else if (c == "x") {
                    options |= RegexOpts::Extended;
                } else {
                    env->raise("ArgumentError", "unknown regexp option: {}", opts.as_string()->string());
                }
            }
        } else {
            env->verbose_warn("expected true or false as ignorecase: {}", opts.inspected(env));
            if (opts.is_truthy())
                options = RegexOpts::IgnoreCase;
        }
    }

    initialize_internal(env, pattern.to_str(env), static_cast<int>(options));

    return this;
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

Value RegexpObject::eqtilde(Env *env, Value other) {
    Value result = match(env, other);
    if (result.is_nil()) {
        return result;
    } else {
        MatchDataObject *matchdata = result.as_match_data();
        assert(matchdata->size() > 0);
        return IntegerMethods::from_ssize_t(env, matchdata->beg_char_index(env, 0));
    }
}

extern "C" Rust::Status nat_rust_regexp_match(Env *, Env *, uint64_t, uint64_t, uint64_t, bool, bool, Block *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_regexp_match_at_byte_offset(Env *, Env *, uint64_t, StringObject *, size_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_regexp_check_initialized(Env *env, uint64_t pattern, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(pattern).as_regexp()->assert_initialized(env);
        return Rust::Status::Ok;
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

extern "C" Rust::Status nat_rust_regexp_search(Env *env, uint64_t pattern, StringObject *string, size_t offset, bool reverse, bool capture, bool *failed_search, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto regexp = nat_llvm_unpack(pattern).as_regexp();
        regexp->assert_initialized(env);
        auto free_region = [](OnigRegion *region) { onig_region_free(region, true); };
        std::unique_ptr<OnigRegion, decltype(free_region)> region(capture ? onig_region_new() : nullptr, free_region);
        if (capture && !region)
            throw std::bad_alloc {};
        auto result = regexp->search(env, string, offset, region.get(), ONIG_OPTION_NONE, reverse);
        if (result == ONIG_MISMATCH)
            return nat_llvm_pack(capture ? Value::nil() : Value::False());
        if (result < 0) {
            if (failed_search)
                *failed_search = true;
            OnigUChar message[ONIG_MAX_ERROR_MESSAGE_LEN];
            onig_error_code_to_str(message, result);
            env->raise("RuntimeError", reinterpret_cast<char *>(message));
        }
        if (!capture)
            return nat_llvm_pack(Value::True());
        auto match = MatchDataObject::create(region.get(), string, regexp);
        region.release();
        return nat_llvm_pack(match);
    },
        native_exception, payload);
}

static Value regexp_match(Env *env, RegexpObject *pattern, Value subject, Optional<Value> start, Block *block, bool predicate) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_regexp_match(env, env->caller(), nat_llvm_pack(pattern), nat_llvm_pack(subject), nat_llvm_pack(start.value_or(Value::nil())), start.has_value(), predicate, block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RegexpObject::match(Env *env, Value other, Optional<Value> start, Block *block) {
    return regexp_match(env, this, other, start, block, false);
}

Value RegexpObject::match_at_byte_offset(Env *env, StringObject *string, size_t offset, bool reverse) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_regexp_match_at_byte_offset(env, env->caller(), nat_llvm_pack(this), string, offset, reverse, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool RegexpObject::has_match(Env *env, Value other, Optional<Value> start) {
    return regexp_match(env, this, other, start, nullptr, true).is_truthy();
}

extern "C" EncodingObject *nat_rust_regexp_encoding(const RegexpObject *regexp) noexcept {
    return regexp->encoding();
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

long RegexpObject::search(Env *env, const StringObject *string_obj, long start, OnigRegion *region, OnigOptionType options, bool reverse) {
    auto string = string_obj->string();
    const unsigned char *unsigned_str = (unsigned char *)string.c_str();
    const unsigned char *char_end = unsigned_str + string.size();
    const unsigned char *char_start = unsigned_str + start;
    const unsigned char *char_range = reverse ? unsigned_str : char_end;

    if (!is_fixed_encoding() && string_obj->encoding() != encoding()) {
        RegexpObject temp_regexp;
        temp_regexp.initialize_internal(env, pattern(), this->options() | RegexOpts::FixedEncoding);
        return onig_search(temp_regexp.compiled(), unsigned_str, char_end, char_start, char_range, region, options);
    }

    return onig_search(compiled(), unsigned_str, char_end, char_start, char_range, region, options);
}

Value RegexpObject::source(Env *env) const {
    assert_initialized(env);
    assert(pattern());
    return StringObject::create(*pattern());
}

Value RegexpObject::to_s(Env *env) const {
    assert_initialized(env);
    return render_regexp(env, m_data, encoding(), false);
}

String RegexpObject::dbg_inspect(int indent) const {
    return String::format("<RegexpObject {h} regex=/{}/>", this, pattern() ? pattern()->string() : String {});
}

}
