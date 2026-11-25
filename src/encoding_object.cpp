#include "natalie/encoding_object.hpp"
#include "natalie.hpp"
#include <langinfo.h>
#include <locale.h>

namespace Natalie {

EncodingObject::EncodingObject()
    : Object { Object::Type::Encoding, GlobalEnv::the()->Object()->const_fetch("Encoding"_s).as_class() } { }

// Returns the encoding of an object, or nullptr if it doesn't have one
static EncodingObject *encoding_of(Env *env, Value obj) {
    if (obj.is_string())
        return obj.as_string()->encoding();
    if (obj.is_encoding())
        return obj.as_encoding();
    if (obj.is_symbol())
        return obj.as_symbol()->encoding(env);
    if (obj.is_regexp())
        return obj.as_regexp()->encoding();
    return nullptr;
}

static bool is_ascii_only(Env *env, Value obj) {
    if (obj.is_string())
        return obj.as_string()->is_ascii_only();
    if (obj.is_symbol()) {
        auto enc = obj.as_symbol()->encoding(env);
        return enc->num() == Encoding::US_ASCII;
    }
    return false;
}

EncodingObject *EncodingObject::compatible(EncodingObject *enc1, bool ascii1, EncodingObject *enc2, bool ascii2) {
    if (enc1 == enc2)
        return enc1;

    if (!enc1->is_ascii_compatible() || !enc2->is_ascii_compatible())
        return nullptr;

    if (ascii1)
        return ascii2 ? enc1 : enc2;
    if (ascii2)
        return enc1;

    return nullptr;
}

EncodingObject *EncodingObject::compatible(const StringObject *s1, const StringObject *s2) {
    if (s1->encoding() == s2->encoding())
        return s1->encoding();

    if (s2->is_empty())
        return s1->encoding();

    if (s1->is_empty()) {
        auto enc1 = s1->encoding();
        return (enc1->is_ascii_compatible() && s2->is_ascii_only()) ? enc1 : s2->encoding();
    }

    return compatible(s1->encoding(), s1->is_ascii_only(), s2->encoding(), s2->is_ascii_only());
}

Value EncodingObject::compatible(Env *env, Value obj1, Value obj2) {
    auto enc1 = encoding_of(env, obj1);
    auto enc2 = encoding_of(env, obj2);

    if (!enc1 || !enc2)
        return Value::nil();

    if (enc1 == enc2)
        return enc1;

    const bool isstr1 = obj1.is_string();
    const bool isstr2 = obj2.is_string();

    if (isstr1 && isstr2) {
        auto enc = compatible(obj1.as_string(), obj2.as_string());
        return enc ? Value(enc) : Value::nil();
    }

    if (isstr2 && obj2.as_string()->is_empty())
        return enc1;

    if (!enc1->is_ascii_compatible() || !enc2->is_ascii_compatible())
        return Value::nil();

    if (!isstr2 && enc2->num() == Encoding::US_ASCII)
        return enc1;
    if (!isstr1 && enc1->num() == Encoding::US_ASCII)
        return enc2;

    if (!isstr1 && !isstr2) {
        if (is_ascii_only(env, obj1) && !is_ascii_only(env, obj2)) return enc2;
        if (!is_ascii_only(env, obj1) && is_ascii_only(env, obj2)) return enc1;
        return Value::nil();
    }

    // A 7-bit string takes the position-2 encoding.
    auto str_obj = isstr1 ? obj1.as_string() : obj2.as_string();
    if (str_obj->is_ascii_only())
        return enc2;

    return Value::nil();
}

HashObject *EncodingObject::aliases(Env *env) {
    auto aliases = HashObject::create();
    for (auto encoding : *list(env)) {
        auto enc = encoding.as_encoding();
        const auto names = enc->names(env);

        if (names->size() < 2)
            continue;

        auto original = (*names)[0]->duplicate(env);
        for (size_t i = 1; i < names->size(); ++i)
            aliases->put(env, (*names)[i]->duplicate(env), original);
    }
    return aliases;
}

EncodingObject *EncodingObject::set_default_external(Env *env, Value arg) {
    if (arg.is_encoding()) {
        s_default_external = arg.as_encoding();
    } else if (arg.is_nil()) {
        env->raise("ArgumentError", "default external cannot be nil");
    } else {
        auto name = arg.to_str(env);
        s_default_external = find(env, name).as_encoding();
    }
    s_filesystem = s_default_external;
    return default_external();
}
EncodingObject *EncodingObject::set_default_internal(Env *env, Value arg) {
    if (arg.is_encoding()) {
        s_default_internal = arg.as_encoding();
    } else if (arg.is_nil()) {
        s_default_internal = nullptr;
    } else {
        auto name = arg.to_str(env);
        s_default_internal = find(env, name).as_encoding();
    }

    return default_internal();
}

// Typically returns an EncodingObject, but can return nil.
Value EncodingObject::find(Env *env, Value name) {
    if (name.is_encoding())
        return name;
    auto string = name.to_str(env)->string().lowercase();
    if (string == "internal") {
        auto intenc = EncodingObject::default_internal();
        if (!intenc) return Value::nil();
        return intenc;
    } else if (string == "external") {
        return EncodingObject::default_external();
    } else if (string == "locale") {
        return EncodingObject::locale();
    } else if (string == "filesystem") {
        return EncodingObject::filesystem();
    }
    for (auto value : *list(env)) {
        auto encoding = value.as_encoding();
        for (const auto &encodingName : encoding->m_names) {
            if (encodingName.casecmp(string) == 0)
                return encoding;
        }
    }
    env->raise("ArgumentError", "unknown encoding name - {}", name.to_s(env)->string());
}

// Lookup an EncodingObject by its string-name, or return null.
EncodingObject *EncodingObject::find_encoding_by_name(Env *env, String name) {
    auto lcase_name = name.lowercase();
    ArrayObject *list = EncodingObject::list(env);
    for (size_t i = 0; i < list->size(); i++) {
        EncodingObject *encoding = (*list)[i].as_encoding();
        ArrayObject *names = encoding->names(env);
        for (size_t n = 0; n < names->size(); n++) {
            StringObject *name_obj = (*names)[n].as_string();
            auto name = name_obj->string().lowercase();
            if (name == lcase_name) {
                return encoding;
            }
        }
    }
    return nullptr;
}

// If an EncodingObject then return it, if a StringObject,
// return the encoding matching the string.  Sets a default if the lookup fails.
EncodingObject *EncodingObject::find_encoding(Env *env, Value encoding) {
    Value enc_or_nil = EncodingObject::find(env, encoding);
    if (enc_or_nil.is_encoding())
        return enc_or_nil.as_encoding();

    auto enc = EncodingObject::find_encoding_by_name(env, String("BINARY"));
    if (!enc)
        env->raise("ArgumentError", "unknown encoding name - {}", encoding.to_s(env)->string());

    return enc;
}

ArrayObject *EncodingObject::list(Env *) {
    auto ary = ArrayObject::create(EncodingCount);
    for (auto encoding : s_encoding_list)
        ary->push(encoding);
    // dbg("size {} enccnt {}", ary->size(), EncodingCount);
    assert(ary->size() == EncodingCount);
    return ary;
}

ArrayObject *EncodingObject::name_list(Env *env) {
    size_t size = 0;
    for (const auto &encoding : s_encoding_list)
        size += encoding->m_names.size();
    auto ary = ArrayObject::create(size);
    for (const auto encoding : s_encoding_list)
        ary->concat(*encoding->names(env));
    return ary;
}

EncodingObject::EncodingObject(Encoding num, std::initializer_list<const String> names)
    : EncodingObject {} {
    const auto index = static_cast<size_t>(num) - 1;
    assert(s_encoding_list.at(index) == nullptr);
    m_num = num;
    for (const auto &name : names)
        m_names.push(name);
    s_encoding_list[index] = this;
}

Value EncodingObject::name(Env *env) {
    return StringObject::create(m_names[0]);
}

const StringObject *EncodingObject::name() const {
    return StringObject::create(m_names[0]);
}

ArrayObject *EncodingObject::names(Env *env) const {
    auto array = ArrayObject::create(m_names.size());
    for (const auto &name : m_names)
        array->push(StringObject::create(name));
    if (this == s_locale) array->push(StringObject::create("locale"));
    if (this == s_default_external) array->push(StringObject::create("external"));
    if (this == s_filesystem) array->push(StringObject::create("filesystem"));
    if (this == s_default_internal) array->push(StringObject::create("internal"));
    return array;
}

void EncodingObject::raise_encoding_invalid_byte_sequence_error(Env *env, const String &string, size_t index) const {
    StringObject *message = StringObject::format("invalid byte sequence at index {} in string of size {} (string not long enough)", index, string.size());
    ClassObject *InvalidByteSequenceError = fetch_nested_const({ "Encoding"_s, "InvalidByteSequenceError"_s }).as_class();
    env->raise(InvalidByteSequenceError, message);
}

void EncodingObject::raise_compatibility_error(Env *env, const EncodingObject *other_encoding) const {
    auto exception_class = fetch_nested_const({ "Encoding"_s, "CompatibilityError"_s }).as_class();
    env->raise(exception_class, "incompatible character encodings: {} and {}", name()->string(), other_encoding->name()->string());
}

Value EncodingObject::inspect(Env *env) const {
    if (is_dummy())
        return StringObject::format("#<Encoding:{} (dummy)>", name());
    if (m_num == Encoding::ASCII_8BIT)
        return StringObject::format("#<Encoding:BINARY ({})>", name());
    return StringObject::format("#<Encoding:{}>", name());
}

// Keep these tags in sync with src/encoding.rs.
enum class EncodingProperty : uint8_t {
    AsciiCompatible,
    Dummy,
    SingleByte,
    CodeUnitSize,
};

enum class CodepointOperation : uint8_t {
    Valid,
    InRange,
    ToUnicode,
    FromUnicode,
};

extern "C" size_t nat_rust_encoding_property(size_t, EncodingProperty) noexcept;
extern "C" nat_int_t nat_rust_encoding_codepoint(size_t, CodepointOperation, nat_int_t) noexcept;
extern "C" bool nat_rust_encoding_next_char(size_t, const char *, size_t, size_t *, size_t *) noexcept;
extern "C" bool nat_rust_encoding_prev_char(size_t, const char *, size_t *, size_t *) noexcept;
extern "C" bool nat_rust_encoding_next_codepoint(size_t, const char *, size_t, size_t *, int *, nat_int_t *) noexcept;
extern "C" size_t nat_rust_encoding_next_grapheme_cluster(size_t, const char *, size_t, size_t *) noexcept;
extern "C" nat_int_t nat_rust_encoding_decode(size_t, const char *, size_t) noexcept;
extern "C" size_t nat_rust_encoding_encode(size_t, nat_int_t, char *) noexcept;
extern "C" bool nat_rust_encoding_is_char_boundary(size_t, const char *, size_t, size_t) noexcept;
extern "C" bool nat_rust_encoding_valid_string(size_t, const char *, size_t) noexcept;
extern "C" int nat_rust_encoding_expected_byte_count(size_t, const char *, size_t, size_t) noexcept;

static_assert(static_cast<size_t>(Encoding::UTF_8) == 3 && static_cast<size_t>(Encoding::UTF_16BE) == 7 && static_cast<size_t>(Encoding::UTF_32) == 54 && static_cast<size_t>(Encoding::BIG5) == 57);

extern "C" size_t nat_rust_encoding_number(const EncodingObject *encoding) noexcept {
    return static_cast<size_t>(encoding->num());
}

bool EncodingObject::is_ascii_compatible() const {
    return nat_rust_encoding_property(static_cast<size_t>(m_num), EncodingProperty::AsciiCompatible);
}

bool EncodingObject::is_dummy() const {
    return nat_rust_encoding_property(static_cast<size_t>(m_num), EncodingProperty::Dummy);
}

bool EncodingObject::is_single_byte_encoding() const {
    return nat_rust_encoding_property(static_cast<size_t>(m_num), EncodingProperty::SingleByte);
}

int EncodingObject::code_unit_size() const {
    return static_cast<int>(nat_rust_encoding_property(static_cast<size_t>(m_num), EncodingProperty::CodeUnitSize));
}

bool EncodingObject::valid_codepoint(nat_int_t codepoint) const {
    return nat_rust_encoding_codepoint(static_cast<size_t>(m_num), CodepointOperation::Valid, codepoint);
}

bool EncodingObject::in_encoding_codepoint_range(nat_int_t codepoint) const {
    return nat_rust_encoding_codepoint(static_cast<size_t>(m_num), CodepointOperation::InRange, codepoint);
}

// Keep these markers in sync with src/encoding/single_byte.rs.
static nat_int_t checked_mapping(nat_int_t result) {
    if (result == -2)
        NAT_NOT_YET_IMPLEMENTED("Conversion above Unicode Basic Latin (0x00..0x7F) not implemented");
    if (result == -3)
        NAT_NOT_YET_IMPLEMENTED("Conversion of EBCDIC not implemented");
    return result;
}

nat_int_t EncodingObject::to_unicode_codepoint(nat_int_t codepoint) const {
    return checked_mapping(nat_rust_encoding_codepoint(static_cast<size_t>(m_num), CodepointOperation::ToUnicode, codepoint));
}

nat_int_t EncodingObject::from_unicode_codepoint(nat_int_t codepoint) const {
    return checked_mapping(nat_rust_encoding_codepoint(static_cast<size_t>(m_num), CodepointOperation::FromUnicode, codepoint));
}

std::tuple<bool, int, nat_int_t> EncodingObject::next_codepoint(const String &string, size_t *index) const {
    int length = 0;
    nat_int_t codepoint = 0;
    auto valid = nat_rust_encoding_next_codepoint(static_cast<size_t>(m_num), string.c_str(), string.size(), index, &length, &codepoint);
    return { valid, length, codepoint };
}

std::pair<bool, StringView> EncodingObject::prev_char(const String &string, size_t *index) const {
    size_t length = 0;
    auto valid = nat_rust_encoding_prev_char(static_cast<size_t>(m_num), string.c_str(), index, &length);
    if (length == 0)
        return { valid, StringView() };
    return { valid, StringView(&string, *index, length) };
}

std::pair<bool, StringView> EncodingObject::next_char(const String &string, size_t *index) const {
    auto start = *index;
    size_t length = 0;
    auto valid = nat_rust_encoding_next_char(static_cast<size_t>(m_num), string.c_str(), string.size(), index, &length);
    if (length == 0)
        return { valid, StringView() };
    return { valid, StringView(&string, start, length) };
}

StringView EncodingObject::next_grapheme_cluster(const String &string, size_t *index) const {
    auto start = *index;
    auto length = nat_rust_encoding_next_grapheme_cluster(static_cast<size_t>(m_num), string.c_str(), string.size(), index);
    if (length == 0)
        return StringView();
    return StringView { &string, start, length };
}

bool EncodingObject::check_string_valid_in_encoding(const String &string) const {
    return nat_rust_encoding_valid_string(static_cast<size_t>(m_num), string.c_str(), string.size());
}

String EncodingObject::encode_codepoint(nat_int_t codepoint) const {
    char bytes[4];
    auto length = nat_rust_encoding_encode(static_cast<size_t>(m_num), codepoint, bytes);
    if (length == 0)
        TM_UNREACHABLE();
    return String(static_cast<const char *>(bytes), length);
}

nat_int_t EncodingObject::decode_codepoint(StringView &str) const {
    if (str.is_empty())
        return -1;
    return nat_rust_encoding_decode(static_cast<size_t>(m_num), str.dangerous_pointer_to_underlying_data(), str.size());
}

bool EncodingObject::is_char_boundary(const String &string, size_t byte_offset) const {
    return nat_rust_encoding_is_char_boundary(static_cast<size_t>(m_num), string.c_str(), string.size(), byte_offset);
}

int EncodingObject::expected_byte_count(const String &string, size_t index) const {
    return nat_rust_encoding_expected_byte_count(static_cast<size_t>(m_num), string.c_str(), string.size(), index);
}

Value EncodingObject::locale_charmap() {
    auto codeset = ::nl_langinfo(CODESET);
    assert(codeset);
    return StringObject::create(codeset, Encoding::US_ASCII);
}

void EncodingObject::initialize_defaults(Env *env) {
    ::setlocale(LC_CTYPE, "");
    auto codestr = EncodingObject::locale_charmap();
    s_locale = EncodingObject::find(env, codestr).as_encoding();
    // NATFIXME: find a way to get -E option (which forces external encoding)
    // to factor into this default external encoding
    s_default_external = s_locale;
    s_filesystem = s_default_external;
}

bool EncodingObject::is_compatible_with(EncodingObject *other_encoding) const {
    if (other_encoding == this) return true;

    return is_ascii_compatible() && other_encoding->is_ascii_compatible();
}

}
