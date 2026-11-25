#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <memory>

namespace Natalie {

extern "C" void nat_rust_init_regexp(void *) noexcept;
extern "C" void nat_rust_commit_regexp(void *, regex_t *, const StringObject *, int) noexcept;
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

namespace {
    struct named_captures_data {
        Env *env;
        HashObject *named_captures;
    };
};

static StringObject *regexp_stringify(const TM::String &str, const size_t start, const size_t len, StringObject *out) {
    for (size_t i = start; i < len; i++) {
        char c = str[i];
        switch (c) {
        case '/':
            out->append("\\/");
            break;
        case '\\':
            if (str[i + 1] == '/') {
                break;
            }
            out->append("\\");
            if (str[i + 1] == '\\') {
                out->append("\\");
                i++;
            }
            break;
        default:
            out->append_char(c);
        }
    }

    return out;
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

Value RegexpObject::quote(Env *env, Value string) {
    if (string.is_symbol())
        string = string.to_s(env);
    auto str = string.as_string_or_raise(env);

    String out;
    for (size_t i = 0; i < str->length(); i++) {
        const char c = str->c_str()[i];
        switch (c) {
        case '\\':
        case '*':
        case '?':
        case '{':
        case '}':
        case '.':
        case '+':
        case '^':
        case '$':
        case '[':
        case ']':
        case '(':
        case ')':
        case '-':
        case ' ':
            out.append_char('\\');
            out.append_char(c);
            break;
        case '\n':
            out.append("\\n");
            break;
        case '\r':
            out.append("\\r");
            break;
        case '\f':
            out.append("\\f");
            break;
        case '\t':
            out.append("\\t");
            break;
        default:
            out.append_char(c);
        }
    }

    auto encoding = str->is_ascii_only()
        ? EncodingObject::get(Encoding::US_ASCII)
        : str->encoding();
    return StringObject::create(std::move(out), encoding);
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

static String prepare_pattern_for_onigmo(Env *env, const StringObject *pattern, bool *fixed_encoding) {
    String new_pattern;
    auto length = pattern->bytesize();
    size_t index = 0;

    auto next_char = [&length, &index, &pattern]() -> unsigned char {
        if (index >= length)
            return '\0';
        return pattern->string()[index++];
    };

    EncodingObject *utf8 = nullptr;

    while (index < length) {
        auto c = next_char();

        switch (c) {

        case '\\': {
            c = next_char();
            switch (c) {

            case 'p': {
                *fixed_encoding = true;
                new_pattern.append_char('\\');
                new_pattern.append_char('p');
                c = next_char();
                new_pattern.append_char(c);
                if (c == '{') {
                    // This is weird, but we have to close any open \p{ sequence,
                    // or Onigmo won't produce an error about the bad character property.
                    bool closed = false;
                    while ((c = next_char()) != '\0') {
                        new_pattern.append_char(c);
                        if (c == '}') {
                            closed = true;
                            break;
                        }
                    }
                    if (!closed)
                        new_pattern.append_char('}');
                }
                break;
            }

            case 'u': {
                c = next_char();

                if (!utf8)
                    utf8 = EncodingObject::get(Encoding::UTF_8);

                switch (c) {

                // Convert \u{dd} to \udddd
                case '{': {
                    c = next_char();
                    do {
                        long codepoint = 0;
                        while (is_ascii_xdigit(c)) {
                            codepoint *= 16;
                            if (is_ascii_digit(c))
                                codepoint += c - '0';
                            else if (c >= 'a' && c <= 'f')
                                codepoint += c - 'a' + 10;
                            else if (c >= 'A' && c <= 'F')
                                codepoint += c - 'A' + 10;
                            else
                                break;
                            c = next_char();
                        }
                        if ((c == '}' || c == ' ') && codepoint != 0) {
                            if (utf8->in_encoding_codepoint_range(codepoint)) {
                                new_pattern.append(utf8->encode_codepoint(codepoint));
                            } else {
                                env->raise("RegexpError", "invalid Unicode range: /{}/", pattern->string());
                            }
                        } else {
                            env->raise("RegexpError", "invalid Unicode list: /{}/", pattern->string());
                        }
                        while (c == ' ')
                            c = next_char();
                    } while (c != '}');
                    break;
                }

                default:
                    new_pattern.append_char('\\');
                    new_pattern.append_char('u');
                    if (!is_ascii_xdigit(c))
                        env->raise("RegexpError", "invalid Unicode escape: /{}/", pattern->string());
                    new_pattern.append_char(c);
                    for (int i = 1; i < 4; i++) {
                        c = next_char();
                        if (!is_ascii_xdigit(c))
                            env->raise("RegexpError", "invalid Unicode escape: /{}/", pattern->string());
                        new_pattern.append_char(c);
                    }
                }

                *fixed_encoding = true;

                break;
            }

            case 'x': {
                c = next_char();
                if (!is_ascii_xdigit(c))
                    env->raise("RegexpError", "invalid hex escape: /{}/", pattern->string());

                *fixed_encoding = true;
                new_pattern.append_char('\\');
                new_pattern.append_char('x');
                new_pattern.append_char(c);

                break;
            }

            case '\0':
                env->raise("RegexpError", "too short escape sequence: /{}/", pattern->string());
                break;

            default:
                new_pattern.append_char('\\');
                new_pattern.append_char(c);
            }

            break;
        }

        default:
            if (c > 127)
                *fixed_encoding = true;
            new_pattern.append_char(c);
        }
    }

    return new_pattern;
}

void RegexpObject::initialize_internal(Env *env, const StringObject *pattern, int options, EncodingObject *encoding) {
    if (is_initialized())
        env->raise("TypeError", "already initialized regexp");

    if (!pattern->is_frozen()) {
        auto *snapshot = StringObject::create(*pattern);
        snapshot->freeze();
        pattern = snapshot;
    }
    regex_t *regex;
    OnigErrorInfo einfo;

    bool no_encoding = options & RegexOpts::NoEncoding;
    bool fixed_encoding = options & RegexOpts::FixedEncoding;
    auto tweaked_pattern = prepare_pattern_for_onigmo(env, pattern, &fixed_encoding);

    if (fixed_encoding)
        options |= RegexOpts::FixedEncoding;
    const auto ruby_options = options;

    // FixedEncoding and NoEncoding are not options that Onigmo understands.
    options &= ~RegexOpts::FixedEncoding;
    options &= ~RegexOpts::NoEncoding;

    UChar *pat = (UChar *)tweaked_pattern.c_str();
    OnigEncoding enc;
    if (encoding) {
        enc = ruby_encoding_to_onig_encoding(encoding);
    } else if (fixed_encoding && !no_encoding) {
        enc = ruby_encoding_to_onig_encoding(pattern->encoding());
    } else if (!pattern->is_ascii_only()) {
        enc = ruby_encoding_to_onig_encoding(pattern->encoding());
        options |= RegexOpts::FixedEncoding;
    } else {
        enc = ONIG_ENCODING_ASCII;
    }
    int result = onig_new(&regex, pat, pat + tweaked_pattern.length(), options, enc, ONIG_SYNTAX_DEFAULT, &einfo);

    if (result != ONIG_NORMAL) {
        OnigUChar s[ONIG_MAX_ERROR_MESSAGE_LEN];
        onig_error_code_to_str(s, result, &einfo);
        env->raise("RegexpError", "{}: /{}/", reinterpret_cast<const char *>(s), pattern->string());
    }
    nat_rust_commit_regexp(m_data, regex, pattern, ruby_options);
}

Value RegexpObject::inspect(Env *env) {
    if (!is_initialized())
        return KernelModule::inspect(env, this);
    StringObject *out = StringObject::create("/");
    auto str = pattern();
    size_t len = str->length();
    regexp_stringify(str->string(), 0, len, out);
    out->append_char('/');
    if (options() & RegexOpts::MultiLine) out->append_char('m');
    if (options() & RegexOpts::IgnoreCase) out->append_char('i');
    if (options() & RegexOpts::Extended) out->append_char('x');
    if (options() & RegexOpts::NoEncoding) out->append_char('n');
    return out;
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

Value RegexpObject::named_captures(Env *env) const {
    if (!compiled())
        return HashObject::create();

    auto named_captures = HashObject::create();
    named_captures_data data { env, named_captures };
    onig_foreach_name(
        compiled(),
        [](const UChar *name, const UChar *name_end, int groups_size, int *groups, regex_t *regex, void *data) -> int {
            auto env = (static_cast<named_captures_data *>(data))->env;
            auto named_captures = (static_cast<named_captures_data *>(data))->named_captures;
            const size_t length = name_end - name;
            auto key = StringObject::create(reinterpret_cast<const char *>(name), length, onig_encoding_to_ruby_encoding(regex->enc));
            auto values = ArrayObject::create(static_cast<size_t>(groups_size));
            for (size_t i = 0; i < static_cast<size_t>(groups_size); i++)
                values->push(Value::integer(groups[i]));
            named_captures->put(env, key, values);
            return 0;
        },
        &data);
    return named_captures;
}

Value RegexpObject::names() const {
    if (!compiled())
        return ArrayObject::create();

    auto names = ArrayObject::create(static_cast<size_t>(onig_number_of_names(compiled())));
    onig_foreach_name(
        compiled(),
        [](const UChar *name, const UChar *name_end, int, int *, regex_t *regex, void *data) -> int {
            auto names = static_cast<ArrayObject *>(data);
            const size_t length = name_end - name;
            names->push(StringObject::create(reinterpret_cast<const char *>(name), length, onig_encoding_to_ruby_encoding(regex->enc)));
            return 0;
        },
        names);
    return names;
}

bool RegexpObject::operator==(const RegexpObject &other) const {
    // /n encoding option is ignored when doing == in ruby MRI
    int our_options = options() | RegexOpts::NoEncoding;
    int their_options = other.options() | RegexOpts::NoEncoding;

    return pattern()->string() == other.pattern()->string() && our_options == their_options;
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
    StringObject *out = StringObject::create("(");

    auto is_m = options() & RegexOpts::MultiLine;
    auto is_i = options() & RegexOpts::IgnoreCase;
    auto is_x = options() & RegexOpts::Extended;

    auto str = pattern()->string();
    size_t len = str.length();
    size_t start = 0;

    auto maybe_parse_opts = [&]() {
        if (str[start] == '(' && (start + 1) < len && str[start + 1] == '?' && str[len - 1]) {
            /*
            if there is only a single group fully-enclosing the regex, then
            we won't need to wrap it all in another group to specify the options
            */
            bool active = true;
            size_t i;
            bool will_be_m = is_m;
            bool will_be_i = is_i;
            bool will_be_x = is_x;
            for (i = start + 2; i < len && str[i] != ':'; i++) {
                auto c = str[i];
                switch (c) {
                case 'm':
                    will_be_m = active;
                    break;
                case 'i':
                    will_be_i = active;
                    break;
                case 'x':
                    will_be_x = active;
                    break;
                case '-':
                    if (!active) // this means we've already encountered a '-' which is illegal, so we just to append_options;
                        return;
                    active = false;
                    break;
                default:
                    return;
                }
            }
            {
                size_t open_parentheses = 1;
                // check that the first group is the only top-level group
                for (size_t j = i; j < len; ++j) {
                    if (str[j] == ')')
                        open_parentheses--;
                    if (str[j] == '(')
                        open_parentheses++;
                    if (open_parentheses == 0 && j != (len - 1))
                        return;
                }
            }
            is_i = will_be_i;
            is_m = will_be_m;
            is_x = will_be_x;
            len--;
            start = i + 1;
        }
    };

    maybe_parse_opts();

    out->append_char('?');

    if (is_m) out->append_char('m');
    if (is_i) out->append_char('i');
    if (is_x) out->append_char('x');

    if (!(is_m && is_i && is_x)) out->append_char('-');

    if (!is_m) out->append_char('m');
    if (!is_i) out->append_char('i');
    if (!is_x) out->append_char('x');

    out->append_char(':');
    regexp_stringify(str, start, len, out);
    out->append_char(')');

    return out;
}

String RegexpObject::dbg_inspect(int indent) const {
    return String::format("<RegexpObject {h} regex=/{}/>", this, pattern() ? pattern()->string() : String {});
}

}
