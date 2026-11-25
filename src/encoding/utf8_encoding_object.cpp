#include "natalie/encoding/utf8_encoding_object.hpp"
#include "natalie.hpp"

namespace Natalie {

extern "C" bool nat_rust_utf8_next_codepoint(const char *, size_t, size_t *, int *, nat_int_t *) noexcept;
extern "C" bool nat_rust_utf8_next_char(const char *, size_t, size_t *, size_t *) noexcept;
extern "C" bool nat_rust_utf8_prev_char(const char *, size_t *, size_t *) noexcept;
extern "C" size_t nat_rust_utf8_next_grapheme_cluster(const char *, size_t, size_t *) noexcept;
extern "C" nat_int_t nat_rust_utf8_decode(const char *, size_t) noexcept;

std::tuple<bool, int, nat_int_t> Utf8EncodingObject::next_codepoint(const String &string, size_t *index) const {
    int length = 0;
    nat_int_t codepoint = 0;
    auto valid = nat_rust_utf8_next_codepoint(string.c_str(), string.size(), index, &length, &codepoint);
    return { valid, length, codepoint };
}

std::pair<bool, StringView> Utf8EncodingObject::prev_char(const String &string, size_t *index) const {
    size_t length = 0;
    auto valid = nat_rust_utf8_prev_char(string.c_str(), index, &length);
    if (length == 0)
        return { valid, StringView() };
    return { valid, StringView(&string, *index, length) };
}

std::pair<bool, StringView> Utf8EncodingObject::next_char(const String &string, size_t *index) const {
    auto start = *index;
    size_t length = 0;
    auto valid = nat_rust_utf8_next_char(string.c_str(), string.size(), index, &length);
    return { valid, StringView(&string, start, length) };
}

StringView Utf8EncodingObject::next_grapheme_cluster(const String &string, size_t *index) const {
    auto start = *index;
    auto length = nat_rust_utf8_next_grapheme_cluster(string.c_str(), string.size(), index);
    return StringView { &string, start, length };
}

nat_int_t Utf8EncodingObject::to_unicode_codepoint(nat_int_t codepoint) const {
    return codepoint;
}

nat_int_t Utf8EncodingObject::from_unicode_codepoint(nat_int_t codepoint) const {
    return codepoint;
}

// public domain
// https://gist.github.com/Miouyouyou/864130e8734afe3f806512b14022226f
extern "C" size_t nat_rust_write_utf8_codepoint(uint32_t, char *) noexcept;

String Utf8EncodingObject::encode_codepoint(nat_int_t codepoint) const {
    if (codepoint < 0)
        return String(static_cast<char>(codepoint));
    if (codepoint >= 0x200000)
        return String("\xFF\xFD", 2);
    char bytes[4];
    auto length = nat_rust_write_utf8_codepoint(static_cast<uint32_t>(codepoint), bytes);
    return String(static_cast<const char *>(bytes), length);
}

nat_int_t Utf8EncodingObject::decode_codepoint(StringView &str) const {
    if (str.is_empty())
        return -1;
    return nat_rust_utf8_decode(str.dangerous_pointer_to_underlying_data(), str.size());
}

}
