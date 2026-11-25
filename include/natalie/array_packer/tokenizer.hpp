#pragma once

#include "natalie/ctype.hpp"
#include "tm/optional.hpp"
#include "tm/string.hpp"
#include "tm/vector.hpp"

namespace Natalie {

using namespace TM;

namespace ArrayPacker {
    // Escape non-printable bytes in a directive string the way MRI's
    // rb_str_quote_unprintable does, so error messages match what MRI produces.
    inline String quote_unprintable(const String &str) {
        String out;
        for (size_t i = 0; i < str.size(); i++) {
            unsigned char c = str[i];
            switch (c) {
            case '\0':
                out.append("\\0");
                break;
            case '\a':
                out.append("\\a");
                break;
            case '\b':
                out.append("\\b");
                break;
            case '\t':
                out.append("\\t");
                break;
            case '\n':
                out.append("\\n");
                break;
            case '\v':
                out.append("\\v");
                break;
            case '\f':
                out.append("\\f");
                break;
            case '\r':
                out.append("\\r");
                break;
            case '\x1b':
                out.append("\\e");
                break;
            case '\x7f':
                out.append("\\c?");
                break;
            default:
                if (c < 0x20) {
                    auto hex = String::hex(c, String::HexFormat::Uppercase);
                    while (hex.length() < 4)
                        hex.prepend_char('0');
                    out.append("\\u");
                    out.append(hex);
                } else if (c >= 0x80) {
                    auto hex = String::hex(c, String::HexFormat::Uppercase);
                    if (hex.length() < 2)
                        hex.prepend_char('0');
                    out.append("\\x");
                    out.append(hex);
                } else {
                    out.append_char(c);
                }
            }
        }
        return out;
    }

    enum class Endianness : uint8_t {
        Native,
        Little,
        Big,
    };

    struct Token {
        signed char directive { 0 };
        int count { -1 };
        bool star { false };
        bool native_size { false };
        bool unknown { false };
        Endianness endianness { Endianness::Native };
        Optional<String> error {};
    };

    // Keep this layout in sync with PackToken in src/array_packer.rs.
    struct RawToken {
        signed char directive;
        int count;
        bool star;
        bool native_size;
        bool unknown;
        Endianness endianness;
        signed char misplaced_modifier;
    };

    extern "C" bool nat_rust_next_pack_token(const char *, size_t, size_t *, RawToken *) noexcept;

    class Tokenizer {
    public:
        Tokenizer(String directives)
            : m_directives { directives } { }

        Vector<Token> *tokenize() {
            auto tokens = new Vector<Token> {};
            size_t index = 0;
            RawToken raw;
            while (nat_rust_next_pack_token(m_directives.c_str(), m_directives.size(), &index, &raw)) {
                Token token { raw.directive, raw.count, raw.star, raw.native_size, raw.unknown, raw.endianness };
                if (raw.misplaced_modifier)
                    token.error = String::format("'{}' allowed only after types sSiIlLqQjJ", raw.misplaced_modifier);
                tokens->push(token);
                if (token.error)
                    break;
            }
            return tokens;
        }

    private:
        String m_directives;
    };

}

}
