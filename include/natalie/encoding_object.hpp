#pragma once

#include <assert.h>
#include <initializer_list>

#include "natalie/array_object.hpp"
#include "natalie/class_object.hpp"
#include "natalie/encodings.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "tm/string_view.hpp"

namespace Natalie {

enum CaseMapType : uint8_t {
    CaseMapFull = 0,
    CaseMapAscii = 1,
    CaseMapTurkicAzeri = 2,
    CaseMapLithuanian = 4,
    CaseMapFold = 8,
};

using namespace TM;

class EncodingObject : public Object {
    friend struct ObjectLayout;

public:
    EncodingObject();

    EncodingObject(ClassObject *klass)
        : Object { Object::Type::Encoding, klass } { }

    EncodingObject(Encoding);
    void add_name(const char *name) { m_names.push(String(name)); }

    // Try to get rid of this
    Encoding num() const { return m_num; }

    const StringObject *name() const;
    const String &name_string() const { return m_names[0]; }

    ArrayObject *names(Env *) const;

    // Rust decodes characters and maps codepoints by encoding number.
    bool in_encoding_codepoint_range(nat_int_t codepoint) const;
    bool is_ascii_compatible() const;
    bool is_dummy() const;
    bool valid_codepoint(nat_int_t codepoint) const;

    std::tuple<bool, int, nat_int_t> next_codepoint(const String &, size_t *) const;
    std::pair<bool, StringView> prev_char(const String &, size_t *) const;
    std::pair<bool, StringView> next_char(const String &, size_t *) const;

    bool is_valid_codepoint_boundary(const String &string, size_t index) const {
        return next_char(string, &index).first;
    }

    bool check_string_valid_in_encoding(const String &string) const;
    StringView next_grapheme_cluster(const String &str, size_t *index) const;

    String encode_codepoint(nat_int_t codepoint) const;
    nat_int_t decode_codepoint(StringView &str) const;

    nat_int_t to_unicode_codepoint(nat_int_t codepoint) const;
    nat_int_t from_unicode_codepoint(nat_int_t codepoint) const;

    bool is_single_byte_encoding() const;
    bool is_char_boundary(const String &string, size_t byte_offset) const;

    // Returns the expected number of bytes for a character starting at the given position.
    // Used by Encoding::Converter to detect read-again bytes and incomplete input.
    int expected_byte_count(const String &string, size_t index) const;

    // Returns the size of one code unit in bytes (1 for byte-oriented, 2 for UTF-16, 4 for UTF-32).
    int code_unit_size() const;

    bool is_compatible_with(EncodingObject *) const;

    [[noreturn]] void raise_encoding_invalid_byte_sequence_error(Env *, const String &, size_t) const;
    [[noreturn]] void raise_compatibility_error(Env *, const EncodingObject *) const;

    static EncodingObject *compatible(EncodingObject *, bool ascii1, EncodingObject *, bool ascii2);
    static EncodingObject *compatible(const StringObject *, const StringObject *);
    static Value find(Env *, Value);
    static ArrayObject *list(Env *env);
    static const TM::Vector<EncodingObject *> &encodings() { return EncodingObject::s_encoding_list; }
    static EncodingObject *default_external() { return s_default_external; }
    static EncodingObject *default_internal() { return s_default_internal; }
    static EncodingObject *locale() { return s_locale; }
    static EncodingObject *filesystem() { return s_filesystem; }
    static void set_default(uint8_t kind, EncodingObject *encoding) {
        switch (kind) {
        case 0:
            s_default_external = encoding;
            break;
        case 1:
            s_default_internal = encoding;
            break;
        case 2:
            s_locale = encoding;
            break;
        default:
            s_filesystem = encoding;
            break;
        }
    }
    static EncodingObject *get(Encoding encoding) { return s_encoding_list.at(static_cast<size_t>(encoding) - 1); }

    static EncodingObject *find_encoding_by_name(Env *env, String name);
    static EncodingObject *find_encoding(Env *env, Value encoding);

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<EncodingObject {h} name={}>", this, m_names[0]);
    }

private:
    Vector<String> m_names {};
    Encoding m_num;

    static inline TM::Vector<EncodingObject *> s_encoding_list { EncodingCount, nullptr };
    static inline EncodingObject *s_default_internal = nullptr;
    // external, locale and filesystem are set by a static initializer function
    static inline EncodingObject *s_default_external = nullptr;
    static inline EncodingObject *s_locale = nullptr;
    static inline EncodingObject *s_filesystem = nullptr;
};

}
