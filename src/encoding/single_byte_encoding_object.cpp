#include "natalie.hpp"

namespace Natalie {

std::pair<bool, StringView> SingleByteEncodingObject::prev_char(const String &string, size_t *index) const {
    if (*index == 0)
        return { true, StringView() };
    (*index)--;
    return { true, StringView(&string, *index, 1) };
}

std::pair<bool, StringView> SingleByteEncodingObject::next_char(const String &string, size_t *index) const {
    if (*index >= string.size())
        return { true, StringView() };
    size_t i = *index;
    (*index)++;
    return { true, StringView(&string, i, 1) };
}

extern "C" nat_int_t nat_rust_single_byte_to_unicode(size_t, nat_int_t) noexcept;
extern "C" nat_int_t nat_rust_single_byte_from_unicode(size_t, nat_int_t) noexcept;

static_assert(static_cast<size_t>(Encoding::IBM037) == 10 && static_cast<size_t>(Encoding::ISO_8859_1) == 27 && static_cast<size_t>(Encoding::Windows_1258) == 52);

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
    switch (str.size()) {
    case 1:
        return (unsigned char)str[0];
    default:
        return -1;
    }
}

}
