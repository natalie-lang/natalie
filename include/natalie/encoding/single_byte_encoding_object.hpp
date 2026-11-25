#pragma once

#include "natalie/encoding_object.hpp"

namespace Natalie {

using namespace TM;

class SingleByteEncodingObject : public EncodingObject {
public:
    SingleByteEncodingObject(Encoding encoding, std::initializer_list<const String> aliases, bool ascii_compatible = true, bool dummy = false)
        : EncodingObject { encoding, aliases }
        , m_ascii_compatible { ascii_compatible }
        , m_dummy { dummy } { }
    virtual bool valid_codepoint(nat_int_t codepoint) const override;
    virtual bool in_encoding_codepoint_range(nat_int_t codepoint) const override { return valid_codepoint(codepoint); }
    virtual bool check_string_valid_in_encoding(const String &string) const override;

    virtual std::pair<bool, StringView> prev_char(const String &string, size_t *index) const override;
    virtual std::pair<bool, StringView> next_char(const String &string, size_t *index) const override;

    virtual nat_int_t to_unicode_codepoint(nat_int_t codepoint) const override;
    virtual nat_int_t from_unicode_codepoint(nat_int_t codepoint) const override;

    virtual String encode_codepoint(nat_int_t codepoint) const override;
    virtual nat_int_t decode_codepoint(StringView &str) const override;

    virtual bool is_ascii_compatible() const override { return m_ascii_compatible; };
    virtual bool is_dummy() const override { return m_dummy; }
    virtual bool is_single_byte_encoding() const override final { return true; }
    virtual bool is_char_boundary(const String &, size_t) const override { return true; }

private:
    bool m_ascii_compatible;
    bool m_dummy;
};

}
