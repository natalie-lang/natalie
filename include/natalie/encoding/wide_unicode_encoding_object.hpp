#pragma once

#include "natalie/encoding_object.hpp"

namespace Natalie {

using namespace TM;

// UTF-16 and UTF-32 with a fixed byte order. Rust decodes the code units.
class WideUnicodeEncodingObject : public EncodingObject {
public:
    WideUnicodeEncodingObject(Encoding encoding, std::initializer_list<const String> aliases, uint8_t unit_size, bool big_endian)
        : EncodingObject { encoding, aliases }
        , m_unit_size { unit_size }
        , m_big_endian { big_endian } { }

    virtual bool valid_codepoint(nat_int_t codepoint) const override {
        return (codepoint >= 0 && codepoint < 0xD800) || (codepoint > 0xDFFF && codepoint <= 0x10FFFF);
    }

    virtual bool in_encoding_codepoint_range(nat_int_t codepoint) const override {
        return codepoint >= 0 && codepoint < 0x10000000000;
    }

    virtual std::pair<bool, StringView> prev_char(const String &string, size_t *index) const override;
    virtual std::pair<bool, StringView> next_char(const String &string, size_t *index) const override;

    virtual nat_int_t to_unicode_codepoint(nat_int_t codepoint) const override { return codepoint; }
    virtual nat_int_t from_unicode_codepoint(nat_int_t codepoint) const override { return codepoint; }

    virtual String encode_codepoint(nat_int_t codepoint) const override;
    virtual nat_int_t decode_codepoint(StringView &str) const override;

    virtual bool is_single_byte_encoding() const override final { return false; }
    virtual bool is_ascii_compatible() const override final { return false; }
    virtual int code_unit_size() const override { return m_unit_size; }
    virtual int expected_byte_count(const String &string, size_t index) const override;
    virtual bool is_char_boundary(const String &string, size_t byte_offset) const override;

private:
    uint8_t m_unit_size;
    bool m_big_endian;
};

}
