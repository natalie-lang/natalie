#include "natalie.hpp"

namespace Natalie {

static_assert(static_cast<size_t>(Encoding::SHIFT_JIS) == 8 && static_cast<size_t>(Encoding::EUC_JP) == 9 && static_cast<size_t>(Encoding::BIG5) == 57);

extern "C" bool nat_rust_multibyte_valid_codepoint(size_t, nat_int_t) noexcept;
extern "C" bool nat_rust_multibyte_in_range(size_t, nat_int_t) noexcept;
extern "C" bool nat_rust_multibyte_next_char(size_t, const char *, size_t, size_t *, size_t *) noexcept;
extern "C" bool nat_rust_multibyte_prev_char(size_t, const char *, size_t *, size_t *) noexcept;
extern "C" nat_int_t nat_rust_multibyte_to_unicode(size_t, nat_int_t) noexcept;
extern "C" nat_int_t nat_rust_multibyte_from_unicode(size_t, nat_int_t) noexcept;
extern "C" size_t nat_rust_multibyte_encode(size_t, nat_int_t, char *) noexcept;
extern "C" nat_int_t nat_rust_multibyte_decode(size_t, const char *, size_t) noexcept;
extern "C" int nat_rust_multibyte_expected_byte_count(size_t, const char *, size_t) noexcept;

bool MultiByteEncodingObject::valid_codepoint(nat_int_t codepoint) const {
    return nat_rust_multibyte_valid_codepoint(static_cast<size_t>(num()), codepoint);
}

bool MultiByteEncodingObject::in_encoding_codepoint_range(nat_int_t codepoint) const {
    return nat_rust_multibyte_in_range(static_cast<size_t>(num()), codepoint);
}

std::pair<bool, StringView> MultiByteEncodingObject::prev_char(const String &string, size_t *index) const {
    size_t length = 0;
    auto valid = nat_rust_multibyte_prev_char(static_cast<size_t>(num()), string.c_str(), index, &length);
    if (length == 0)
        return { valid, StringView() };
    return { valid, StringView(&string, *index, length) };
}

std::pair<bool, StringView> MultiByteEncodingObject::next_char(const String &string, size_t *index) const {
    auto start = *index;
    size_t length = 0;
    auto valid = nat_rust_multibyte_next_char(static_cast<size_t>(num()), string.c_str(), string.size(), index, &length);
    if (length == 0)
        return { valid, StringView() };
    return { valid, StringView(&string, start, length) };
}

nat_int_t MultiByteEncodingObject::to_unicode_codepoint(nat_int_t codepoint) const {
    return nat_rust_multibyte_to_unicode(static_cast<size_t>(num()), codepoint);
}

nat_int_t MultiByteEncodingObject::from_unicode_codepoint(nat_int_t codepoint) const {
    return nat_rust_multibyte_from_unicode(static_cast<size_t>(num()), codepoint);
}

String MultiByteEncodingObject::encode_codepoint(nat_int_t codepoint) const {
    char bytes[3];
    auto length = nat_rust_multibyte_encode(static_cast<size_t>(num()), codepoint, bytes);
    return String(static_cast<const char *>(bytes), length);
}

nat_int_t MultiByteEncodingObject::decode_codepoint(StringView &str) const {
    if (str.is_empty())
        return -1;
    return nat_rust_multibyte_decode(static_cast<size_t>(num()), str.dangerous_pointer_to_underlying_data(), str.size());
}

int MultiByteEncodingObject::expected_byte_count(const String &string, size_t index) const {
    return nat_rust_multibyte_expected_byte_count(static_cast<size_t>(num()), string.c_str(), index);
}

}
