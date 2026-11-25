#include "natalie.hpp"

namespace Natalie {

extern "C" bool nat_rust_single_byte_valid_codepoint(size_t, nat_int_t) noexcept;
extern "C" bool nat_rust_single_byte_next_char(size_t, const char *, size_t, size_t *, size_t *) noexcept;
extern "C" bool nat_rust_single_byte_prev_char(size_t, const char *, size_t *, size_t *) noexcept;
extern "C" nat_int_t nat_rust_single_byte_decode(size_t, const char *, size_t) noexcept;
extern "C" bool nat_rust_single_byte_valid_string(size_t, const char *, size_t) noexcept;

bool SingleByteEncodingObject::valid_codepoint(nat_int_t codepoint) const {
    return nat_rust_single_byte_valid_codepoint(static_cast<size_t>(num()), codepoint);
}

bool SingleByteEncodingObject::check_string_valid_in_encoding(const String &string) const {
    return nat_rust_single_byte_valid_string(static_cast<size_t>(num()), string.c_str(), string.size());
}

std::pair<bool, StringView> SingleByteEncodingObject::prev_char(const String &string, size_t *index) const {
    size_t length = 0;
    auto valid = nat_rust_single_byte_prev_char(static_cast<size_t>(num()), string.c_str(), index, &length);
    if (length == 0)
        return { valid, StringView() };
    return { valid, StringView(&string, *index, length) };
}

std::pair<bool, StringView> SingleByteEncodingObject::next_char(const String &string, size_t *index) const {
    auto start = *index;
    size_t length = 0;
    auto valid = nat_rust_single_byte_next_char(static_cast<size_t>(num()), string.c_str(), string.size(), index, &length);
    if (length == 0)
        return { valid, StringView() };
    return { valid, StringView(&string, start, length) };
}

extern "C" nat_int_t nat_rust_single_byte_to_unicode(size_t, nat_int_t) noexcept;
extern "C" nat_int_t nat_rust_single_byte_from_unicode(size_t, nat_int_t) noexcept;

static_assert(static_cast<size_t>(Encoding::ASCII_8BIT) == 1 && static_cast<size_t>(Encoding::US_ASCII) == 2 && static_cast<size_t>(Encoding::IBM037) == 10 && static_cast<size_t>(Encoding::ISO_8859_1) == 27 && static_cast<size_t>(Encoding::Windows_1258) == 52);

// Keep these markers in sync with src/encoding/single_byte.rs.
static nat_int_t checked_mapping(nat_int_t result) {
    if (result == -2)
        NAT_NOT_YET_IMPLEMENTED("Conversion above Unicode Basic Latin (0x00..0x7F) not implemented");
    if (result == -3)
        NAT_NOT_YET_IMPLEMENTED("Conversion of EBCDIC not implemented");
    return result;
}

nat_int_t SingleByteEncodingObject::to_unicode_codepoint(nat_int_t codepoint) const {
    return checked_mapping(nat_rust_single_byte_to_unicode(static_cast<size_t>(num()), codepoint));
}

nat_int_t SingleByteEncodingObject::from_unicode_codepoint(nat_int_t codepoint) const {
    return checked_mapping(nat_rust_single_byte_from_unicode(static_cast<size_t>(num()), codepoint));
}

String SingleByteEncodingObject::encode_codepoint(nat_int_t codepoint) const {
    return String((char)codepoint);
}

nat_int_t SingleByteEncodingObject::decode_codepoint(StringView &str) const {
    if (str.is_empty())
        return -1;
    return nat_rust_single_byte_decode(static_cast<size_t>(num()), str.dangerous_pointer_to_underlying_data(), str.size());
}

}
