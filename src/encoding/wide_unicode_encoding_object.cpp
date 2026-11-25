#include "natalie.hpp"

namespace Natalie {

extern "C" bool nat_rust_wide_next_char(const char *, size_t, size_t *, uint8_t, bool, size_t *) noexcept;
extern "C" bool nat_rust_wide_prev_char(const char *, size_t *, uint8_t, bool, size_t *) noexcept;
extern "C" nat_int_t nat_rust_wide_decode(const char *, size_t, uint8_t, bool) noexcept;
extern "C" size_t nat_rust_wide_encode(nat_int_t, uint8_t, bool, char *) noexcept;
extern "C" int nat_rust_wide_expected_byte_count(const char *, size_t, size_t, uint8_t, bool) noexcept;
extern "C" bool nat_rust_wide_is_char_boundary(const char *, size_t, size_t, uint8_t, bool) noexcept;

std::pair<bool, StringView> WideUnicodeEncodingObject::prev_char(const String &string, size_t *index) const {
    size_t length = 0;
    auto valid = nat_rust_wide_prev_char(string.c_str(), index, m_unit_size, m_big_endian, &length);
    if (length == 0)
        return { valid, StringView() };
    return { valid, StringView(&string, *index, length) };
}

std::pair<bool, StringView> WideUnicodeEncodingObject::next_char(const String &string, size_t *index) const {
    auto start = *index;
    size_t length = 0;
    auto valid = nat_rust_wide_next_char(string.c_str(), string.size(), index, m_unit_size, m_big_endian, &length);
    if (length == 0)
        return { valid, StringView() };
    return { valid, StringView(&string, start, length) };
}

String WideUnicodeEncodingObject::encode_codepoint(nat_int_t codepoint) const {
    char bytes[4];
    auto length = nat_rust_wide_encode(codepoint, m_unit_size, m_big_endian, bytes);
    if (length == 0)
        TM_UNREACHABLE();
    return String(static_cast<const char *>(bytes), length);
}

nat_int_t WideUnicodeEncodingObject::decode_codepoint(StringView &str) const {
    if (str.is_empty())
        return -1;
    return nat_rust_wide_decode(str.dangerous_pointer_to_underlying_data(), str.size(), m_unit_size, m_big_endian);
}

int WideUnicodeEncodingObject::expected_byte_count(const String &string, size_t index) const {
    return nat_rust_wide_expected_byte_count(string.c_str(), string.size(), index, m_unit_size, m_big_endian);
}

bool WideUnicodeEncodingObject::is_char_boundary(const String &string, size_t byte_offset) const {
    return nat_rust_wide_is_char_boundary(string.c_str(), string.size(), byte_offset, m_unit_size, m_big_endian);
}

}
