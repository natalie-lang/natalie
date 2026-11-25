#pragma once

#include "natalie/ctype.hpp"
#include "tm/string.hpp"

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

}

}
