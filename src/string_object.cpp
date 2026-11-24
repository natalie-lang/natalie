#include "natalie/string_object.hpp"
#include "ctype.h"
#include "natalie.hpp"
#include "natalie/crypt.h"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/number_parser.hpp"
#include "natalie/rust_runtime.hpp"
#include "natalie/string_unpacker.hpp"
#include "string.h"

#include <unistd.h>

namespace Natalie {

constexpr bool is_strippable_whitespace(char c) {
    return c == '\0'
        || c == '\t'
        || c == '\n'
        || c == '\v'
        || c == '\f'
        || c == '\r'
        || c == ' ';
};

static auto character_class_handler(Env *env, Args &&args) {
    args.ensure_argc_at_least(env, 1);

    auto basic_characters = Hashmap<String>();
    auto negated_characters = Hashmap<String>();

    // For each argument
    for (size_t i = 0; i < args.size(); ++i) {
        auto arg = args[i];

        // Try convert to string
        auto selectors = arg.to_str(env);
        auto new_selectors = Hashmap<String>();
        StringView last_character = {};
        bool negated = false;

        // Split into selectors
        size_t index = 0;
        auto result = selectors->next_char_result(&index);
        if (result.second == "^") {
            if (index != selectors->bytesize())
                negated = true;
            else
                new_selectors.set("^");
            result = selectors->next_char_result(&index);
        }
        while (!result.second.is_empty()) {
            if (!result.first)
                env->raise_invalid_byte_sequence_error(selectors->encoding());

            auto value = result.second;
            if (value == "-" && last_character != StringView() && last_character != "\\") {
                result = selectors->next_char_result(&index);
                if (result.second.is_empty()) {
                    new_selectors.set(value);
                    break;
                }

                auto next_value = result.second;
                if (!result.first)
                    env->raise("ArgumentError", "invalid range \"{}-{}\" in string transliteration", last_character, next_value);

                if (last_character.cmp(next_value) == 1)
                    env->raise("ArgumentError", "invalid range \"{}-{}\" in string transliteration", last_character, next_value);

                auto range = RangeObject::create(env, StringObject::create(last_character), StringObject::create(next_value), false);
                auto all_chars = range->to_a(env).as_array();
                for (auto character : *all_chars) {
                    auto character_string = character.as_string()->string();
                    new_selectors.set(character_string);
                }
                last_character = StringView();
            } else {
                last_character = value;
                new_selectors.set(value);
            }
            result = selectors->next_char_result(&index);
        }

        // intersect with current selectors
        if (negated) {
            for (auto pair : new_selectors) {
                negated_characters.set(pair.first);
            }
        } else {
            auto new_basic_characters = Hashmap<String>();
            for (auto pair : new_selectors) {
                if (basic_characters.is_empty() || basic_characters.get(pair.first) != nullptr) {
                    new_basic_characters.set(pair.first);
                }
            }
            basic_characters = new_basic_characters;
        }
    }

    return [basic_characters, negated_characters](const StringView character) -> bool {
        if (basic_characters.is_empty() && negated_characters.is_empty())
            return false;
        return ((negated_characters.is_empty() || negated_characters.get(character) == nullptr)
            && (basic_characters.is_empty() || basic_characters.get(character) != nullptr));
    };
}

std::pair<bool, StringView> StringObject::prev_char_result(size_t *index) const {
    return m_encoding->prev_char(m_string, index);
}

StringView StringObject::prev_char(size_t *index) const {
    return prev_char_result(index).second;
}

StringView StringObject::prev_char(Env *env, size_t *index) const {
    auto pair = prev_char_result(index);
    if (!pair.first)
        m_encoding->raise_encoding_invalid_byte_sequence_error(env, m_string, *index);
    return pair.second;
}

std::pair<bool, StringView> StringObject::peek_char_result(size_t index) const {
    return m_encoding->next_char(m_string, &index);
}

std::pair<bool, StringView> StringObject::next_char_result(size_t *index) const {
    return m_encoding->next_char(m_string, index);
}

StringView StringObject::peek_char(size_t index) const {
    return next_char_result(&index).second;
}

StringView StringObject::next_char(size_t *index) const {
    return next_char_result(index).second;
}

StringView StringObject::next_char(Env *env, size_t *index) const {
    auto pair = next_char_result(index);
    if (!pair.first)
        m_encoding->raise_encoding_invalid_byte_sequence_error(env, m_string, *index);
    return pair.second;
}

using Rust::StringIteration;

extern "C" Rust::Status nat_rust_iterate_string(Env *, StringObject *, Block *, StringIteration, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" size_t nat_rust_string_length(StringObject *string) noexcept {
    return string->length();
}

extern "C" int nat_rust_string_byte_at(StringObject *string, size_t offset) noexcept {
    return offset < string->length() ? static_cast<unsigned char>(string->c_str()[offset]) : -1;
}

extern "C" Rust::Status nat_rust_next_string_element(Env *env, StringObject *string, StringIteration mode, size_t *offset, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&]() -> uint64_t {
        auto encoding = string->encoding();
        switch (mode) {
        case StringIteration::Character:
        case StringIteration::EachCodepoint: {
            auto character = string->next_char(offset);
            if (character.is_empty())
                return NIL_VALUE;
            *offset = character.offset() + character.length();
            if (mode == StringIteration::Character)
                return nat_llvm_pack(StringObject::create(character, encoding));
            auto value = StringObject { character, encoding };
            value.assert_valid_encoding(env);
            return nat_llvm_pack(value.ord(env));
        }
        case StringIteration::Codepoint: {
            auto [valid, length, codepoint] = encoding->next_codepoint(string->string(), offset);
            if (!valid)
                env->raise_invalid_byte_sequence_error(encoding);
            return length == 0 ? NIL_VALUE : nat_llvm_pack(Value::integer(codepoint));
        }
        case StringIteration::Grapheme: {
            auto view = encoding->next_grapheme_cluster(string->string(), offset);
            return view.is_empty() ? NIL_VALUE : nat_llvm_pack(StringObject::create(view, encoding));
        }
        case StringIteration::Byte:
            abort();
        }
        abort();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_string_iteration_enumerator(Env *env, StringObject *string, StringIteration mode, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        SymbolObject *name;
        switch (mode) {
        case StringIteration::Byte:
            name = "each_byte"_s;
            break;
        case StringIteration::Character:
            name = "each_char"_s;
            break;
        case StringIteration::EachCodepoint:
            name = "each_codepoint"_s;
            break;
        case StringIteration::Grapheme:
            name = "each_grapheme_cluster"_s;
            break;
        case StringIteration::Codepoint:
        default:
            abort();
        }
        auto size = mode == StringIteration::Byte ? StringObject::bytesize_fn : StringObject::size_fn;
        auto size_block = Block::create(*env, string, size, 0);
        return nat_llvm_pack(string->send(env, "enum_for"_s, { name }, size_block));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_validate_string_iteration(Env *env, StringObject *string, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        string->assert_valid_encoding(env);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_collect_string_element(uint64_t array, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(array).as_array()->push(nat_llvm_unpack(value));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

static Value iterate_string(Env *env, StringObject *string, Block *block, StringIteration mode, bool collect) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_iterate_string(env, string, block, mode, collect, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value StringObject::each_char(Env *env, Block *block) {
    return iterate_string(env, this, block, StringIteration::Character, false);
}

Value StringObject::chars(Env *env, Block *block) {
    return iterate_string(env, this, block, StringIteration::Character, true);
}

Value StringObject::each_codepoint(Env *env, Block *block) {
    return iterate_string(env, this, block, StringIteration::EachCodepoint, false);
}

Value StringObject::codepoints(Env *env, Block *block) {
    return iterate_string(env, this, block, StringIteration::Codepoint, true);
}

Value StringObject::each_grapheme_cluster(Env *env, Block *block) {
    return iterate_string(env, this, block, StringIteration::Grapheme, false);
}

Value StringObject::grapheme_clusters(Env *env, Block *block) {
    return iterate_string(env, this, block, StringIteration::Grapheme, true);
}

static StringObject *resolve_padstr(Env *env, Optional<Value> pad_arg) {
    auto padstr = pad_arg ? pad_arg->to_str(env) : StringObject::create(" ");
    if (padstr->string().is_empty())
        env->raise("ArgumentError", "zero width padding");
    return padstr;
}

static void append_padstr(TM::String &buffer, Env *env, StringObject *padstr, size_t n, EncodingObject *encoding) {
    if (n == 0) return;
    const TM::String &f = padstr->string();
    if (f.size() == 1) {
        buffer.append_char(f[0], n);
        return;
    }
    const size_t pad_chars = padstr->char_count(env);
    size_t chars = 0;
    while (chars + pad_chars <= n) {
        buffer.append(f);
        chars += pad_chars;
    }
    if (chars < n) {
        size_t byte_len = 0;
        size_t counted = 0;
        while (counted < n - chars) {
            auto [valid, view] = encoding->next_char(f, &byte_len);
            if (view.is_empty()) break;
            counted++;
        }
        buffer.append(f.c_str(), byte_len);
    }
}

Value StringObject::center(Env *env, Value length_obj, Optional<Value> pad_arg) {
    nat_int_t length_i = length_obj.to_int(env).to_nat_int_t();
    size_t length = length_i < 0 ? 0 : length_i;

    auto padstr = resolve_padstr(env, pad_arg);
    auto compatible_encoding = EncodingObject::compatible(this, padstr);
    if (!compatible_encoding)
        m_encoding->raise_compatibility_error(env, padstr->encoding());

    size_t my_chars = char_count(env);
    if (length <= my_chars)
        return StringObject::create(m_string, compatible_encoding);

    size_t total_padding = length - my_chars;
    size_t left_padding = total_padding / 2;
    size_t right_padding = total_padding - left_padding;

    TM::String buffer;
    append_padstr(buffer, env, padstr, left_padding, compatible_encoding);
    buffer.append(m_string);
    append_padstr(buffer, env, padstr, right_padding, compatible_encoding);
    return StringObject::create(std::move(buffer), compatible_encoding);
}

Value StringObject::chomp(Env *env, Optional<Value> record_separator) const {
    auto new_str = StringObject::create(m_string, m_encoding);
    new_str->chomp_in_place(env, record_separator);
    return new_str;
}

Value StringObject::chomp_in_place(Env *env, Optional<Value> record_separator) {
    assert_not_frozen(env);

    // When passed nil, return nil
    if (record_separator && record_separator->is_nil())
        return Value::nil();

    // When passed a non nil object, call to_str();
    if (record_separator && !record_separator->is_string())
        record_separator = Value(record_separator->to_str(env));

    if (is_empty()) { // if this is an empty string, return nil
        return Value::nil();
    }

    size_t end_idx = m_string.length();
    String global_record_separator = env->global_get("$/"_s).as_string()->string();
    // When using default record separator, also remove trailing \r
    if (!record_separator && global_record_separator == "\n") {
        size_t char_pos = end_idx;
        auto removed_char = prev_char(&char_pos);
        auto last_codept = m_encoding->decode_codepoint(removed_char);
        if (last_codept == 0x0D) { // CR
            end_idx = char_pos;
        } else if (last_codept == 0x0A) { // LF
            end_idx = char_pos;
            if (char_pos > 0) {
                removed_char = prev_char(&char_pos);
                last_codept = m_encoding->decode_codepoint(removed_char);
                if (last_codept == 0x0D) // CR
                    end_idx = char_pos;
            }
        }

        if (end_idx == m_string.length()) {
            return Value::nil();
        } else {
            m_string.truncate(end_idx);
            return this;
        }

        // When called with custom global record separator and no args
        // don't remove \r unless specified by record separator
    } else if (!record_separator) { // FIXME: this seems unused?????????????????????????????????????????????????????????????????????
        size_t end_idx = length();
        size_t last_idx = end_idx - 1;
        size_t sep_idx = global_record_separator.length() - 1;

        while (m_string.at(last_idx) == global_record_separator.at(sep_idx)) {
            if (sep_idx == 0) {
                end_idx = last_idx;
                break;
            }

            if (last_idx == 0) {
                break;
            }

            --last_idx;
            --sep_idx;
        }

        if (end_idx == m_string.length()) {
            return Value::nil();
        } else {
            m_string.truncate(end_idx);
            return this;
        }
    }

    record_separator->assert_type(env, Object::Type::String, "String");

    const String rs = record_separator->as_string()->m_string;
    size_t rs_len = rs.length();

    // when passed empty string remove trailing \n and \r\n but not \r
    if (rs_len == 0) {
        while (end_idx > 0 && m_string.at(end_idx - 1) == '\n') {
            if (end_idx > 1 && m_string.at(end_idx - 2) == '\r') {
                --end_idx;
            }
            --end_idx;
        }

        if (end_idx == m_string.length()) {
            return Value::nil();
        } else {
            m_string.truncate(end_idx);
            return this;
        }
    }

    size_t last_idx = end_idx - 1;
    size_t rs_idx = rs_len - 1;

    // remove only final \r when called with (non empty) string on
    // a string terminating in \r
    if (m_string.at(last_idx) == '\r') {
        m_string.truncate(end_idx - 1);
        return this;
    }

    // called with (non empty) string
    while (m_string.at(last_idx) == rs.at(rs_idx)) {
        if (rs_idx == 0) {
            if (last_idx != 0 && m_string.at(last_idx - 1) == '\r') {
                --last_idx;
            }

            end_idx = last_idx;
            break;
        }

        if (last_idx == 0) {
            break;
        }

        --last_idx;
        --rs_idx;
    }

    if (end_idx == m_string.length()) {
        return Value::nil();
    } else {
        m_string.truncate(end_idx);
        return this;
    }
}

Value StringObject::chr(Env *env) {
    if (this->is_empty()) {
        return StringObject::create("", m_encoding);
    }
    size_t index = 0;
    auto c = next_char(&index);
    return StringObject::create(c, m_encoding);
}

SymbolObject *StringObject::to_symbol(Env *env) const {
    return SymbolObject::intern(m_string, m_encoding.ptr());
}

Value StringObject::to_sym(Env *env) const {
    return to_symbol(env);
}

Value StringObject::tr(Env *env, Value from_value, Value to_value) const {
    auto copy = StringObject::create(m_string, m_encoding);
    copy->tr_in_place(env, from_value, to_value);
    return copy;
}

Value StringObject::tr_s(Env *env, Value from_value, Value to_value) const {
    auto copy = StringObject::create(m_string, m_encoding);
    copy->tr_s_in_place(env, from_value, to_value);
    return copy;
}

Value StringObject::tr_s_in_place(Env *env, Value from_value, Value to_value) {
    return tr_in_place(env, from_value, to_value, true);
}

Value StringObject::tr_in_place(Env *env, Value from_value, Value to_value, bool squeeze) {
    assert_not_frozen(env);

    auto from_chars = from_value.to_str(env)->chars(env).as_array_or_raise(env);
    auto to_chars = to_value.to_str(env)->chars(env).as_array_or_raise(env);

    // nothing to do
    if (from_chars->is_empty())
        return Value::nil();

    bool inverted_match = false;
    if (from_chars->size() > 1 && *(from_chars->first().as_string()) == "^") {
        inverted_match = true;
        from_chars->shift();
    }

    // convert ranges ('a-g') into literal characters
    auto expand_ranges = [&](ArrayObject *ary) {
        if (ary->is_empty()) return;

        // (have to iterate backwards so we can insert chars)
        for (ssize_t i = ary->size() - 1; i >= 0; i--) {
            if (i - 2 < 0)
                break;

            auto c1 = ary->at(i - 2).as_string();
            auto sep = ary->at(i - 1).as_string();
            auto c2 = ary->at(i).as_string();

            if (*sep == "-" && *c1 != "-" && *c2 != "-") {
                if (c1->string().cmp(c2->string()) == 1)
                    env->raise("ArgumentError", "invalid range \"{}-{}\" in string transliteration", c1->string(), c2->string());

                auto range = RangeObject::create(env, c1, c2, false);
                auto all_chars = range->to_a(env);
                ary->refeq(env, Value::integer(i - 2), Value::integer(3), all_chars);
            }
        }
    };
    expand_ranges(from_chars);
    expand_ranges(to_chars);

    if (!to_chars->is_empty()) {
        // pad out to_chars to match from_chars size
        while (to_chars->size() < from_chars->size())
            to_chars->push(to_chars->last());
    }

    String result;
    StringView last_translated;
    bool changes_made = false;
    auto last_char_index = to_chars->size() >= 1 ? to_chars->size() - 1 : 0;

    size_t index = 0;
    while (index < bytesize()) {
        auto [valid, ch] = m_encoding->next_char(m_string, &index);
        if (ch.is_empty()) break;

        ssize_t match = -1;
        for (size_t from_idx = 0; from_idx < from_chars->size(); from_idx++) {
            if (*from_chars->at(from_idx).as_string() == ch) {
                match = from_idx;
                break;
            }
        }

        bool translated = inverted_match ? (match == -1) : (match >= 0);

        if (translated) {
            changes_made = true;
            size_t replacement_index = inverted_match ? last_char_index : match;
            if (replacement_index < to_chars->size()) {
                const auto &replacement = to_chars->at(replacement_index).as_string()->string();
                if (squeeze) {
                    StringView rv(&replacement, 0, replacement.length());
                    if (last_translated.is_empty() || rv != last_translated) {
                        result.append(replacement);
                        last_translated = StringView(&result, result.length() - replacement.length(), replacement.length());
                    }
                } else {
                    result.append(replacement);
                }
            }
        } else {
            result.append(ch);
            last_translated = StringView();
        }
    }

    if (!changes_made)
        return Value::nil();

    m_string = std::move(result);
    return this;
}

StringObject *StringObject::inspect(Env *env) const {
    String out { "\"" };
    auto encoding = m_encoding.ptr();

    auto utf8_encoding = EncodingObject::get(Encoding::UTF_8);

    size_t index = 0;
    auto [valid, ch] = next_char_result(&index);
    while (!ch.is_empty()) {
        if (!valid) {
            for (size_t i = 0; i < ch.size(); i++)
                out.append_sprintf("\\x%02X", static_cast<uint8_t>(ch[i]));
            auto pair = next_char_result(&index);
            valid = pair.first;
            ch = pair.second;
            continue;
        }
        const auto c = encoding->decode_codepoint(ch);
        auto pair = next_char_result(&index);
        valid = pair.first;
        const auto c2 = !valid || ch.is_empty() ? 0 : encoding->decode_codepoint(pair.second);

        if (c == '\a') {
            out.append("\\a");
        } else if (c == '\b') {
            out.append("\\b");
        } else if (c == 27) {
            out.append("\\e");
        } else if (c == '\f') {
            out.append("\\f");
        } else if (c == '\n') {
            out.append("\\n");
        } else if (c == '\r') {
            out.append("\\r");
        } else if (c == '\t') {
            out.append("\\t");
        } else if (c == '\v') {
            out.append("\\v");
        } else if (encoding->is_dummy()) {
            encoding->append_escaped_char(out, c);
        } else if (c == '"' || c == '\\' || (c == '#' && (c2 == '{' || c2 == '$' || c2 == '@'))) {
            out.append_char('\\');
            out.append_char(c);
        } else if (encoding->is_printable_char(c)) {
            if (encoding == utf8_encoding || c <= 255)
                out.append(utf8_encoding->encode_codepoint(c));
            else
                encoding->append_escaped_char(out, c);
        } else {
            encoding->append_escaped_char(out, c);
        }
        ch = pair.second;
    }

    out.append_char('"');

    return StringObject::create(std::move(out));
}

String StringObject::dbg_inspect(int indent) const {
    return String::format("<StringObject {h} string=\"{}\">", this, m_string);
}

StringObject *StringObject::successive(Env *env) {
    auto str = m_string.successive();
    return StringObject::create(str, m_encoding);
}

StringObject *StringObject::successive_in_place(Env *env) {
    assert_not_frozen(env);
    m_string = m_string.successive();
    return this;
}

StringObject *StringObject::to_s() {
    if (klass() == GlobalEnv::the()->String()) {
        return this;
    } else {
        return StringObject::create(m_string, m_encoding);
    }
}

bool StringObject::is_char_boundary(size_t byte_offset) const {
    return m_encoding->is_char_boundary(m_string, byte_offset);
}

bool StringObject::internal_start_with(Env *env, Value needle) {
    if (needle.is_regexp()) {
        needle = needle.as_regexp()->to_s(env);
        needle.as_string()->prepend(env, { StringObject::create("\\A") });
        needle = RegexpObject::create(env, needle.as_string()->string());
        return needle.as_regexp()->match(env, this).is_truthy();
    }

    auto needle_str = needle.to_str(env);
    nat_int_t i = index_int(env, needle_str, 0);
    if (i != 0) return false;
    return is_char_boundary(needle_str->bytesize());
}

bool StringObject::start_with(Env *env, Args &&args) {
    for (size_t i = 0; i < args.size(); ++i) {
        auto arg = args[i];

        if (internal_start_with(env, arg))
            return true;
    }

    return false;
}

bool StringObject::end_with(Env *env, Value needle) const {
    needle = needle.to_str(env);
    needle.assert_type(env, Object::Type::String, "String");
    auto needle_str = needle.as_string();
    assert_compatible_string(env, needle_str);
    auto needle_size = needle_str->bytesize();
    if (bytesize() < needle_size)
        return false;
    size_t offset = bytesize() - needle_size;
    if (memcmp(c_str() + offset, needle_str->c_str(), needle_size) != 0)
        return false;
    return is_char_boundary(offset);
}

bool StringObject::end_with(Env *env, Args &&args) const {
    for (size_t i = 0; i < args.size(); ++i) {
        if (end_with(env, args[i]))
            return true;
    }
    return false;
}

static Value byteindex_regexp_needle(Env *env, const StringObject *haystack, RegexpObject *needle, OnigPosition offset, bool reverse = false) {
    if (!EncodingObject::compatible(haystack, needle->pattern())) {
        auto exception_class = fetch_nested_const({ "Encoding"_s, "CompatibilityError"_s }).as_class();
        auto enc1 = needle->pattern()->encoding()->name()->string();
        auto enc2 = haystack->encoding()->name()->string();
        env->raise(exception_class, "incompatible encoding regexp match ({} regexp with {} string)", enc1, enc2);
    }

    if (needle->pattern()->is_empty())
        return Value::integer(offset);

    OnigRegion *region = onig_region_new();

    int result = needle->search(env, haystack, offset, region, ONIG_OPTION_NONE, reverse);

    if (result == ONIG_MISMATCH) {
        onig_region_free(region, true);
        env->caller()->set_last_match(nullptr);
        return Value::nil();
    }

    auto match = MatchDataObject::create(region, haystack, needle);
    env->caller()->set_last_match(match);
    auto byte_index = region->beg[0];
    return Value::integer(byte_index);
}

static Value byteindex_string_needle(Env *env, const StringObject *haystack, StringObject *needle_obj, size_t offset, bool reverse = false) {
    haystack->assert_compatible_string(env, needle_obj);
    String needle = needle_obj->string();

    if (reverse) {
        if ((size_t)offset > haystack->bytesize())
            return Value::nil();
    } else {
        if ((size_t)offset + needle.size() > haystack->bytesize())
            return Value::nil();
    }

    if ((size_t)offset < haystack->bytesize() && !haystack->encoding()->is_valid_codepoint_boundary(haystack->string(), offset))
        env->raise("IndexError", "offset {} does not land on character boundary", offset);

    if (needle.is_empty())
        return Value::integer(offset);

    if (!reverse && (size_t)offset >= haystack->bytesize())
        return Value::nil();

    void *pointer = nullptr;
    if (reverse) {
        if (offset + needle.size() >= haystack->bytesize())
            offset = haystack->bytesize() - needle.size();
        for (ssize_t i = offset; i >= 0; i--) {
            if (memcmp(haystack->c_str() + i, needle.c_str(), needle.size()) == 0) {
                pointer = (void *)(haystack->c_str() + i);
                break;
            }
        }
    } else {
        pointer = memmem(haystack->c_str() + offset, haystack->bytesize() - offset, needle.c_str(), needle.size());
    }

    if (!pointer)
        return Value::nil();

    auto result = (const char *)pointer - haystack->c_str();
    return Value::integer(result);
}

Value StringObject::byteindex(Env *env, Value needle_obj, Optional<Value> offset_arg) const {
    ssize_t offset = 0;
    if (offset_arg)
        offset = IntegerMethods::convert_to_native_type<ssize_t>(env, offset_arg.value());
    if (offset < 0)
        offset += bytesize();
    if (offset < 0 || (size_t)offset > bytesize())
        return Value::nil();

    if (needle_obj.is_regexp())
        return byteindex_regexp_needle(env, this, needle_obj.as_regexp(), offset);

    auto needle = needle_obj.to_str2(env);
    return byteindex_string_needle(env, this, needle, offset);
}

Value StringObject::byterindex(Env *env, Value needle_obj, Optional<Value> offset_arg) const {
    ssize_t offset = bytesize();
    if (offset_arg)
        offset = IntegerMethods::convert_to_native_type<ssize_t>(env, offset_arg.value());
    if (offset < 0)
        offset += bytesize();
    if (offset < 0)
        return Value::nil();
    offset = std::min((size_t)offset, bytesize());

    if (needle_obj.is_regexp())
        return byteindex_regexp_needle(env, this, needle_obj.as_regexp(), offset, true);

    auto needle = needle_obj.to_str2(env);
    return byteindex_string_needle(env, this, needle, offset, true);
}

Value StringObject::index(Env *env, Value needle, Optional<Value> offset) const {
    int offset_i = offset ? IntegerMethods::convert_to_int(env, offset.value()) : 0;
    int len = char_count(env);
    if (offset_i < -1 * len) {
        // extremely negative offset larger than string length returns nil
        return Value::nil();
    } else if (offset_i < 0) {
        // negative offset adds to string length
        offset_i += len;
    }
    return index(env, needle, ::abs(offset_i));
}

Value StringObject::index(Env *env, Value needle, size_t start) const {
    auto byte_start = char_index_to_byte_index(start);
    if (byte_start == -1)
        return Value::nil();
    auto byte_index = index_int(env, needle, byte_start);
    if (byte_index == -1)
        return Value::nil();
    auto char_index = byte_index_to_char_index(byte_index);
    return IntegerMethods::from_size_t(env, char_index);
}

nat_int_t StringObject::index_int(Env *env, Value needle, size_t byte_start) const {
    if (needle.is_regexp()) {
        // FIXME: use byteindex_regexp_needle shared code
        auto regexp = needle.as_regexp();
        if (!EncodingObject::compatible(this, regexp->pattern())) {
            auto exception_class = fetch_nested_const({ "Encoding"_s, "CompatibilityError"_s }).as_class();
            env->raise(exception_class, "incompatible encoding regexp match ({} regexp with {} string)",
                regexp->pattern()->encoding()->name()->string(),
                encoding()->name()->string());
        }

        if (regexp->pattern()->is_empty())
            return byte_start;

        if (bytesize() == 0)
            return -1;

        if (byte_start >= bytesize())
            return -1;

        OnigRegion *region = onig_region_new();
        int result = needle.as_regexp()->search(env, this, byte_start, region, ONIG_OPTION_NONE);
        if (result == ONIG_MISMATCH) {
            onig_region_free(region, true);
            env->caller()->set_last_match(nullptr);
            return -1;
        }

        auto match = MatchDataObject::create(region, this, needle.as_regexp());
        env->caller()->set_last_match(match);
        return region->beg[0];
    }

    auto needle_str = needle.to_str(env);
    assert_compatible_string(env, needle_str);

    if (needle_str->bytesize() == 0)
        return byte_start;

    if (bytesize() == 0)
        return -1;

    if (byte_start >= bytesize())
        return -1;

    if (needle_str->bytesize() > bytesize() - byte_start)
        return -1;

    auto ptr = memmem(c_str() + byte_start, bytesize() - byte_start, needle_str->c_str(), needle_str->bytesize());
    if (ptr == nullptr)
        return -1;

    return (char *)ptr - c_str();
}

Value StringObject::rindex(Env *env, Value needle, Optional<Value> offset) const {
    int len = char_count(env);
    int offset_i = offset ? IntegerMethods::convert_to_int(env, offset.value()) : len;
    if (offset_i < -1 * len) {
        // extremely negative offset larger than string length returns nil
        return Value::nil();
    } else if (offset_i < 0) {
        // negative offset adds to string length
        offset_i += len;
    } else if (offset_i > len) {
        offset_i = len;
    }
    return rindex(env, needle, ::abs(offset_i));
}

Value StringObject::rindex(Env *env, Value needle, size_t start) const {
    auto byte_start = char_index_to_byte_index(start);
    if (byte_start == -1)
        return Value::nil();
    auto byte_index = rindex_int(env, needle, byte_start);
    if (byte_index == -1)
        return Value::nil();
    auto char_index = byte_index_to_char_index(byte_index);
    return IntegerMethods::from_size_t(env, char_index);
}

nat_int_t StringObject::rindex_int(Env *env, Value needle, size_t byte_start) const {
    if (needle.is_regexp()) {
        // FIXME: use byteindex_regexp_needle shared code

        auto needle_regexp = needle.as_regexp();
        if (!EncodingObject::compatible(this, needle_regexp->pattern())) {
            auto exception_class = fetch_nested_const({ "Encoding"_s, "CompatibilityError"_s }).as_class();
            auto enc1 = needle_regexp->encoding()->name()->string();
            auto enc2 = encoding()->name()->string();
            env->raise(exception_class, "incompatible encoding regexp match ({} regexp with {} string)", enc1, enc2);
        }

        if (needle.as_regexp()->pattern()->is_empty())
            return byte_start;

        if (bytesize() == 0)
            return -1;

        if (byte_start > bytesize())
            return -1;

        OnigRegion *region = onig_region_new();
        int result = needle_regexp->search(env, this, byte_start, region, ONIG_OPTION_NONE, true);
        if (result == ONIG_MISMATCH) {
            onig_region_free(region, true);
            env->caller()->set_last_match(nullptr);
            return -1;
        }

        auto match = MatchDataObject::create(region, this, needle_regexp);
        env->caller()->set_last_match(match);
        return region->beg[0];
    }

    auto needle_str = needle.to_str(env);
    assert_compatible_string(env, needle_str);

    if (needle_str->bytesize() == 0)
        return byte_start;

    if (bytesize() == 0)
        return -1;

    if (byte_start > bytesize())
        return -1;

    auto byte_index = bytesize();
    auto c = prev_char(&byte_index);
    auto needle_len = needle_str->length();
    while (!c.is_empty()) {
        if (byte_index <= byte_start && needle_len <= bytesize() - byte_index && memcmp(needle_str->c_str(), c_str() + byte_index, needle_len) == 0) {
            return byte_index;
        }

        c = prev_char(&byte_index);
    }

    return -1;
}

Value StringObject::initialize(Env *env, Optional<Value> arg, Optional<Value> encoding, Optional<Value> capacity) {
    if (arg)
        initialize_copy(env, arg->to_str(env));
    if (encoding)
        force_encoding(env, encoding.value());
    if (capacity) {
        const auto cap = IntegerMethods::convert_to_native_type<size_t>(env, capacity.value());
        m_string.set_capacity(cap);
    }
    return this;
}

Value StringObject::initialize_copy(Env *env, Value arg) {
    assert_not_frozen(env);
    auto string_obj = arg.to_str(env);
    m_string = string_obj->string();
    m_encoding = string_obj->encoding();
    return this;
}

Value StringObject::ltlt(Env *env, Value arg) {
    concat(env, { arg });
    return this;
}

Value StringObject::add(Env *env, Value arg) const {
    StringObject *str = arg.to_str(env);
    StringObject *new_string = StringObject::create(m_string, m_encoding);
    Value args[] = { str };
    new_string->concat(env, Args(1, args));
    return new_string;
}

Value StringObject::append_as_bytes(Env *env, Args &&args) {
    assert_not_frozen(env);
    m_validity = Validity::Unknown;
    String buf;
    for (size_t i = 0; i < args.size(); i++) {
        auto arg = args[i];
        if (arg.is_string()) {
            buf.append(arg.as_string()->string());
        } else if (arg.is_integer()) {
            const auto c = static_cast<uint8_t>(arg.send(env, "&"_s, { Value::integer(0xFF) }).integer().to_nat_int_t());
            buf.append_char(c);
        } else {
            env->raise("TypeError", "wrong argument type {} (expected String or Integer)", arg.klass()->inspect_module());
        }
    }
    m_string.append(buf);
    return this;
}

Value StringObject::mul(Env *env, Value arg) const {
    auto int_arg = arg.to_int(env);
    if (int_arg.is_negative())
        env->raise("ArgumentError", "negative argument");

    auto nat_int = IntegerMethods::convert_to_nat_int_t(env, int_arg);
    if (nat_int && (std::numeric_limits<size_t>::max() / nat_int) < length())
        env->raise("ArgumentError", "argument too big");

    String new_string { length() * nat_int, '\0' };
    if (!is_empty()) {
        for (nat_int_t i = 0; i < nat_int; i++)
            new_string.replace_bytes(i * length(), length(), string());
    }
    return StringObject::create(std::move(new_string), m_encoding);
}

Value StringObject::clear(Env *env) {
    assert_not_frozen(env);

    m_string.clear();

    return this;
}

Value StringObject::cmp(Env *env, Value other) {
    StringObject *other_str;
    if (other.is_string()) {
        other_str = other.as_string();
    } else if (other.respond_to(env, "to_str"_s)) {
        other_str = other.to_str(env);
    } else if (other.respond_to(env, "<=>"_s)) {
        auto negative_cmp = other.send(env, "<=>"_s, { this });
        if (negative_cmp.is_nil()) {
            return negative_cmp;
        }
        auto i = negative_cmp.to_int(env);
        return -i;
    } else {
        return Value::nil();
    }

    if (m_string.is_empty() && other_str->m_string.is_empty())
        return Value::integer(0);

    auto comparison = m_string.cmp(other_str->m_string);

    if (comparison == 0 && !(is_ascii_only() && other_str->is_ascii_only())) {
        nat_int_t this_enc_idx = static_cast<nat_int_t>(m_encoding->num());
        nat_int_t other_enc_idx = static_cast<nat_int_t>(other_str->m_encoding->num());
        nat_int_t cmp_encodings = this_enc_idx - other_enc_idx;
        if (cmp_encodings > 0)
            return Value::integer(1);
        else if (cmp_encodings == 0)
            return Value::integer(0);
        else
            return Value::integer(-1);
    }

    return Value::integer(comparison);
}

Value StringObject::concat(Env *env, Args &&args) {
    assert_not_frozen(env);

    StringObject *original = nullptr;
    for (size_t i = 0; i < args.size(); i++) {
        if (args[i] == this) {
            original = StringObject::create(*this);
            break;
        }
    }

    for (size_t i = 0; i < args.size(); i++) {
        auto arg = args[i];

        if (arg == this)
            arg = original;

        StringObject *str_obj;
        if (arg.is_string()) {
            str_obj = arg.as_string();
        } else if (arg.is_integer() && arg.integer().is_negative()) {
            env->raise("RangeError", "{} out of char range", arg.integer().to_string());
        } else if (arg.is_integer()) {
            // Special case: US-ASCII << (128..255) will change the string to binary
            if (m_encoding == EncodingObject::get(Encoding::US_ASCII) && arg.integer().is_fixnum()) {
                const auto nat_int = arg.integer();
                if (nat_int >= 128 && nat_int <= 255)
                    m_encoding = EncodingObject::get(Encoding::ASCII_8BIT);
            }
            str_obj = arg.send(env, "chr"_s, { m_encoding.ptr() }).as_string();
        } else {
            str_obj = arg.to_str(env);
        }

        Value(str_obj).assert_type(env, Object::Type::String, "String");

        // If the other string is empty, there's nothing to do.
        if (str_obj->is_empty()) continue;

        // If this string is empty, then we can just copy the other string and encoding.
        if (is_empty()) {
            m_string = str_obj->string();
            m_encoding = str_obj->encoding();
            continue;
        }

        assert_compatible_string_and_update_encoding(env, str_obj);
        update_validity(str_obj);

        append(str_obj->string());
    }

    return this;
}

Value StringObject::count(Env *env, Args &&args) {
    nat_int_t total_count = 0;
    auto handler = character_class_handler(env, std::move(args));
    for (auto character : *this) {
        if (handler(character))
            total_count++;
    }
    return Value::integer(total_count);
}

Value StringObject::crypt(Env *env, Value salt) {
    for (const auto c : *this) {
        if (c == '\0')
            env->raise("ArgumentError", "string contains null byte");
    }

    const auto salt_str = salt.to_str(env);

    // Use the null terminated length of the string
    if (strlen(salt_str->c_str()) < 2)
        env->raise("ArgumentError", "salt too short (need >=2 bytes)");

    auto crypted = ::crypt(c_str(), salt_str->c_str());
    if (!crypted)
        env->raise_errno();

    return StringObject::create(crypted);
}

Value StringObject::delete_str(Env *env, Args &&selectors) {
    auto dup = StringObject::create(m_string, m_encoding);
    auto result = dup->delete_in_place(env, std::move(selectors));
    if (result.is_nil())
        return dup;
    return result;
}

Value StringObject::delete_in_place(Env *env, Args &&selectors) {
    assert_not_frozen(env);
    const auto old_len = bytesize();
    auto handler = character_class_handler(env, std::move(selectors));
    size_t index = 0;
    while (index < m_string.size()) {
        const auto old_index = index;
        auto character = next_char(&index);
        if (handler(character)) {
            m_string.replace_bytes(old_index, character.size(), "");
            index = old_index;
        }
    }
    if (bytesize() == old_len)
        return Value::nil();
    return this;
}

bool StringObject::eq(Env *env, Value arg) {
    if (!arg.is_string() && arg.respond_to(env, "to_str"_s))
        return arg.send(env, "=="_s, { this }).is_truthy();
    return eql(arg);
}

Value StringObject::eqtilde(Env *env, Value other) {
    if (other.is_string())
        env->raise("TypeError", "type mismatch: String given");

    if (!other.is_regexp() && other.respond_to(env, "=~"_s))
        return other.send(env, "=~"_s, { this });

    other.assert_type(env, Object::Type::Regexp, "Regexp");
    return other.as_regexp()->eqtilde(env, this);
}

Value StringObject::match(Env *env, Value other, Optional<Value> index_arg, Block *block) {
    if (!other.is_regexp()) {
        if (other.is_string()) {
            other = RegexpObject::create(env, other.as_string()->string());
        } else if (other.respond_to(env, "to_str"_s)) {
            other = RegexpObject::create(env, other.to_str(env)->string());
        } else if (other.respond_to(env, "=~"_s)) {
            return other.send(env, "=~"_s, { this });
        }
    }
    other.assert_type(env, Object::Type::Regexp, "Regexp");
    Value result;
    if (index_arg)
        result = other.send(env, "match"_s, { this, index_arg.value() }, block);
    else
        result = other.send(env, "match"_s, { this }, block);
    env->caller()->set_match(env->match());
    return result;
}

Value StringObject::ord(Env *env) const {
    size_t index = 0;
    auto result = next_char_result(&index);
    if (!result.first)
        env->raise_invalid_byte_sequence_error(m_encoding.ptr());
    auto c = result.second;
    if (c.is_empty())
        env->raise("ArgumentError", "empty string");
    auto code = m_encoding->decode_codepoint(c);
    if (code == -1)
        env->raise_invalid_byte_sequence_error(m_encoding.ptr());
    return Value::integer(code);
}

Value StringObject::prepend(Env *env, Args &&args) {
    assert_not_frozen(env);

    StringObject *original = StringObject::create(*this);

    String appendable;
    for (size_t i = 0; i < args.size(); i++) {
        auto arg = args[i];

        if (arg == this)
            arg = original;

        StringObject *str_obj;
        if (arg.is_string()) {
            str_obj = arg.as_string();
        } else if (arg.is_integer() && arg.integer() < 0) {
            env->raise("RangeError", "{} out of char range", arg.integer().to_string());
        } else if (arg.is_integer()) {
            str_obj = arg.send(env, "chr"_s, { m_encoding.ptr() }).as_string();
        } else {
            str_obj = arg.to_str(env);
        }

        Value(str_obj).assert_type(env, Object::Type::String, "String");
        appendable.append(&str_obj->m_string);
    }
    m_string.prepend(&appendable);

    return this;
}

Value StringObject::b(Env *env) const {
    return StringObject::create(m_string, Encoding::ASCII_8BIT);
}

Value StringObject::bytes(Env *env, Block *block) {
    return iterate_string(env, this, block, StringIteration::Byte, true);
}

Value StringObject::each_byte(Env *env, Block *block) {
    return iterate_string(env, this, block, StringIteration::Byte, false);
}

size_t StringObject::char_count(Env *env) const {
    if (m_encoding->is_single_byte_encoding())
        return bytesize();

    size_t index = 0;
    size_t char_count = 0;
    auto c = next_char(&index);
    while (!c.is_empty()) {
        char_count++;
        c = next_char(&index);
    }
    return char_count;
}

Value StringObject::scan(Env *env, Value pattern, Block *block) {
    if (!pattern.is_regexp())
        pattern = RegexpObject::compile(env, GlobalEnv::the()->Regexp(), RegexpObject::quote(env, pattern.to_str(env)));
    pattern.assert_type(env, Type::Regexp, "Regexp");

    auto regexp = pattern.as_regexp();
    auto ary = ArrayObject::create();
    size_t byte_index = 0;
    size_t new_byte_index = 0;
    size_t total_size = m_string.size();
    Value match_value;
    MatchDataObject *match_obj = nullptr;

    auto caller_env = env->caller();

    while (!(match_value = regexp->match_at_byte_offset(env, this, byte_index)).is_nil()) {
        match_obj = match_value.as_match_data();
        env->set_match(Value(match_obj));

        if (match_obj->has_captures()) {
            auto captures = match_obj->captures(env).as_array_or_raise(env);
            if (block) {
                Value args[] = { captures };
                block->run(env, Args(1, args), nullptr);
            } else {
                ary->push(captures);
            }
        } else {
            auto str = match_obj->to_s(env);
            if (block) {
                Value args[] = { str };
                block->run(env, Args(1, args), nullptr);
            } else {
                ary->push(str);
            }
        }

        if (match_obj->is_empty()) {
            // To match MRI String#scan semantics, we need to increment
            // by a character every time there is an empty match...
            auto result = next_char(&byte_index);
            // ...and one extra when we reach the end of the string.
            if (result.is_empty()) byte_index++;
        } else {
            byte_index = match_obj->end_byte_index(0);
        }

        if (byte_index > total_size)
            break;
    }

    caller_env->set_last_match(match_obj);

    if (block)
        return this;

    return ary;
}

Value StringObject::scrub(Env *env, Optional<Value> replacement_arg, Block *block) {
    if (valid_encoding())
        return StringObject::create(m_string, m_encoding);

    StringObject *replacement_str = nullptr;
    if (!block) {
        if (replacement_arg) {
            replacement_str = replacement_arg.value().to_str(env);
            if (!replacement_str->valid_encoding())
                env->raise("ArgumentError", "replacement must be valid byte sequence '{}'", replacement_str->string());
        } else if (m_encoding->in_encoding_codepoint_range(0xFFFD)) {
            replacement_str = StringObject::create(m_encoding->encode_codepoint(0xFFFD), m_encoding);
        } else {
            replacement_str = StringObject::create("?", m_encoding);
        }
    }

    auto result = StringObject::create("", m_encoding);
    size_t index = 0;
    while (index < m_string.size()) {
        size_t char_start = index;
        auto [valid, length, _codepoint] = m_encoding->next_codepoint(m_string, &index);
        if (length == 0)
            break;

        if (valid) {
            result->append(StringView(&m_string, char_start, length));
        } else if (block) {
            auto bad = StringObject::create(StringView(&m_string, char_start, length), m_encoding);
            auto block_result = block->run(env, Args({ bad }), nullptr);
            result->append(block_result.to_str(env));
        } else {
            result->append(replacement_str);
        }
    }

    result->force_validity(Validity::Valid);
    return result;
}

Value StringObject::scrub_in_place(Env *env, Optional<Value> replacement_arg, Block *block) {
    if (valid_encoding())
        return Value::nil();

    assert_not_frozen(env);
    auto scrubbed = scrub(env, replacement_arg, block);

    m_string = std::move(scrubbed.as_string()->m_string);
    m_validity = Validity::Valid;
    return this;
}

Value StringObject::setbyte(Env *env, Value index_obj, Value value_obj) {
    assert_not_frozen(env);
    m_validity = Validity::Unknown;

    nat_int_t index = IntegerMethods::convert_to_nat_int_t(env, index_obj);
    nat_int_t value = IntegerMethods::convert_to_nat_int_t(env, value_obj);
    nat_int_t length = static_cast<nat_int_t>(m_string.length());
    nat_int_t index_original = index;

    if (index < 0) {
        index += length;
    }

    if (index < 0) {
        env->raise("IndexError", "index {} out of string", index_original);
    }

    if (index >= length) {
        env->raise("IndexError", "index {} out of string", index_original);
    }

    m_string[index] = value % 256;
    return value_obj;
}

Value StringObject::size(Env *env) const {
    return IntegerMethods::from_size_t(env, char_count(env));
}

Value StringObject::encode(Env *env, Optional<Value> dst_encoding, Optional<Value> src_encoding, HashObject *kwargs) {
    StringObject *copy = duplicate(env).as_string();
    return copy->encode_in_place(env, dst_encoding, src_encoding, kwargs);
}

Value StringObject::encode_in_place(Env *env, Optional<Value> dst_encoding_arg, Optional<Value> src_encoding_arg, HashObject *kwargs) {
    assert_not_frozen(env);

    Value dst_encoding;
    if (dst_encoding_arg)
        dst_encoding = dst_encoding_arg.value();
    else if (EncodingObject::default_internal())
        dst_encoding = EncodingObject::default_internal();
    else
        dst_encoding = EncodingObject::get(Encoding::UTF_8);

    Value src_encoding = src_encoding_arg.value_or(m_encoding.ptr());

    Value fallback_option = Value::nil();
    bool xml_attr_quote = false;
    int converter_flags = 0;
    StringObject *replace_str = nullptr;

    if (kwargs) {
        auto invalid = kwargs->remove(env, "invalid"_s);
        if (invalid && invalid.value() == "replace"_s)
            converter_flags |= ECONV_INVALID_REPLACE;

        auto undef = kwargs->remove(env, "undef"_s);
        if (undef && undef.value() == "replace"_s)
            converter_flags |= ECONV_UNDEF_REPLACE;

        auto replace = kwargs->remove(env, "replace"_s);
        if (replace && !replace->is_nil())
            replace_str = replace->as_string_or_raise(env)->encode(env, dst_encoding).as_string_or_raise(env);

        auto xml = kwargs->remove(env, "xml"_s);
        if (xml) {
            if (xml.value() == "attr"_s) {
                converter_flags |= ECONV_XML_ATTR_CONTENT_DECORATOR;
                xml_attr_quote = true;
            } else if (xml.value() == "text"_s) {
                converter_flags |= ECONV_XML_TEXT_DECORATOR;
            } else {
                env->raise("ArgumentError", "unexpected value for xml option: {}", xml->inspected(env));
            }
        }

        auto universal_newline = kwargs->remove(env, "universal_newline"_s);
        if (universal_newline && universal_newline->is_truthy())
            converter_flags |= ECONV_UNIVERSAL_NEWLINE_DECORATOR;

        auto crlf_newline = kwargs->remove(env, "crlf_newline"_s);
        if (crlf_newline && crlf_newline->is_truthy())
            converter_flags |= ECONV_CRLF_NEWLINE_DECORATOR;

        auto cr_newline = kwargs->remove(env, "cr_newline"_s);
        if (cr_newline && cr_newline->is_truthy())
            converter_flags |= ECONV_CR_NEWLINE_DECORATOR;

        auto lf_newline = kwargs->remove(env, "lf_newline"_s);
        if (lf_newline && lf_newline->is_truthy())
            converter_flags |= ECONV_LF_NEWLINE_DECORATOR;

        auto fallback = kwargs->remove(env, "fallback"_s);
        if (fallback && !fallback->is_nil())
            fallback_option = fallback.value();
    }

    env->ensure_no_extra_keywords(kwargs);

    // Resolve encoding objects
    auto find_encoding = [&](Value encoding) -> EncodingObject * {
        if (encoding.is_encoding())
            return encoding.as_encoding();
        auto name = encoding.to_str(env)->string();
        return EncodingObject::find_encoding_by_name(env, name);
    };

    EncodingObject *src_enc = find_encoding(src_encoding);
    EncodingObject *dst_enc = find_encoding(dst_encoding);
    if (!src_enc || !dst_enc) {
        env->raise(fetch_nested_const({ "Encoding"_s, "ConverterNotFoundError"_s }).as_class(),
            "code converter not found ({} to {})",
            src_encoding.to_s(env)->string(),
            dst_encoding.to_s(env)->string());
    }

    // Same encoding with no flags: just retag
    if (src_enc == dst_enc && !converter_flags) {
        set_encoding(dst_enc);
        return this;
    }

    // ASCII-8BIT to ASCII-8BIT: no-op
    if (src_enc->num() == Encoding::ASCII_8BIT && dst_enc->num() == Encoding::ASCII_8BIT)
        return this;

    auto converter_class = fetch_nested_const({ "Encoding"_s, "Converter"_s }).as_class();
    auto converter = new EncodingConverterObject { converter_class };
    Args init_args { src_enc, dst_enc, Value::integer(converter_flags) };
    converter->initialize(env, std::move(init_args));
    if (replace_str)
        converter->set_replacement(env, replace_str);

    String output;
    if (xml_attr_quote)
        output.append_char('"');

    size_t input_pos = 0;
    auto input = string();
    auto econv_result = converter->do_convert(env, input, &input_pos, &output, 0);

    // Handle fallback for undefined conversions
    while (econv_result == EconvResult::UndefinedConversion && !fallback_option.is_nil()) {
        auto codepoint = converter->error_codepoint();
        auto ch = StringObject::create(src_enc->encode_codepoint(codepoint));
        Value fb_result = Value::nil();
        if (fallback_option.respond_to(env, "[]"_s))
            fb_result = fallback_option.send(env, "[]"_s, { ch });
        else if (fallback_option.respond_to(env, "call"_s))
            fb_result = fallback_option.send(env, "call"_s, { ch });

        if (fb_result.is_nil())
            break;

        try {
            converter->insert_output(env, fb_result);
        } catch (ExceptionObject *e) {
            auto undef_class = fetch_nested_const({ "Encoding"_s, "UndefinedConversionError"_s }).as_class();
            if (e->klass() == undef_class || e->klass()->is_subclass_of(undef_class))
                env->raise("ArgumentError", "too big fallback string");
            throw;
        }
        econv_result = converter->do_convert(env, input, &input_pos, &output, 0);
    }

    // Handle remaining errors
    if (econv_result == EconvResult::InvalidByteSequence) {
        env->raise(fetch_nested_const({ "Encoding"_s, "InvalidByteSequenceError"_s }).as_class(),
            "invalid byte sequence in {}", src_enc->name_string());
    } else if (econv_result == EconvResult::UndefinedConversion) {
        auto codepoint = converter->error_codepoint();
        bool source_is_utf8 = (src_enc->num() == Encoding::UTF_8);
        StringObject *message;
        if (!source_is_utf8)
            message = StringObject::format(
                "U+{} to {} in conversion from {} to UTF-8 to {}",
                String::hex(codepoint, String::HexFormat::Uppercase),
                dst_enc->name_string(), src_enc->name_string(), dst_enc->name_string());
        else
            message = StringObject::format(
                "U+{} from UTF-8 to {}",
                String::hex(codepoint, String::HexFormat::Uppercase),
                dst_enc->name_string());
        env->raise(fetch_nested_const({ "Encoding"_s, "UndefinedConversionError"_s }).as_class(), message);
    } else if (econv_result == EconvResult::IncompleteInput) {
        env->raise(fetch_nested_const({ "Encoding"_s, "InvalidByteSequenceError"_s }).as_class(),
            "incomplete byte sequence on {}", src_enc->name_string());
    }

    if (xml_attr_quote)
        output.append_char('"');

    set_str(std::move(output));
    set_encoding(dst_enc);
    return this;
}

Value StringObject::force_encoding(Env *env, Value encoding) {
    assert_not_frozen(env);
    m_validity = Validity::Unknown;
    set_encoding(EncodingObject::find_encoding(env, encoding));
    return this;
}

bool StringObject::has_match(Env *env, Value other, Optional<Value> start) {
    other.assert_type(env, Object::Type::Regexp, "Regexp");
    return other.as_regexp()->has_match(env, this, start.value_or(Value::nil()));
}

/**
 * Shared helper for hex(), oct(), and to_i().
 *
 * base=0 means auto-detect from prefix (0x, 0b, 0d, 0o), falling back
 * to default_base when no prefix is found.
 * base>0 means a fixed base; a matching prefix (e.g. 0x for base 16) is
 * skipped if present.
 */
Value StringObject::convert_integer(int base, int default_base) const {
    const char *str = c_str();
    size_t len = length();
    size_t index = 0;

    while (index < len && is_ascii_space(str[index])) {
        index++;
    }

    bool negative = false;
    if (index < len && str[index] == '-') {
        negative = true;
        index++;
    } else if (index < len && str[index] == '+') {
        index++;
    }

    if (index < len && str[index] == '_') {
        return Value::integer(0);
    }

    if (index < len && str[index] == '0' && index + 1 < len) {
        char prefix = str[index + 1];
        if (base == 0) {
            switch (prefix) {
            case 'x':
            case 'X':
                base = 16;
                index += 2;
                break;
            case 'b':
            case 'B':
                base = 2;
                index += 2;
                break;
            case 'd':
            case 'D':
                base = 10;
                index += 2;
                break;
            case 'o':
            case 'O':
                base = 8;
                index += 2;
                break;
            default:
                if (is_ascii_digit(prefix)) {
                    base = 8;
                }
                break;
            }
        } else {
            if (
                (base == 16 && (prefix == 'x' || prefix == 'X')) || (base == 2 && (prefix == 'b' || prefix == 'B')) || (base == 10 && (prefix == 'd' || prefix == 'D')) || (base == 8 && (prefix == 'o' || prefix == 'O'))) {
                index += 2;
            }
        }
    }

    if (base == 0) {
        base = default_base;
    }

    constexpr size_t buffer_size = 32;
    size_t buffer_len = 0;
    bool buffer_overflow = false;

    char buffer[buffer_size];
    String big_digits;

    if (negative) {
        buffer[buffer_len++] = '-';
    }

    bool found_digit = false;
    bool prev_underscore = false;

    for (; index < len; index++) {
        char c = str[index];

        if (c == '_') {
            if (!found_digit || prev_underscore) {
                break;
            }
            prev_underscore = true;
            continue;
        }

        prev_underscore = false;

        int digit;
        if (c >= '0' && c <= '9') {
            digit = c - '0';
        } else if (c >= 'a' && c <= 'z') {
            digit = c - 'a' + 10;
        } else if (c >= 'A' && c <= 'Z') {
            digit = c - 'A' + 10;
        } else {
            break;
        }

        if (digit >= base) {
            break;
        }

        found_digit = true;

        if (!buffer_overflow) {
            if (buffer_len < buffer_size - 1) {
                buffer[buffer_len++] = c;
            } else {
                buffer_overflow = true;
                big_digits.append(buffer, buffer_len);
                big_digits.append_char(c);
            }
        } else {
            big_digits.append_char(c);
        }
    }

    if (!found_digit) {
        return Value::integer(0);
    }

    if (buffer_overflow) {
        return Integer(BigInt(big_digits, base));
    }

    buffer[buffer_len] = '\0';

    errno = 0;
    nat_int_t number = strtoll(buffer, nullptr, base);

    if (errno == ERANGE) {
        return Integer(BigInt(buffer, base));
    }

    return Value::integer(number);
}

Value StringObject::hex(Env *env) const {
    assert_ascii_compatible_encoding(env);
    return convert_integer(16, 16);
}

Value StringObject::oct(Env *env) const {
    assert_ascii_compatible_encoding(env);
    return convert_integer(0, 8);
}

/**
 * String#[] and String#slice
 *
 * These methods can be called with a variety of call signatures. They include:
 *
 * slice(index) → new_str or nil
 * slice(start, length) → new_str or nil
 * slice(range) → new_str or nil
 * slice(regexp) → new_str or nil
 * slice(regexp, capture) → new_str or nil
 * slice(match_str) → new_str or nil
 */
Value StringObject::ref(Env *env, Value index_obj, Optional<Value> length_arg) {
    // not sure how we'd handle a string that big anyway
    assert(length() < NAT_INT_MAX);

    // First, check if there's a second argument. This is important for the
    // order in which things are attempted to be implicitly converted into
    // integers.
    if (length_arg) {
        auto length_obj = length_arg.value();

        // First, we'll check if the index is a regexp. If it's not and there
        // _is_ a second argument, the index is assumed to be an integer or an
        // object that can be implicitly converted into an integer.
        if (index_obj.is_regexp()) {
            auto regexp = index_obj.as_regexp();
            auto match_result = regexp->match(env, this);

            // The second argument can be either an index into the match data's
            // captures or the name of a group. If it's not a string, make sure
            // we attempt to convert it into an integer _before_ we return nil
            // if there we no match result.
            if (!length_obj.is_string())
                IntegerMethods::convert_to_nat_int_t(env, length_obj);

            // If the match failed, return nil. Note that this must happen after
            // the implicit conversion of the index argument to an integer.
            if (match_result.is_nil())
                return match_result;

            // Otherwise, return the region of the string that was captured
            // indicated by the second argument.
            return match_result.as_match_data()->ref(env, length_obj);
        } else {
            // First, attempt to convert the index object into an integer, and
            // make sure it fits into a fixnum.
            nat_int_t index = IntegerMethods::convert_to_nat_int_t(env, index_obj);

            // If we have a length, then attempt to convert the length object
            // into an integer, and make sure it fits into a fixnum.
            nat_int_t length = IntegerMethods::convert_to_nat_int_t(env, length_obj);
            nat_int_t count = static_cast<nat_int_t>(char_count(env));

            // Now, check that the index is within the bounds of the string. If
            // not, then return nil.
            if (length < 0 || index > count || index + count < 0)
                return Value::nil();

            // Shortcut here before doing anything else to return an empty
            // string if the index is right at the end of the string.
            if (index == count)
                return StringObject::create("", m_encoding);

            // If the index is negative, then we know at this point that it's
            // only negative within one length of the string. So just make it
            // positive here.
            if (index < 0)
                index += count;

            nat_int_t end = index + length > count ? count : index + length;
            return ref_fast_range(env, index, end);
        }
    }

    if (index_obj.is_range()) {
        RangeObject *range = index_obj.as_range();
        auto begin_obj = range->begin();
        auto end_obj = range->end();

        // First, we're going to get the beginning from the range. If it's nil,
        // it's going to be treated as 0. If it's not an integer, it's going to
        // be implicitly converted. Finally, we'll assert that it fits into a
        // fixnum.
        nat_int_t begin;
        if (begin_obj.is_nil()) {
            begin = 0;
        } else {
            begin = IntegerMethods::convert_to_nat_int_t(env, begin_obj);
        }

        // Shortcut here before doing anything else to return an empty
        // string if the index is right at the end of the string.
        auto count = static_cast<nat_int_t>(char_count(env));
        if (begin == count)
            return StringObject::create("", m_encoding);

        // Now, we're going to do some bounds checks on the beginning of the
        // range. If it's too far outside, we'll return nil.
        if (begin + count < 0 || begin > count)
            return Value::nil();

        // Now, if the beginning is negative, we know it's within one length of
        // the string, so we'll add that here to make it a valid positive index.
        if (begin < 0)
            begin += count;

        // Now, we're going to shortcut here if the range is endless since we
        // already have all of the information we need.
        if (end_obj.is_nil())
            return ref_fast_range_endless(env, begin);

        // If it's not endless, then we'll go ahead and grab the ending now by
        // converting to an integer and asserting it fits into a fixnum.
        nat_int_t end = IntegerMethods::convert_to_nat_int_t(env, end_obj);

        // Now, we're going to do some bounds checks on the ending of the range.
        // If it's too negative, we'll return nil.
        if (end + count < 0)
            return StringObject::create("", m_encoding);

        // If the ending is negative, we know it's within one length of the
        // string, so we'll add that here to make it a valid positive index.
        if (end < 0)
            end += count;

        // After we've done the bounds checks and the negative fixes, we can
        // include the fact that it may be inclusive or not.
        if (!range->exclude_end())
            end++;

        // Finally, we can call into our fast range method to get the value.
        return ref_fast_range(env, begin, end);
    } else if (index_obj.is_regexp()) {
        // If the index object is a regular expression, then we'll return the
        // matched substring if there is one. Otherwise, we'll return nil.
        auto regexp = index_obj.as_regexp();
        auto match_result = regexp->match(env, this);

        // If the match failed, return nil.
        if (match_result.is_nil())
            return match_result;

        // Otherwise, return the region of the string that matched.
        return match_result.as_match_data()->to_s(env);
    } else if (index_obj.is_string()) {
        // If the index object is a string, then we return the string if it is
        // found as a substring of this string.
        if (m_string.find(index_obj.as_string()->m_string) != -1)
            return StringObject::create(index_obj.as_string()->m_string, index_obj.as_string()->m_encoding);

        // Otherwise we return nil.
        return Value::nil();
    } else {
        // First, attempt to convert the index object into an integer, and
        // make sure it fits into a fixnum.
        nat_int_t index = IntegerMethods::convert_to_nat_int_t(env, index_obj);
        nat_int_t count = static_cast<nat_int_t>(char_count(env));

        // Now, check that the index is within the bounds of the string. If
        // not, then return nil.
        if (index > count || index + count < 0)
            return Value::nil();

        // If the index is negative, then we know at this point that it's
        // only negative within one length of the string. So just make it
        // positive here.
        if (index < 0)
            index += count;

        if (length_arg) {
            // If we have a length, then attempt to convert the length object
            // into an integer, and make sure it fits into a fixnum.
            nat_int_t length = IntegerMethods::convert_to_nat_int_t(env, length_arg.value());

            // Now, check that the index is within the bounds of the string. If
            // not, then return nil.
            if (length < 0)
                return Value::nil();

            // Shortcut here before doing anything else to return an empty
            // string if the index is right at the end of the string.
            if (index == count)
                return StringObject::create("", m_encoding);

            nat_int_t end = index + length > count ? count : index + length;
            return ref_fast_range(env, index, end);
        }

        // Finally, access the index in the string.
        return ref_fast_index(env, index);
    }
}

/**
 * String#byteslice
 *
 * byteslice(index, length = 1) → string or nil
 * byteslice(range) → string or nil
 */
Value StringObject::byteslice(Env *env, Value index_obj, Optional<Value> length_arg) {
    nat_int_t m_length = static_cast<nat_int_t>(length());

    // not sure how we'd handle a string that big anyway
    assert(m_length < NAT_INT_MAX);

    if (length_arg) {
        auto length_obj = length_arg.value();

        // First, we're going to get the start index of the slice and make sure
        // that it's not right at the end of the string. If it is, we'll just
        // return an empty string.
        nat_int_t index = IntegerMethods::convert_to_nat_int_t(env, index_obj);
        if (index == m_length)
            return StringObject::create("", m_encoding);

        // Next, we're going to get the length that was passed in and make sure
        // that it's not negative. If it is, or the index is too far out of
        // bounds, we'll return nil.
        nat_int_t length = IntegerMethods::convert_to_nat_int_t(env, length_obj);
        nat_int_t ignored;
        if (length < 0 || __builtin_add_overflow(index, m_length, &ignored) || index + m_length < 0 || index > m_length)
            return Value::nil();

        // Next, we'll add the length of the string to the index if it's
        // negative. We know it's within one length of the string because of our
        // previous bounds check. This handles negative indices like -1.
        if (index < 0)
            index += m_length;

        // Finally, we'll determine the length of the substring and create a new
        // string with those bounds.
        nat_int_t s_length = index + length >= m_length ? m_length - index : length;
        return StringObject::create(m_string.substring(index, s_length), m_encoding);
    }

    if (index_obj.is_range()) {
        RangeObject *range = index_obj.as_range();
        auto begin_obj = range->begin();
        auto end_obj = range->end();

        // First, we're going to get the beginning from the range. If it's nil,
        // it's going to be treated as 0. If it's not an integer, it's going to
        // be implicitly converted. Finally, we'll assert that it fits into a
        // fixnum.
        nat_int_t begin;
        if (begin_obj.is_nil()) {
            begin = 0;
        } else {
            begin = IntegerMethods::convert_to_nat_int_t(env, begin_obj);
        }

        // Shortcut here before doing anything else to return an empty
        // string if the index is right at the end of the string.
        if (begin == m_length)
            return StringObject::create("", m_encoding);

        // Now, we're going to do some bounds checks on the beginning of the
        // range. If it's too far outside, we'll return nil.
        if (begin + m_length < 0 || begin >= m_length)
            return Value::nil();

        // Now, if the beginning is negative, we know it's within one length of
        // the string, so we'll add that here to make it a valid positive index.
        if (begin < 0)
            begin += m_length;

        // Now, we're going to shortcut here if the range is endless since we
        // already have all of the information we need.
        if (end_obj.is_nil())
            return StringObject::create(m_string.substring(begin), m_encoding);

        // If it's not endless, then we'll go ahead and grab the ending now by
        // converting to an integer and asserting it fits into a fixnum.
        nat_int_t end = IntegerMethods::convert_to_nat_int_t(env, end_obj);

        // Now, we're going to do some bounds checks on the ending of the range.
        // If it's too negative, we'll return nil.
        if (end + m_length < 0)
            return StringObject::create("", m_encoding);

        // If the ending is negative, we know it's within one length of the
        // string, so we'll add that here to make it a valid positive index.
        if (end < 0)
            end += m_length;

        // After we've done the bounds checks and the negative fixes, we can
        // include the fact that it may be inclusive or not.
        if (!range->exclude_end())
            end++;

        // Make sure we have a valid range here, otherwise return an empty
        // string.
        if (begin > end)
            return StringObject::create("", m_encoding);

        // Finally, we can return the substring.
        if (end >= m_length) {
            return StringObject::create(m_string.substring(begin), m_encoding);
        } else {
            return StringObject::create(m_string.substring(begin, end - begin), m_encoding);
        }
    }

    // First, attempt to convert the index object into an integer, and
    // make sure it fits into a fixnum.
    nat_int_t index = IntegerMethods::convert_to_nat_int_t(env, index_obj);

    // Now, check that the index is within the bounds of the string. If
    // not, then return nil.
    if (index >= m_length || index + m_length < 0)
        return Value::nil();

    // If the index is negative, then we know at this point that it's
    // only negative within one length of the string. So just make it
    // positive here.
    if (index < 0)
        index += m_length;

    // Finally, access the index in the string.
    return StringObject::create(m_string.at(index), m_encoding);
}

/**
 * String#bytesplice
 *
 * bytesplice(index, length, str) → string
 * bytesplice(index, length, str, str_index, str_length) → string
 * bytesplice(range, str) → string
 * bytesplice(range, str, str_range) → string
 */
Value StringObject::bytesplice(Env *env, Args &&args) {
    assert_not_frozen(env);
    m_validity = Validity::Unknown;

    nat_int_t m_length = static_cast<nat_int_t>(length());
    assert(m_length < NAT_INT_MAX); // not sure how we'd handle a string that big anyway

    auto index_and_length_from_range = [&](String &str, RangeObject *range) {
        auto str_length = static_cast<nat_int_t>(str.length());

        auto index = range->begin().integer();

        // Handle negative start index.
        if (index < -str_length)
            env->raise("RangeError", "{} out of range", range->inspected(env));
        if (index < 0)
            index = str_length + index;

        // Handle index past end of string.
        if (index > str_length)
            env->raise("RangeError", "{} out of range", range->inspected(env));

        // Handle negative end index.
        auto end = range->end().integer();
        if (end < 0)
            end = str_length + end;

        // Calculate the length.
        Integer length;
        if (range->exclude_end())
            length = end - index;
        else
            length = end - index + 1;

        // Don't let the length be negative.
        if (length < 0)
            length = 0;

        // If the length is longer than the string, truncate it.
        if (length - index > str_length)
            length = str_length - index;

        return std::pair<nat_int_t, nat_int_t> { index.to_nat_int_t(), length.to_nat_int_t() };
    };

    nat_int_t index;
    nat_int_t length;
    StringObject *str = nullptr;
    RangeObject *str_range = nullptr;

    if (args.size() == 2 || (args.size() == 3 && args[0].is_range())) {
        // bytesplice(range, str)
        // bytesplice(range, str, str_range)

        if (!args[0].is_range())
            env->raise("TypeError", "wrong argument type {} (expected Range)", args[0].klass()->inspect_module());

        auto range = args[0].as_range();
        std::tie(index, length) = index_and_length_from_range(m_string, range);

        str = args[1].as_string_or_raise(env);

        if (args.size() == 3) {
            // bytesplice(range, str, str_range)

            auto str_actual_length = static_cast<nat_int_t>(str->length());
            str_range = args[2].as_range_or_raise(env);
            if (str_range->begin().integer() < -str_actual_length)
                env->raise("RangeError", "{} out of range", str_range->inspected(env));
        }

    } else if (args.size() == 3 || args.size() == 5) {
        // bytesplice(index, length, str)
        // bytesplice(index, length, str, str_index, str_length)

        index = args[0].integer_or_raise(env).to_nat_int_t();
        if (index < -m_length || index > m_length)
            env->raise("IndexError", "index {} out of string", index);

        if (index < 0)
            index = m_length + index;

        length = args[1].integer_or_raise(env).to_nat_int_t();
        if (length < 0)
            env->raise("IndexError", "negative length {}", length);

        str = args[2].as_string_or_raise(env);

        if (args.size() == 5) {
            // bytesplice(index, length, str, str_index, str_length)

            auto str_actual_length = static_cast<nat_int_t>(str->length());

            auto str_index = args[3].integer_or_raise(env).to_nat_int_t();
            if (str_index < -str_actual_length || str_index > str_actual_length)
                env->raise("IndexError", "index {} out of string", str_index);
            if (str_index < 0)
                str_index = str_actual_length + str_index;

            auto str_length = args[4].integer_or_raise(env).to_nat_int_t();
            if (str_length < 0)
                env->raise("IndexError", "negative length {}", str_length);

            str_range = RangeObject::create(env, Value::integer(str_index), Value::integer(str_index + str_length), true);
        }

    } else {
        env->raise("ArgumentError", "wrong number of arguments (given {}, expected 2, 3, or 5)", args.size());
    }

    auto substr = [&](String &string, EncodingObject *encoding, nat_int_t begin, nat_int_t length) {
        auto string_length = (nat_int_t)string.length();

        if (begin <= string_length) {
            if (!encoding->is_valid_codepoint_boundary(string, begin))
                env->raise("IndexError", "offset {} does not land on character boundary", begin);

            if (length > 0 && !encoding->is_valid_codepoint_boundary(string, begin + length))
                env->raise("IndexError", "offset {} does not land on character boundary", begin + length);
        }

        if (length == 0 || begin >= string_length)
            return String {};

        return string.substring(begin, length);
    };

    auto replacement = str->string();
    if (str_range) {
        auto [str_index, str_length] = index_and_length_from_range(replacement, str_range);
        replacement = substr(replacement, str->encoding(), str_index, str_length);
    }

    if (str) {
        auto compatible_encoding = EncodingObject::compatible(this, str);
        if (!compatible_encoding)
            m_encoding->raise_compatibility_error(env, str->encoding());
        m_encoding = compatible_encoding;
    }

    auto before = substr(m_string, m_encoding.ptr(), 0, index);
    auto after = substr(m_string, m_encoding.ptr(), index + length, m_length - index - length);
    m_string = String::format("{}{}{}", before, replacement, after);

    return this;
}

Value StringObject::slice_in_place(Env *env, Value index_obj, Optional<Value> length_obj) {
    assert_not_frozen(env);

    // not sure how we'd handle a string that big anyway
    assert(length() < NAT_INT_MAX);

    if (index_obj.is_range()) {
        RangeObject *range = index_obj.as_range();
        auto begin_obj = range->begin();
        auto end_obj = range->end();

        // First, we're going to get the beginning from the range. If it's nil,
        // it's going to be treated as 0. If it's not an integer, it's going to
        // be implicitly converted.
        nat_int_t begin;
        if (begin_obj.is_nil()) {
            begin = 0;
        } else {
            begin = IntegerMethods::convert_to_nat_int_t(env, begin_obj);
        }

        // Shortcut here before doing anything else to return an empty
        // string if the index is right at the end of the string.
        auto count = static_cast<nat_int_t>(char_count(env));
        if (begin == count)
            return StringObject::create("", m_encoding);

        // Now, we're going to do some bounds checks on the beginning of the
        // range. If it's too far outside, we'll return nil.
        if (begin + count < 0 || begin > count)
            return Value::nil();

        // Now, if the beginning is negative, we know it's within one length of
        // the string, so we'll add that here to make it a valid positive index.
        if (begin < 0)
            begin += count;

        // Now we're going to convert the end into a count that we can use.
        nat_int_t end;
        if (end_obj.is_nil()) {
            end = count;
        } else {
            end = IntegerMethods::convert_to_nat_int_t(env, end_obj);
        }

        // Now, we're going to do some bounds checks on the ending of the range.
        // If it's too negative, we'll return an empty string.
        if (end + count < 0)
            return StringObject::create("", m_encoding);

        // If the ending is negative, we know it's within one length of the
        // string, so we'll add that here to make it a valid positive index.
        if (end < 0)
            end += count;

        // After we've done the bounds checks and the negative fixes, we can
        // include the fact that it may be inclusive or not.
        if (!end_obj.is_nil() && !range->exclude_end())
            end++;

        // Finally, we'll delegate over to the ref_slice_range_in_place
        // function.
        return ref_slice_range_in_place(begin, end);
    } else if (index_obj.is_regexp()) {
        // If the index object is a regular expression, then we match against
        // the regular expression and delete the matched string if it exists.
        auto regexp = index_obj.as_regexp();
        auto match_result = regexp->match(env, this);
        int capture = 0;

        // The second argument can be either an index into the match data's
        // captures or the name of a group. If it's not a string, make sure
        // we attempt to convert it into an integer _before_ we return nil
        // if there we no match result.
        if (length_obj && !length_obj->is_string())
            capture = IntegerMethods::convert_to_nat_int_t(env, length_obj.value());

        // If the match failed, return nil. Note that this must happen after
        // the implicit conversion of the index argument to an integer.
        if (match_result.is_nil())
            return match_result;

        // Handle out of bounds checks for the capture index.
        int captures = match_result.as_match_data()->size();
        if (capture + captures <= 0 || capture >= captures)
            return Value::nil();

        // Handle negative capture indices if necessary here.
        if (capture < 0)
            capture += captures;

        // Check if there was a captured segment for the requested capture. If
        // there wasn't return nil.
        ssize_t start_byte_index = match_result.as_match_data()->beg_byte_index(capture);
        ssize_t end_byte_index = match_result.as_match_data()->end_byte_index(capture);
        if (start_byte_index == -1 || end_byte_index == -1)
            return Value::nil();

        // Clone out the matched string for our result first before we mutate
        // the source string.
        ssize_t matched_length = end_byte_index - start_byte_index;
        Value result = StringObject::create(&m_string[start_byte_index], static_cast<size_t>(matched_length), m_encoding);

        if (matched_length != 0) {
            // Make sure we back up the match data's source string, since we're
            // going to be modifying the string that its pointing to. This means
            // that $~ should not be impacted by this mutation.
            match_result.as_match_data()->dup_string(env);

            ssize_t byte_length = static_cast<ssize_t>(length());
            memmove(&m_string[start_byte_index], &m_string[end_byte_index], byte_length - end_byte_index);
            m_string.truncate(byte_length - matched_length);
        }

        return result;
    } else if (index_obj.is_string()) {
        // If the index object is a string, then we return the string if it is
        // found as a substring of this string.
        auto start_byte_index = m_string.find(index_obj.as_string()->m_string);

        // If the value wasn't found, we return nil.
        if (start_byte_index == -1)
            return Value::nil();

        // Otherwise, we remove the string and slice it out of the source.
        auto byte_length = length();
        auto end_byte_index = start_byte_index + index_obj.as_string()->length();

        memmove(&m_string[start_byte_index], &m_string[end_byte_index], byte_length - end_byte_index);
        m_string.truncate(byte_length - end_byte_index + start_byte_index);

        return StringObject::create(index_obj.as_string()->m_string, index_obj.as_string()->m_encoding);
    } else {
        // First, attempt to convert the index object into an integer, and
        // make sure it fits into a fixnum.
        nat_int_t index = IntegerMethods::convert_to_nat_int_t(env, index_obj);
        nat_int_t count = static_cast<nat_int_t>(char_count(env));

        if (length_obj) {
            // First, convert the length to an integer.
            nat_int_t length = IntegerMethods::convert_to_nat_int_t(env, length_obj.value());

            // Now, check that the index is within the bounds of the string. If
            // not, then return nil.
            if (length < 0 || index >= count || index + count < 0)
                return Value::nil();

            // Shortcut here before doing anything else to return an empty
            // string if the index is right at the end of the string.
            if (index == count || length == 0)
                return StringObject::create("", m_encoding);

            // If the index is negative, then we know at this point that it's
            // only negative within one length of the string. So just make it
            // positive here.
            if (index < 0)
                index += count;

            nat_int_t end = index + length > count ? count : index + length;
            return ref_slice_range_in_place(index, end);
        }

        // Now, check that the index is within the bounds of the string. If
        // not, then return nil.
        if (index >= count || index + count < 0)
            return Value::nil();

        // If the index is negative, then we know at this point that it's
        // only negative within one length of the string. So just make it
        // positive here.
        if (index < 0)
            index += count;

        // We're going to keep track of a moving window starting at the
        // beginning of the string. The prev_byte_index will point to the start
        // of the last character we read, and the next_byte_index will point to
        // the end of the last character we read.
        size_t prev_byte_index = 0;
        size_t next_byte_index = 0;
        size_t char_index = 0;
        size_t byte_length = length();
        StringView c;

        do {
            prev_byte_index = next_byte_index;
            c = next_char(&next_byte_index);
            if (!c.is_empty() && char_index == (size_t)index)
                break;
            char_index++;
        } while (!c.is_empty());

        Value result = StringObject::create(c.clone(), m_encoding);
        memmove(&m_string[prev_byte_index], &m_string[prev_byte_index + 1], byte_length - prev_byte_index);
        m_string.truncate(byte_length - 1);
        return result;
    }
}

Value StringObject::ref_slice_range_in_place(size_t begin, size_t end) {
    // We're going to keep track of a moving window starting at the
    // beginning of the string. The prev_byte_index will point to the start
    // of the last character we read, and the next_byte_index will point to
    // the end of the last character we read.
    size_t prev_byte_index = 0;
    size_t next_byte_index = 0;
    size_t start_byte_index = 0;
    size_t char_index = 0;
    size_t byte_length = m_string.length();
    String result;
    StringView c;

    // This loop's responsibility is to advance the prev_byte_index and
    // start_byte_index to the correct point that we can use them to slice
    // and truncate the string.
    do {
        prev_byte_index = next_byte_index;
        c = next_char(&next_byte_index);

        if (!c.is_empty()) {
            if (char_index >= (size_t)end) {
                break;
            } else if (char_index >= (size_t)begin) {
                if (char_index == (size_t)begin)
                    start_byte_index = prev_byte_index;
                result.append(c.clone());
            }
        }
        char_index++;
    } while (!c.is_empty());

    memmove(&m_string[0] + start_byte_index, &m_string[0] + prev_byte_index, byte_length - prev_byte_index);
    m_string.truncate(byte_length - prev_byte_index + start_byte_index);
    return StringObject::create(result, m_encoding);
}

Value StringObject::ref_fast_index(Env *env, size_t index) const {
    size_t byte_index = 0;
    size_t char_index = 0;
    StringView c;
    do {
        c = next_char(&byte_index);
        if (!c.is_empty() && char_index == (size_t)index)
            return StringObject::create(c, m_encoding);
        char_index++;
    } while (!c.is_empty());
    return Value::nil();
}

Value StringObject::ref_fast_range(Env *env, size_t begin, size_t end) const {
    if (m_encoding->is_single_byte_encoding()) {
        if (begin >= bytesize())
            return Value::nil();
        if (end > bytesize())
            end = bytesize();
        auto length = end - begin;
        return StringObject::create(m_string.substring(begin, length), m_encoding);
    }

    size_t byte_index = 0;
    size_t char_index = 0;
    String result;
    StringView c;
    bool char_added = false;
    do {
        c = next_char(&byte_index);
        if (!c.is_empty()) {
            if (char_index >= (size_t)end)
                return StringObject::create(result, m_encoding);
            else if (char_index >= (size_t)begin) {
                char_added = true;
                result.append(c.clone());
            }
        }
        char_index++;
    } while (!c.is_empty());
    if (char_index > (size_t)begin || char_added)
        return StringObject::create(result, m_encoding);
    return Value::nil();
}

Value StringObject::ref_fast_range_endless(Env *env, size_t begin) const {
    if (m_encoding->is_single_byte_encoding()) {
        if (begin >= bytesize())
            return Value::nil();
        auto length = bytesize() - begin;
        return StringObject::create(m_string.substring(begin, length), m_encoding);
    }

    size_t byte_index = 0;
    size_t char_index = 0;
    String result;
    if (char_index < begin) {
        StringView c = next_char(&byte_index);
        char_index++;
        while (!c.is_empty()) {
            if (char_index >= begin)
                break;
            c = next_char(&byte_index);
            char_index++;
        }
    }
    if (char_index < begin)
        return Value::nil();
    for (; byte_index < m_string.length(); byte_index++)
        result.append_char(m_string[byte_index]);
    return StringObject::create(result, m_encoding);
}

size_t StringObject::byte_index_to_char_index(ArrayObject *chars, size_t byte_index) {
    size_t char_index = 0;
    size_t current_byte_index = 0;
    for (auto character : *chars) {
        current_byte_index += character.as_string()->length();
        if (current_byte_index > byte_index)
            break;
        ++char_index;
    }
    return char_index;
}

// For String#insert, -1 means *after* the last character.
// For any method looking at the characters, -1 means to include the last character.
ssize_t StringObject::char_index_to_byte_index(ssize_t char_index, bool for_insert) const {
    if (char_index < 0) {
        size_t byte_index = bytesize();
        ssize_t current_char_index = for_insert ? -1 : 0;
        TM::StringView view;
        while (char_index < current_char_index) {
            if (byte_index == 0)
                return -1;
            view = prev_char(&byte_index);
            current_char_index--;
        }
        return byte_index;
    }

    if (m_encoding->is_single_byte_encoding())
        return char_index;

    size_t current_byte_index = 0;
    size_t current_char_index = 0;
    TM::StringView view;
    while (static_cast<size_t>(char_index) > current_char_index) {
        view = next_char(&current_byte_index);
        current_char_index++;
        if (view.is_empty()) return -1;
    }
    return current_byte_index;
}

ssize_t StringObject::byte_index_to_char_index(size_t byte_index) const {
    if (m_encoding->is_single_byte_encoding())
        return byte_index;

    size_t current_byte_index = 0;
    size_t current_char_index = 0;
    TM::StringView view;
    while (byte_index > current_byte_index) {
        view = next_char(&current_byte_index);
        current_char_index++;
        if (view.is_empty()) return -1;
    }
    return current_char_index;
}

Value StringObject::refeq(Env *env, Value arg1, Optional<Value> arg2, Optional<Value> value) {
    assert_not_frozen(env);

    if (!value) {
        value = arg2;
        arg2 = Optional<Value> {};
    }

    auto chars = this->chars(env).as_array();
    auto process_begin = [chars, env](nat_int_t begin) -> nat_int_t {
        nat_int_t start = begin;
        if (begin < 0)
            start += chars->size();

        if (start < 0 || start > (nat_int_t)chars->size())
            env->raise("IndexError", "index {} out of string", begin);

        return start;
    };

    auto get_end_by_length = [env](nat_int_t begin, Optional<Value> length_argument) -> nat_int_t {
        if (length_argument) {
            auto length = IntegerMethods::convert_to_nat_int_t(env, length_argument.value());
            if (length < 0)
                env->raise("IndexError", "negative length {}", length);
            return begin + length;
        } else {
            return begin + 1;
        }
    };

    nat_int_t begin;
    nat_int_t end = -1;
    nat_int_t expand_length = 0;
    if (arg1.is_integer()) {
        begin = process_begin(arg1.integer().to_nat_int_t());
        end = get_end_by_length(begin, arg2);
    } else if (arg1.is_range()) {
        assert(!arg2);
        auto range = arg1.as_range();
        begin = IntegerMethods::convert_to_nat_int_t(env, range->begin());

        // raises a RangeError if Range begin is greater than String size
        if (::abs(begin) >= (nat_int_t)chars->size())
            env->raise("RangeError", "{} out of range", arg1.inspected(env));

        // process the begin later to eventually raise the error above
        begin = process_begin(begin);

        end = IntegerMethods::convert_to_nat_int_t(env, range->end());

        // treats a negative out-of-range Range end as a zero count
        if (end < 0 && -end >= (nat_int_t)chars->size()) {
            end = begin;
        } else {
            if (end < 0)
                end += chars->size();

            if (!range->exclude_end())
                ++end;
        }
    } else if (arg1.is_regexp()) {
        auto regexp = arg1.as_regexp();
        auto match_result_value = regexp->match(env, this);
        if (match_result_value.is_nil())
            env->raise("IndexError", "regexp not matched");
        auto match_result = match_result_value.as_match_data();

        nat_int_t match_index_argument = 0;
        if (arg2)
            match_index_argument = IntegerMethods::convert_to_nat_int_t(env, arg2.value());

        if (::abs(match_index_argument) >= (nat_int_t)match_result->size())
            env->raise("IndexError", "index {} out of regexp", match_index_argument);

        nat_int_t match_index = match_index_argument;
        if (match_index_argument < 0)
            match_index += match_result->size();

        auto offset = match_result->offset(env, Value::integer(match_index)).as_array();
        if (offset->at(0).is_nil())
            env->raise("IndexError", "regexp group {} not matched", match_index);

        begin = IntegerMethods::convert_to_nat_int_t(env, offset->at(0));
        end = IntegerMethods::convert_to_nat_int_t(env, offset->at(1));
    } else if (arg1.is_string()) {
        assert(!arg2);
        auto query = arg1.as_string()->string();
        begin = m_string.find(query);
        if (begin == -1)
            env->raise("IndexError", "string not matched");
        begin = byte_index_to_char_index(chars, (size_t)begin);
        end = begin + arg1.as_string()->chars(env).as_array()->size();
    } else {
        begin = process_begin(IntegerMethods::convert_to_nat_int_t(env, arg1));
        end = get_end_by_length(begin, arg2);
    }

    nat_int_t chars_to_be_removed = end - begin;
    if (end > (nat_int_t)chars->size())
        chars_to_be_removed = chars->size() - begin;

    auto string = value->to_str(env);
    assert_compatible_string_and_update_encoding(env, string);
    auto arg_chars = string->chars(env).as_array();
    size_t new_length = arg_chars->size() + (chars->size() - chars_to_be_removed);

    StringObject result;
    for (size_t i = 0; i < new_length; ++i) {
        if (i < (size_t)begin)
            result.append((*chars)[i]);
        else if (i - begin < arg_chars->size())
            result.append((*arg_chars)[i - begin]);
        else
            result.append((*chars)[i - arg_chars->size() + (end - begin)]);
    }
    m_string = result.string();

    return value.value();
}

static std::pair<EncodingObject *, bool> negotiate_result_encoding(Env *env, std::pair<EncodingObject *, bool> state, EncodingObject *piece_enc, bool piece_ascii_only) {
    auto [enc, ascii_only] = state;
    auto negotiated = EncodingObject::compatible(enc, ascii_only, piece_enc, piece_ascii_only);
    if (!negotiated)
        enc->raise_compatibility_error(env, piece_enc);
    return { negotiated, ascii_only && piece_ascii_only };
}

Value StringObject::sub(Env *env, Value find, Optional<Value> replacement_value, Block *block) {
    if (!block && !replacement_value)
        env->raise("ArgumentError", "wrong number of arguments (given 1, expected 2)");

    if (find.is_string() || find.respond_to(env, "to_str"_s)) {
        const auto pattern = RegexpObject::quote(env, find.to_str(env)).as_string()->string();
        const int options = 0;
        find = RegexpObject::create(env, pattern, options);
    }
    if (!find.is_regexp())
        env->raise("TypeError", "wrong argument type {} (expected Regexp)", find.klass()->inspect_module());

    MatchDataObject *match;
    StringObject *expanded_replacement = nullptr;
    String out;
    std::pair<EncodingObject *, bool> result { m_encoding.ptr(), true };

    regexp_sub(env, out, this, find.as_regexp(), replacement_value, &match, &expanded_replacement, 0, block);

    size_t prefix_end = match ? (size_t)match->beg_byte_index(0) : m_string.size();
    if (prefix_end > 0)
        result = negotiate_result_encoding(env, result, m_encoding.ptr(), m_string.is_ascii_only(0, prefix_end));
    if (expanded_replacement)
        result = negotiate_result_encoding(env, result, expanded_replacement->encoding(), expanded_replacement->is_ascii_only());

    if (match) {
        auto byte_index = match->end_byte_index(0);
        if (byte_index >= 0 && (size_t)byte_index < m_string.size()) {
            auto tail_len = m_string.size() - byte_index;
            result = negotiate_result_encoding(env, result, m_encoding.ptr(), m_string.is_ascii_only(byte_index, tail_len));
            out.append(m_string.substring(byte_index));
        }
    }

    return StringObject::create(out, result.first);
}

Value StringObject::sub_in_place(Env *env, Value find, Optional<Value> replacement_value, Block *block) {
    assert_not_frozen(env);

    auto replacement = sub(env, find, replacement_value, block).as_string()->string();
    if (m_string == replacement)
        return Value::nil();

    m_string = replacement;
    return this;
}

Value StringObject::gsub(Env *env, Value find, Optional<Value> replacement_value, Block *block) {
    if (!replacement_value && !block)
        env->raise("NotImplementedError", "Enumerator reply in String#gsub");

    if (find.is_string() || find.respond_to(env, "to_str"_s)) {
        const auto pattern = RegexpObject::quote(env, find.to_str(env)).as_string()->string();
        const int options = 0;
        find = RegexpObject::create(env, pattern, options);
    }
    if (!find.is_regexp())
        env->raise("TypeError", "wrong argument type {} (expected Regexp)", find.klass()->inspect_module());

    MatchDataObject *match = nullptr;
    MatchDataObject *last_match = nullptr;
    StringObject *expanded_replacement = nullptr;
    size_t byte_index = 0;
    String out;
    std::pair<EncodingObject *, bool> result { m_encoding.ptr(), true };

    do {
        match = nullptr;
        expanded_replacement = nullptr;
        size_t prefix_start = byte_index;
        this->regexp_sub(env, out, this, find.as_regexp(), replacement_value, &match, &expanded_replacement, byte_index, block);

        size_t prefix_end = match ? (size_t)match->beg_byte_index(0) : m_string.size();
        if (prefix_start < prefix_end)
            result = negotiate_result_encoding(env, result, m_encoding.ptr(), m_string.is_ascii_only(prefix_start, prefix_end - prefix_start));
        if (expanded_replacement)
            result = negotiate_result_encoding(env, result, expanded_replacement->encoding(), expanded_replacement->is_ascii_only());

        if (match) {
            last_match = match;
            byte_index = match->end_byte_index(0);
            if (match->is_empty()) {
                if (byte_index < m_string.size()) {
                    auto peeked = peek_char(byte_index);
                    result = negotiate_result_encoding(env, result, m_encoding.ptr(), m_string.is_ascii_only(byte_index, peeked.size()));
                    out += peeked;
                }
                // The match was empty, and running it again with the same byte_index would cause an infinite loop.
                // So we increment ahead one character, and run the match again.
                if (byte_index < m_string.size())
                    next_char(&byte_index);
                else
                    // When the end of the string is reached, increment ahead one byte
                    byte_index++;
            }
        }
    } while (match);

    env->caller()->set_last_match(last_match);

    return StringObject::create(out, result.first);
}

Value StringObject::gsub_in_place(Env *env, Value find, Optional<Value> replacement_value, Block *block) {
    assert_not_frozen(env);

    auto replacement = gsub(env, find, replacement_value, block).as_string();
    if (m_encoding == replacement->encoding() && m_string == replacement->string())
        return Value::nil();

    m_string = replacement->string();
    m_encoding = replacement->encoding();
    return this;
}

Value StringObject::getbyte(Env *env, Value index_obj) const {
    nat_int_t index = IntegerMethods::convert_to_nat_int_t(env, index_obj);
    nat_int_t length = static_cast<nat_int_t>(m_string.length());

    if (index < 0) {
        index += length;
    }

    if (index < 0) {
        return Value::nil();
    }

    if (index >= length) {
        return Value::nil();
    }

    unsigned char byte = m_string[index];
    return Integer(byte);
}

void StringObject::regexp_sub(Env *env, TM::String &out, StringObject *orig_string, RegexpObject *find, Optional<Value> replacement_arg, MatchDataObject **match, StringObject **expanded_replacement, size_t byte_index, Block *block) {
    HashObject *replacement_hash = nullptr;
    StringObject *replacement_str = nullptr;
    if (replacement_arg) {
        if (replacement_arg->is_hash()) {
            replacement_hash = replacement_arg->as_hash();
        } else {
            replacement_str = replacement_arg->to_str(env);
        }
        block = nullptr;
    }

    Value match_result = find->match_at_byte_offset(env, orig_string, byte_index);
    if (match_result == Value::nil()) {
        *match = nullptr;
        // append rest of the unmatched bytes to the string
        if (byte_index < orig_string->bytesize())
            out.append(orig_string->string().substring(byte_index));
        return;
    }

    *match = match_result.as_match_data();
    nat_int_t index = (*match)->beg_byte_index(0);

    // unchanged bytes from original string up until match index
    if (byte_index < orig_string->bytesize())
        out.append(orig_string->string().substring(byte_index, index - byte_index));

    if (block) {
        auto string = (*match)->to_s(env);
        Value args[1] = { string };
        Value replacement_from_block = block->run(env, Args(1, args), nullptr);

        *expanded_replacement = replacement_from_block.to_s(env);
        out.append((*expanded_replacement)->string());

        return;
    }

    if (replacement_hash && match) {
        out.append(replacement_hash->ref(env, (*match)->group(0)).to_s(env)->string());
    } else if (replacement_str) {
        *expanded_replacement = expand_backrefs(env, replacement_str, *match);
        out.append((*expanded_replacement)->string());
    }

    return;
}

StringObject *StringObject::expand_backrefs(Env *env, StringObject *str, MatchDataObject *match) {
    const char *c_str = str->c_str();
    size_t len = strlen(c_str);
    StringObject *expanded = StringObject::create("");
    for (size_t i = 0; i < len; i++) {
        auto c = c_str[i];
        switch (c) {
        case '\\':
            if (i == len - 1) {
                expanded->append_char('\\');
                break;
            }
            c = c_str[++i];
            switch (c) {
            case '0':
            case '1':
            case '2':
            case '3':
            case '4':
            case '5':
            case '6':
            case '7':
            case '8':
            case '9': {
                int num = c - 48;
                auto val = match->group(num);
                if (val.is_string())
                    expanded->append(val.as_string());
                break;
            }
            case '\\':
                expanded->append_char(c);
                break;
            case '&':
                expanded->append(match->group(0));
                break;
            case '`':
                expanded->append(match->pre_match(env));
                break;
            case '\'':
                expanded->append(match->post_match(env));
                break;
            case '+': {
                auto captures = match->captures(env).to_ary(env)->compact(env).to_ary(env);
                if (!captures->is_empty())
                    expanded->append(captures->last());
                break;
            }
            // TODO: there are other back references we need to handle, e.g. \k
            case 'k':
                expanded->append(String::format("<unhandled backref: {}>", c));
                break;
            default:
                expanded->append_char('\\');
                expanded->append_char(c);
                break;
            }
            break;
        default:
            expanded->append_char(c);
        }
    }
    return expanded;
}

Value StringObject::to_c(Env *env) {
    assert_ascii_compatible_encoding(env);
    return KernelModule::Complex(env, this, false, true);
}

Value StringObject::to_f(Env *env) const {
    assert_ascii_compatible_encoding(env);
    return NumberParser::string_to_f(this);
}

Value StringObject::to_i(Env *env, Optional<Value> base_obj) const {
    assert_ascii_compatible_encoding(env);
    int base = 10;
    if (base_obj) {
        base = base_obj->to_int(env).to_nat_int_t();
        if (base < 0 || base == 1 || base > 36) {
            env->raise("ArgumentError", "invalid radix {}", base);
        }
    }
    return convert_integer(base, 10);
}

Value StringObject::to_r(Env *env) const {
    assert_ascii_compatible_encoding(env);
    size_t idx = 0;
    String numerator_digits;
    String denominator_digits;
    nat_int_t denominator = 1;

    // ignore leading whitespace
    while (idx < m_string.size() && is_ascii_space(m_string.at(idx)))
        idx++;

    // optional hyphen
    if (idx < m_string.size() && m_string.at(idx) == '-') {
        numerator_digits.append_char('-');
        idx++;
    } else if (idx < m_string.size() && m_string.at(idx) == '+') {
        idx++;
    }

    // numerator digits
    for (; idx < m_string.size(); ++idx) {
        auto c = m_string[idx];
        if (is_ascii_digit(c)) {
            numerator_digits.append_char(c);
        } else if (c == '_') {
            // ignore underscores between digits
        } else {
            break;
        }
    }

    // optional decimal point and fractional digits
    if (idx < m_string.size() && m_string.at(idx) == '.') {
        idx++;
        while (idx < m_string.size() && is_ascii_digit(m_string.at(idx))) {
            numerator_digits.append_char(m_string.at(idx));
            denominator = denominator * 10;
            idx++;
        }
    }

    // optional slash and denominator digits
    if (idx < m_string.size() && m_string.at(idx) == '/') {
        idx++;
        while (idx < m_string.size() && is_ascii_digit(m_string.at(idx))) {
            denominator_digits.append_char(m_string.at(idx));
            idx++;
        }
    }

    nat_int_t numerator = strtoll(numerator_digits.c_str(), nullptr, 10);
    if (!denominator_digits.is_empty()) {
        denominator = denominator * strtoll(denominator_digits.c_str(), nullptr, 10);
    }
    return RationalObject::create(env, numerator, denominator);
}

Value StringObject::undump(Env *env) const {
    assert_ascii_compatible_encoding(env);
    if (!is_ascii_only())
        env->raise("RuntimeError", "non-ASCII character detected");
    auto error = [&env]() {
        env->raise("RuntimeError", "invalid dumped string; not wrapped with '\"' nor '\"...\".force_encoding(\"...\")' form");
    };
    auto it = begin();
    if (it == end() || *it != '"')
        error();
    it++;
    String result;
    while (it != end() && *it != '"') {
        auto c = *it++;
        if (c == '\\') {
            if (it == end())
                error();
            c = *it++;
            if (c == 'a') {
                result.append("\a");
            } else if (c == 'b') {
                result.append("\b");
            } else if (c == 't') {
                result.append("\t");
            } else if (c == 'n') {
                result.append("\n");
            } else if (c == 'v') {
                result.append("\v");
            } else if (c == 'f') {
                result.append("\f");
            } else if (c == 'r') {
                result.append("\r");
            } else if (c == 'e') {
                result.append("\e");
            } else if (c == '"') {
                result.append("\"");
            } else if (c == '\\') {
                result.append("\\");
            } else if (c == '#') {
                if (it == end())
                    error();
                c = *it++;
                if (c == '$' || c == '@' || c == '{') {
                    result.append("#");
                    result.append(c);
                } else {
                    result.append("\\#");
                    result.append(c);
                }
            } else if (c == 'u') {
                if (it == end())
                    env->raise("RuntimeError", "invalid Unicode escape");

                auto utf8 = EncodingObject::get(Encoding::UTF_8);

                if (*it == '{') {
                    it++;
                    bool closed = false;

                    while (it != end() && (*it)[0] != '"') {
                        if ((*it)[0] == '}') {
                            it++;
                            closed = true;
                            break;
                        }
                        if ((*it)[0] == ' ') {
                            it++;
                            continue;
                        }

                        size_t hex_start = (*it).offset();
                        while (it != end() && (*it)[0] != '}' && (*it)[0] != ' ' && (*it)[0] != '"')
                            it++;

                        size_t hex_len = (it != end() ? (*it).offset() : bytesize()) - hex_start;
                        if (hex_len == 0 || hex_len > 6)
                            env->raise("RuntimeError", "invalid Unicode escape");

                        char hex_buf[7] = {};
                        memcpy(hex_buf, c_str() + hex_start, hex_len);
                        auto codepoint = std::strtoul(hex_buf, nullptr, 16);
                        if (codepoint > 0x10ffff)
                            env->raise("RuntimeError", "invalid Unicode codepoint (too large)");
                        if (codepoint >= 0xd800 && codepoint <= 0xdfff)
                            env->raise("RuntimeError", "invalid Unicode codepoint");

                        result.append(utf8->encode_codepoint(codepoint));
                    }

                    if (!closed)
                        env->raise("RuntimeError", "invalid Unicode escape");
                } else {
                    size_t hex_start = (*it).offset();
                    for (int idx = 0; idx < 4; idx++) {
                        if (it == end())
                            env->raise("RuntimeError", "invalid Unicode escape");
                        it++;
                    }

                    char hex_buf[5] = {};
                    memcpy(hex_buf, c_str() + hex_start, 4);
                    auto codepoint = std::strtoul(hex_buf, nullptr, 16);
                    if (codepoint >= 0xd800 && codepoint <= 0xdfff)
                        env->raise("RuntimeError", "invalid Unicode codepoint");

                    result.append(utf8->encode_codepoint(codepoint));
                }
            } else if (c == 'x') {
                if (it == end())
                    env->raise("RuntimeError", "invalid hex escape");
                auto c1 = *it++;
                if (c1.length() != 1 || !is_ascii_xdigit(static_cast<unsigned char>(c1[0])))
                    env->raise("RuntimeError", "invalid hex escape");
                if (it == end())
                    env->raise("RuntimeError", "invalid hex escape");
                auto c2 = *it++;
                if (c2.length() != 1 || !is_ascii_xdigit(static_cast<unsigned char>(c2[0])))
                    env->raise("RuntimeError", "invalid hex escape");
                const char hex[] = { c1[0], c2[0], 0 };
                result.append_char(static_cast<char>(std::strtol(hex, nullptr, 0x10)));
            } else {
                result.append("\\");
                result.append(c);
            }
        } else if (c == '\0') {
            env->raise("RuntimeError", "string contains null byte");
        } else {
            result.append(c);
        }
    }

    if (it == end() || *it != '"')
        env->raise("RuntimeError", "unterminated dumped string");

    it++;
    auto result_encoding = m_encoding;

    if (it != end()) {
        size_t suffix_start = (*it).offset();
        const char *suffix = c_str() + suffix_start;
        size_t suffix_len = bytesize() - suffix_start;

        if (suffix_len >= 4 && memcmp(suffix, ".dup", 4) == 0) {
            suffix += 4;
            suffix_len -= 4;
        }

        const char *fe = ".force_encoding(\"";
        auto fe_len = strlen(fe);
        if (suffix_len < fe_len + 2 || memcmp(suffix, fe, fe_len) != 0)
            error();

        auto encname_ptr = suffix + fe_len;
        auto encname_end = static_cast<const char *>(memchr(encname_ptr, '"', suffix_len - fe_len));
        if (!encname_end || encname_end + 2 != suffix + suffix_len || encname_end[1] != ')')
            error();

        auto encname = String(encname_ptr, encname_end - encname_ptr);
        auto enc = EncodingObject::find_encoding_by_name(env, encname);
        if (!enc)
            env->raise("RuntimeError", "dumped string has unknown encoding name");

        result_encoding = enc;
    }

    return StringObject::create(std::move(result), result_encoding);
}

nat_int_t StringObject::unpack_offset(Env *env, Optional<Value> offset_arg) const {
    nat_int_t offset = -1;
    if (offset_arg) {
        offset = offset_arg->to_int(env).to_nat_int_t();
        if (offset < 0)
            env->raise("ArgumentError", "offset can't be negative");
        else if (offset > (nat_int_t)bytesize())
            env->raise("ArgumentError", "offset outside of string");
    }
    return offset;
}

Value StringObject::unpack(Env *env, Value format, Optional<Value> offset_kwarg) const {
    auto format_string = format.to_str(env)->string();
    auto offset = unpack_offset(env, offset_kwarg);
    if (offset == (nat_int_t)bytesize())
        return ArrayObject::create({ Value::nil() });
    return StringUnpacker { this, format_string, offset }.unpack(env);
}

Value StringObject::unpack1(Env *env, Value format, Optional<Value> offset_kwarg) const {
    auto format_string = format.to_str(env)->string();
    auto offset = unpack_offset(env, offset_kwarg);
    if (offset == (nat_int_t)bytesize())
        return Value::nil();
    return StringUnpacker { this, format_string, offset }.unpack1(env);
}

Value StringObject::split(Env *env, Optional<Value> splitter_arg, Optional<Value> max_count_arg, Block *block) {
    assert_valid_encoding(env);

    int limit = 0;
    bool limit_given = false;
    if (max_count_arg) {
        limit = IntegerMethods::convert_to_int(env, max_count_arg.value());
        limit_given = true;
    }

    if (limit_given && limit == 1) {
        if (bytesize() == 0)
            return block ? Value(this) : Value(ArrayObject::create());
        auto copy = StringObject::create(m_string, m_encoding);
        if (block) {
            Value args[] = { copy };
            block->run(env, Args(1, args), nullptr);
            return this;
        }
        return ArrayObject::create({ copy });
    }

    Value splitter;
    enum {
        SPLIT_TYPE_AWK,
        SPLIT_TYPE_STRING,
        SPLIT_TYPE_CHARS,
        SPLIT_TYPE_REGEXP
    } split_type
        = SPLIT_TYPE_AWK;

    if (!splitter_arg || splitter_arg->is_nil()) {
        auto field_sep = env->global_get("$;"_s);
        if (!field_sep.is_nil()) {
            env->warn("$; is set to non-nil value");
            splitter_arg = field_sep;
        }
    }

    if (!splitter_arg || splitter_arg->is_nil()) {
        split_type = SPLIT_TYPE_AWK;
    } else {
        splitter = splitter_arg.value();
        if (splitter.is_regexp()) {
            if (splitter.as_regexp()->pattern()->is_empty())
                split_type = SPLIT_TYPE_CHARS;
            else
                split_type = SPLIT_TYPE_REGEXP;
        } else {
            if (!splitter.is_string() && splitter.respond_to(env, "to_str"_s))
                splitter = splitter.to_str(env);
            if (!splitter.is_string())
                env->raise("TypeError", "wrong argument type {} (expected Regexp))", splitter.klass()->inspect_module());

            splitter.as_string()->assert_valid_encoding(env);
            auto splitstr = splitter.as_string();
            if (splitstr->is_empty())
                split_type = SPLIT_TYPE_CHARS;
            else if (splitstr->bytesize() == 1 && splitstr->c_str()[0] == ' ')
                split_type = SPLIT_TYPE_AWK;
            else
                split_type = SPLIT_TYPE_STRING;
        }
    }

    if (bytesize() == 0)
        return block ? Value(this) : Value(ArrayObject::create());

    int effective_limit = (limit_given && limit > 0) ? limit : 0;
    bool strip_trailing = !limit_given || limit == 0;
    ArrayObject *ary = block ? nullptr : ArrayObject::create();
    long empty_count = strip_trailing ? 0 : -1;

    auto emit = [&](const char *ptr, size_t len) {
        if (empty_count >= 0 && len == 0) {
            empty_count++;
            return;
        }
        while (empty_count > 0) {
            auto empty = StringObject::create("", m_encoding);
            if (block) {
                Value args[] = { empty };
                block->run(env, Args(1, args), nullptr);
            } else {
                ary->push(empty);
            }
            empty_count--;
        }
        auto part = StringObject::create(ptr, len, m_encoding);
        if (block) {
            Value args[] = { part };
            block->run(env, Args(1, args), nullptr);
        } else {
            ary->push(part);
        }
    };

    long i = 1;
    size_t beg = 0;

    switch (split_type) {
    case SPLIT_TYPE_AWK: {
        bool skip = true;
        size_t end = 0;
        size_t idx = 0;
        while (idx < bytesize()) {
            auto [valid, ch] = m_encoding->next_char(m_string, &idx);
            if (ch.is_empty()) break;
            auto cp = m_encoding->decode_codepoint(ch);
            bool is_space = (cp == ' ' || cp == '\t' || cp == '\n' || cp == '\r' || cp == '\v' || cp == '\f');

            if (skip) {
                if (is_space) {
                    beg = idx;
                } else {
                    end = idx;
                    skip = false;
                    if (effective_limit > 0 && limit <= i) break;
                }
            } else if (is_space) {
                emit(c_str() + beg, end - beg);
                skip = true;
                beg = idx;
                if (effective_limit > 0) ++i;
            } else {
                end = idx;
            }
        }
        break;
    }
    case SPLIT_TYPE_STRING: {
        auto splitstr = splitter.as_string();
        auto slen = splitstr->bytesize();
        auto sptr = splitstr->c_str();
        size_t ptr = 0;

        while (ptr < bytesize()) {
            ssize_t pos = -1;
            for (size_t j = ptr; j + slen <= bytesize(); j++) {
                if (memcmp(c_str() + j, sptr, slen) == 0) {
                    pos = j;
                    break;
                }
            }
            if (pos == -1) break;
            emit(c_str() + beg, pos - beg);
            ptr = pos + slen;
            beg = ptr;
            if (effective_limit > 0 && limit <= ++i) break;
        }
        break;
    }
    case SPLIT_TYPE_CHARS: {
        size_t idx = 0;
        while (idx < bytesize()) {
            auto [valid, ch] = m_encoding->next_char(m_string, &idx);
            if (ch.is_empty()) break;
            emit(c_str() + idx - ch.size(), ch.size());
            if (effective_limit > 0 && limit <= ++i) break;
        }
        beg = idx;
        break;
    }
    case SPLIT_TYPE_REGEXP: {
        auto regexp = splitter.as_regexp();
        size_t start = 0;
        int last_null = 0;

        OnigRegion *region = onig_region_new();
        while (regexp->search(env, this, start, region, ONIG_OPTION_NONE) >= 0) {
            size_t end = region->beg[0];

            if (start == end && region->beg[0] == region->end[0]) {
                if (last_null == 1) {
                    size_t tmp = beg;
                    m_encoding->next_char(m_string, &tmp);
                    emit(c_str() + beg, tmp - beg);
                    beg = start;
                } else {
                    if (start == bytesize())
                        start++;
                    else {
                        size_t tmp = start;
                        m_encoding->next_char(m_string, &tmp);
                        start = tmp;
                    }
                    last_null = 1;
                    continue;
                }
            } else {
                emit(c_str() + beg, end - beg);
                beg = start = region->end[0];
            }
            last_null = 0;

            for (int idx = 1; idx < region->num_regs; idx++) {
                if (region->beg[idx] == -1) continue;
                emit(c_str() + region->beg[idx], region->end[idx] - region->beg[idx]);
            }

            if (effective_limit > 0 && limit <= ++i) break;
        }
        onig_region_free(region, true);
        break;
    }
    }

    if (bytesize() > 0 && (limit_given || bytesize() > beg || limit < 0))
        emit(c_str() + beg, bytesize() - beg);

    if (block) return this;
    return ary;
}

Value StringObject::squeeze(Env *env, Args &&selectors) {
    auto copy = StringObject::create(m_string, m_encoding);
    copy->squeeze_in_place(env, std::move(selectors));
    return copy;
}

Value StringObject::squeeze_in_place(Env *env, Args &&selectors) {
    assert_not_frozen(env);

    if (selectors.size() == 0)
        return squeeze_in_place_without_selectors(env);

    const auto old_len = bytesize();
    auto handler = character_class_handler(env, std::move(selectors));
    size_t index = 0;
    auto last_character = next_char(&index);
    while (index < m_string.size()) {
        const auto old_index = index;
        auto character = next_char(&index);

        if (last_character == character && handler(character)) {
            m_string.replace_bytes(old_index, character.size(), "");
            index = old_index;
        } else {
            last_character = character;
        }
    }
    if (bytesize() == old_len)
        return Value::nil();
    return this;
}

Value StringObject::squeeze_in_place_without_selectors(Env *env) {
    const auto old_len = bytesize();
    size_t index = 0;
    auto last_character = next_char(&index);
    while (index < m_string.size()) {
        const auto old_index = index;
        auto character = next_char(&index);

        if (last_character == character) {
            m_string.replace_bytes(old_index, character.size(), "");
            index = old_index;
        } else {
            last_character = character;
        }
    }
    if (bytesize() == old_len)
        return Value::nil();
    return this;
}

bool StringObject::include(Env *env, Value arg) {
    arg = arg.to_str(env);

    auto arg_str = arg.as_string_or_raise(env);

    if (arg_str->is_empty())
        return true;

    assert_compatible_string(env, arg_str);

    return m_string.find(arg.as_string()->m_string) != -1;
}

bool StringObject::include(const char *arg) const {
    return m_string.find(arg) != -1;
}

bool StringObject::include(Env *env, const nat_int_t codepoint) const {
    size_t index = 0;
    for (;;) {
        auto [valid, length, cp] = m_encoding->next_codepoint(m_string, &index);
        if (!valid)
            env->raise_invalid_byte_sequence_error(m_encoding.ptr());
        if (length == 0)
            return false;
        if (codepoint == cp)
            return true;
    }
}

Value StringObject::insert(Env *env, Value index_obj, Value other_str) {
    assert_not_frozen(env);

    auto char_index = IntegerMethods::convert_to_native_type<ssize_t>(env, index_obj.to_int(env));
    StringObject *string = other_str.to_str(env);

    if (char_index == -1) {
        assert_compatible_string_and_update_encoding(env, string);
        append(string);
        return this;
    }

    auto byte_index = char_index_to_byte_index(char_index, true);
    if (byte_index < 0)
        env->raise("IndexError", "index {} out of string", char_index);

    if (string->is_empty())
        return this;

    if (m_encoding != string->m_encoding)
        assert_compatible_string_and_update_encoding(env, string);

    if ((size_t)byte_index == m_string.length()) {
        append(string);
        return this;
    }

    String slice = m_string.substring(byte_index);
    m_string.truncate(byte_index);
    m_string.append(string->m_string);
    m_string.append(slice);

    return this;
}

void StringObject::each_line(Env *env, Optional<Value> separator_arg, Optional<Value> chomp_arg, std::function<Value(StringObject *)> callback) const {
    auto separator = Value::nil();
    if (separator_arg) {
        separator = separator_arg.value();
        if (!separator.is_nil())
            separator = separator.to_str(env);
    } else {
        auto dollar_slash = env->global_get("$/"_s);
        if (!dollar_slash.is_nil())
            separator = dollar_slash.to_str(env);
    }

    auto self_dup = duplicate(env).as_string();

    if (is_empty()) {
        if (separator.is_nil())
            callback(self_dup);
        return;
    }

    if (separator.is_nil())
        separator = StringObject::create("");

    bool paragraph_mode = false;
    if (separator.as_string()->is_empty()) {
        paragraph_mode = true;
        separator = StringObject::create("\n\n");
    }

    if (!separator_arg && !m_encoding->is_ascii_compatible()) {
        separator = separator.as_string()->encode(env, Value(EncodingObject::get(m_encoding->num())));
    }

    const auto chomp = chomp_arg ? chomp_arg->is_truthy() : false;
    auto separator_length = separator.as_string()->length();

    size_t last_index = 0;
    for (;;) {
        auto index = self_dup->index_int(env, separator, last_index);
        auto ptr = &self_dup->c_str()[last_index];

        if (index == -1) {
            auto length = bytesize() - last_index;
            if (length == 0)
                break;
            auto out = StringObject::create(ptr, bytesize() - last_index, encoding());
            callback(out);
            break;
        }

        auto u_index = static_cast<size_t>(index);
        auto length = u_index - last_index + separator_length;

        if (paragraph_mode) {
            for (size_t i = u_index + separator_length; i < bytesize(); i++) {
                if (self_dup->c_str()[i] == '\n')
                    u_index++;
                else
                    break;
            }
        }

        auto out = StringObject::create(ptr, length, encoding());

        if (chomp)
            out->chomp_in_place(env, separator);

        callback(out);

        last_index = u_index + separator_length;
    }
}

Value StringObject::each_line(Env *env, Optional<Value> separator_arg, Optional<Value> chomp, Block *block) {
    if (!block) {
        Vector<Value> args(1);
        if (separator_arg)
            args.push(separator_arg.value());
        auto do_chomp = chomp ? chomp->is_truthy() : false;
        if (do_chomp) {
            auto hash = HashObject::create();
            hash->put(env, "chomp"_s, chomp.value_or(Value::False()));
            args.push(hash);
        }
        return enum_for(env, "each_line", Args(args, do_chomp));
    }

    each_line(env, separator_arg, chomp, [&](StringObject *part) -> Value {
        Value args[] = { part };
        block->run(env, Args(1, args), nullptr);
        return this;
    });
    return this;
}

Value StringObject::lines(Env *env, Optional<Value> separator, Optional<Value> chomp, Block *block) {
    if (block)
        return each_line(env, separator, chomp, block);

    ArrayObject *ary = ArrayObject::create();
    each_line(env, separator, chomp, [&](StringObject *part) -> Value {
        ary->push(part);
        return this;
    });
    return ary;
}

Value StringObject::ljust(Env *env, Value length_obj, Optional<Value> pad_arg) const {
    nat_int_t length_i = length_obj.to_int(env).to_nat_int_t();
    size_t length = length_i < 0 ? 0 : length_i;

    auto padstr = resolve_padstr(env, pad_arg);
    auto compatible_encoding = EncodingObject::compatible(this, padstr);
    if (!compatible_encoding)
        m_encoding->raise_compatibility_error(env, padstr->encoding());

    size_t my_chars = char_count(env);
    size_t padding_chars = length < my_chars ? 0 : length - my_chars;

    TM::String buffer = m_string;
    append_padstr(buffer, env, padstr, padding_chars, compatible_encoding);
    return StringObject::create(std::move(buffer), compatible_encoding);
}

Value StringObject::strip(Env *env) const {
    assert_compatible_encoding_for_operation(env);
    if (length() == 0)
        return StringObject::create("", m_encoding);
    assert(length() < NAT_INT_MAX);
    nat_int_t first_char, last_char;
    nat_int_t len = static_cast<nat_int_t>(length());
    for (first_char = 0; first_char < len; first_char++) {
        char c = c_str()[first_char];
        if (!is_strippable_whitespace(c))
            break;
    }
    for (last_char = len - 1; last_char >= 0; last_char--) {
        char c = c_str()[last_char];
        if (!is_strippable_whitespace(c))
            break;
    }
    if (last_char < 0) {
        return StringObject::create("", m_encoding);
    } else {
        size_t new_length = static_cast<size_t>(last_char - first_char + 1);
        return StringObject::create(c_str() + first_char, new_length, m_encoding);
    }
}

Value StringObject::strip_in_place(Env *env) {
    assert_compatible_encoding_for_operation(env);
    // right side needs to go first because then we have less to move in
    // on the left side
    auto r = rstrip_in_place(env);
    auto l = lstrip_in_place(env);
    return l.is_nil() && r.is_nil() ? Value::nil() : Value(this);
}

Value StringObject::lstrip(Env *env) const {
    if (length() == 0)
        return StringObject::create("", m_encoding);
    assert(length() < NAT_INT_MAX);
    nat_int_t first_char;
    nat_int_t len = static_cast<nat_int_t>(length());
    for (first_char = 0; first_char < len; first_char++) {
        char c = c_str()[first_char];
        if (!is_strippable_whitespace(c))
            break;
    }
    if (first_char == len) {
        return StringObject::create("", m_encoding);
    } else {
        size_t new_length = static_cast<size_t>(len - first_char);
        return StringObject::create(c_str() + first_char, new_length, m_encoding);
    }
}

Value StringObject::lstrip_in_place(Env *env) {
    assert_not_frozen(env);

    if (length() == 0)
        return Value::nil();

    assert(length() < NAT_INT_MAX);
    nat_int_t first_char;
    nat_int_t len = static_cast<nat_int_t>(length());
    for (first_char = 0; first_char < len; first_char++) {
        char c = c_str()[first_char];
        if (!is_strippable_whitespace(c))
            break;
    }

    if (first_char == 0)
        return Value::nil();

    memmove(&m_string[0], &m_string[0] + first_char, len - first_char);
    m_string.truncate(len - first_char);
    return this;
}

Value StringObject::rjust(Env *env, Value length_obj, Optional<Value> pad_arg) const {
    nat_int_t length_i = length_obj.to_int(env).to_nat_int_t();
    size_t length = length_i < 0 ? 0 : length_i;

    auto padstr = resolve_padstr(env, pad_arg);
    auto compatible_encoding = EncodingObject::compatible(this, padstr);
    if (!compatible_encoding)
        m_encoding->raise_compatibility_error(env, padstr->m_encoding.ptr());

    size_t my_chars = char_count(env);
    size_t padding_chars = length < my_chars ? 0 : length - my_chars;

    TM::String buffer;
    append_padstr(buffer, env, padstr, padding_chars, compatible_encoding);
    buffer.append(m_string);
    return StringObject::create(std::move(buffer), compatible_encoding);
}

Value StringObject::rstrip(Env *env) const {
    assert_compatible_encoding_for_operation(env);
    if (length() == 0)
        return StringObject::create("", m_encoding);

    if (!valid_encoding())
        env->raise(Object::const_find(env, m_encoding->klass(), "CompatibilityError"_s)->as_class(), "invalid byte sequence in {}", m_encoding->name()->string());

    assert(length() < NAT_INT_MAX);
    nat_int_t last_char;
    nat_int_t len = static_cast<nat_int_t>(length());
    for (last_char = len - 1; last_char >= 0; last_char--) {
        char c = c_str()[last_char];
        if (!is_strippable_whitespace(c))
            break;
    }
    if (last_char < 0) {
        return StringObject::create("", m_encoding);
    } else {
        size_t new_length = static_cast<size_t>(last_char + 1);
        return StringObject::create(c_str(), new_length, m_encoding);
    }
}

Value StringObject::rstrip_in_place(Env *env) {
    assert_compatible_encoding_for_operation(env);
    assert_not_frozen(env);

    if (length() == 0)
        return Value::nil();

    if (!valid_encoding())
        env->raise(Object::const_find(env, m_encoding->klass(), "CompatibilityError"_s)->as_class(), "invalid byte sequence in {}", m_encoding->name()->string());

    assert(length() < NAT_INT_MAX);
    nat_int_t last_char;
    nat_int_t len = static_cast<nat_int_t>(length());
    for (last_char = len - 1; last_char >= 0; last_char--) {
        char c = c_str()[last_char];
        if (!is_strippable_whitespace(c))
            break;
    }

    if (last_char == len - 1)
        return Value::nil();

    m_string.truncate(last_char < 0 ? 0 : last_char + 1);
    return this;
}

// This implements checking the case-fold options passed into arguments like
// downcase, upcase, casecmp, etc and sets a bitfield enum.
uint8_t StringObject::check_case_options(Env *env, Value arg1, Value arg2, bool downcase) {
    SymbolObject *turk = "turkic"_s;
    SymbolObject *lith = "lithuanian"_s;
    // return for zero arg case
    if (arg1.is_nil() && arg2.is_nil())
        return CaseMapFull;
    // two arg case only accepts turkic and lithuanian (in either order)
    if (!arg1.is_nil() && !arg2.is_nil()) {
        if ((arg1 == turk && arg2 == lith) || (arg1 == lith && arg2 == turk)) {
            return CaseMapTurkicAzeri | CaseMapLithuanian;
        } else {
            // any other pair of arguments is an error
            env->raise("ArgumentError", "invalid option");
        }
    }
    // acceptable symbols as options: [turkic lithuanian ascii fold]
    if (arg1 == "ascii"_s) {
        return CaseMapAscii;
    } else if (arg1 == "fold"_s) {
        if (downcase) {
            return CaseMapFold;
        } else {
            env->raise("ArgumentError", "option :fold only allowed for downcasing");
        }
    } else if (arg1 == turk) {
        return CaseMapTurkicAzeri;
    } else if (arg1 == lith) {
        return CaseMapLithuanian;
    } else {
        env->raise("ArgumentError", "invalid option");
    }
    return CaseMapFull;
}

// TODO: It is probably more efficient to do the cmp inline so that the
// entire StringObject does not need to be downcased.
Value StringObject::casecmp(Env *env, Value other) {
    other = StringObject::try_convert(env, other);
    if (other.is_nil())
        return Value::nil();

    auto other_str = other.as_string_or_raise(env);

    if (is_empty() && other_str->is_empty())
        return Value::integer(0);

    if (!EncodingObject::compatible(this, other_str))
        return Value::nil();

    auto str1 = this->downcase(env, Value("ascii"_s));
    auto str2 = other_str->downcase(env, Value("ascii"_s));
    return str1->cmp(env, Value(str2));
}

Value StringObject::is_casecmp(Env *env, Value other) {
    other = StringObject::try_convert(env, other);
    if (other.is_nil())
        return Value::nil();

    auto other_str = other.as_string_or_raise(env);

    if (is_empty() && other_str->is_empty())
        return Value::integer(0);

    if (!EncodingObject::compatible(this, other_str))
        return Value::nil();

    auto str1 = this->downcase(env, Value("fold"_s));
    auto str2 = other_str->downcase(env, Value("fold"_s));
    if (str1->string() == str2->string())
        return Value::True();

    return Value::False();
}

StringObject *StringObject::capitalize(Env *env, Optional<Value> arg1, Optional<Value> arg2) {
    assert_compatible_encoding_for_operation(env);
    auto flags = check_case_options(env, arg1, arg2);
    auto str = StringObject::create("", m_encoding);
    bool first_char = true;
    nat_int_t result[3] = {};
    uint8_t length = 0;
    for (StringView c : *this) {
        nat_int_t codepoint = m_encoding->decode_codepoint(c);
        if (first_char)
            length = EncodingObject::codepoint_to_titlecase(codepoint, result, flags);
        else
            length = EncodingObject::codepoint_to_lowercase(codepoint, result, flags);
        for (uint8_t i = 0; i < length; i++)
            str->append(m_encoding->encode_codepoint(result[i]));
        first_char = false;
    }
    return str;
}

Value StringObject::capitalize_in_place(Env *env, Optional<Value> arg1, Optional<Value> arg2) {
    assert_not_frozen(env);

    auto copy = capitalize(env, arg1, arg2);
    if (*this == *copy) {
        return Value::nil();
    }
    *this = *copy;
    return this;
}

StringObject *StringObject::downcase(Env *env, Optional<Value> arg1, Optional<Value> arg2) {
    assert_compatible_encoding_for_operation(env);
    auto flags = check_case_options(env, arg1, arg2, true);
    auto str = StringObject::create("", m_encoding);
    nat_int_t result[3] = {};
    for (StringView c : *this) {
        auto codepoint = m_encoding->decode_codepoint(c);
        if (flags & CaseMapAscii) {
            EncodingObject::codepoint_to_lowercase(codepoint, result, flags);
            str->append(m_encoding->encode_codepoint(result[0]));
        } else if ((flags & CaseMapFold || flags & CaseMapLithuanian) && !(flags & CaseMapTurkicAzeri)) {
            auto result = EncodingObject::casefold_full(codepoint);
            if (result.is_array()) {
                for (auto item : *result.as_array()) {
                    str->append(m_encoding->encode_codepoint(item.integer().to_nat_int_t()));
                }
            } else if (result.is_integer()) {
                str->append(m_encoding->encode_codepoint(result.integer().to_nat_int_t()));
            } else {
                str->append(m_encoding->encode_codepoint(codepoint));
            }
        } else {
            auto length = EncodingObject::codepoint_to_lowercase(codepoint, result, flags);
            for (uint8_t i = 0; i < length; i++)
                str->append(m_encoding->encode_codepoint(result[i]));
        }
    }
    return str;
}

Value StringObject::downcase_in_place(Env *env, Optional<Value> arg1, Optional<Value> arg2) {
    assert_not_frozen(env);

    StringObject *copy = duplicate(env).as_string();
    *this = *downcase(env, arg1, arg2);

    if (*this == *copy) {
        return Value::nil();
    }
    return this;
}

Value StringObject::dump(Env *env) {
    String out { "\"" };
    auto encoding = m_encoding.ptr();
    auto utf8_encoding = EncodingObject::get(Encoding::UTF_8);
    bool is_utf8 = (encoding == utf8_encoding);

    for (size_t i = 0; i < bytesize(); i++) {
        unsigned char c = c_str()[i];

        if (c == '"' || c == '\\') {
            out.append_char('\\');
            out.append_char(c);
        } else if (c == '#') {
            if (i + 1 < bytesize()) {
                unsigned char c2 = c_str()[i + 1];
                if (c2 == '{' || c2 == '$' || c2 == '@')
                    out.append_char('\\');
            }
            out.append_char('#');
        } else if (c == '\n') {
            out.append("\\n");
        } else if (c == '\r') {
            out.append("\\r");
        } else if (c == '\t') {
            out.append("\\t");
        } else if (c == '\f') {
            out.append("\\f");
        } else if (c == '\v') {
            out.append("\\v");
        } else if (c == '\b') {
            out.append("\\b");
        } else if (c == '\a') {
            out.append("\\a");
        } else if (c == 27) {
            out.append("\\e");
        } else if (c >= 0x20 && c < 0x7F) {
            out.append_char(c);
        } else {
            if (is_utf8 && c > 0x7F) {
                size_t char_index = i;
                auto [valid, ch] = encoding->next_char(m_string, &char_index);
                if (valid && ch.size() > 1) {
                    auto cp = encoding->decode_codepoint(ch);
                    if (cp <= 0xFFFF)
                        out.append_sprintf("\\u%04X", cp);
                    else
                        out.append_sprintf("\\u{%X}", cp);
                    i = char_index - 1;
                    continue;
                }
            }
            out.append_sprintf("\\x%02X", c);
        }
    }

    out.append_char('"');

    EncodingObject *result_encoding = m_encoding.ptr();
    if (!m_encoding->is_ascii_compatible()) {
        out.append_sprintf(".dup.force_encoding(\"%s\")", m_encoding->name()->c_str());
        result_encoding = EncodingObject::get(Encoding::ASCII_8BIT);
    }

    return StringObject::create(std::move(out), result_encoding);
}

StringObject *StringObject::upcase(Env *env, Optional<Value> arg1, Optional<Value> arg2) {
    assert_compatible_encoding_for_operation(env);
    auto flags = check_case_options(env, arg1, arg2);
    auto str = StringObject::create("", m_encoding);
    nat_int_t result[3] = {};
    for (StringView c : *this) {
        auto codepoint = m_encoding->decode_codepoint(c);
        auto length = EncodingObject::codepoint_to_uppercase(codepoint, result, flags);
        for (uint8_t i = 0; i < length; i++)
            str->append(m_encoding->encode_codepoint(result[i]));
    }
    return str;
}

Value StringObject::upcase_in_place(Env *env, Optional<Value> arg1, Optional<Value> arg2) {
    assert_not_frozen(env);

    StringObject *copy = duplicate(env).as_string();
    *this = *upcase(env, arg1, arg2);

    if (*this == *copy) {
        return Value::nil();
    }
    return this;
}

StringObject *StringObject::swapcase(Env *env, Optional<Value> arg1, Optional<Value> arg2) {
    assert_compatible_encoding_for_operation(env);
    auto flags = check_case_options(env, arg1, arg2);
    auto str = StringObject::create("", m_encoding);
    nat_int_t result[SPECIAL_CASE_UPPER_MAX_SIZE] = {};
    for (StringView c : *this) {
        auto codepoint = m_encoding->decode_codepoint(c);
        auto length = EncodingObject::codepoint_to_swapcase(codepoint, result, flags);
        for (uint8_t i = 0; i < length; i++)
            str->append(m_encoding->encode_codepoint(result[i]));
    }
    return str;
}

Value StringObject::swapcase_in_place(Env *env, Optional<Value> arg1, Optional<Value> arg2) {
    assert_not_frozen(env);

    StringObject *copy = duplicate(env).as_string();
    *this = *swapcase(env, arg1, arg2);
    if (*this == *copy) {
        return Value::nil();
    }
    return this;
}

Value StringObject::uplus(Env *env) {
    if (this->is_frozen()) {
        return this->duplicate(env);
    } else if (is_chilled()) {
        return StringObject::create(*this);
    } else {
        return this;
    }
}

Value StringObject::uminus(Env *env) {
    if (this->is_frozen()) {
        return this;
    }
    auto duplicate = this->duplicate(env);
    duplicate->freeze();
    return duplicate;
}

Value StringObject::upto(Env *env, Value other, Optional<Value> exclusive_arg, Block *block) {
    Value exclusive = Value::False();
    if (exclusive_arg)
        exclusive = exclusive_arg.value();

    if (!block)
        return enum_for(env, "upto", { other, exclusive });

    auto *string = other.to_str(env);

    auto iterator = StringUptoIterator(m_string, string->string(), exclusive.is_truthy());

    if (iterator.treat_as_integer()) {
        if (Integer(string->string()) < Integer(m_string))
            return this;
    } else {
        if (string->length() < length())
            return this;

        if (cmp(env, string).integer() == 1)
            return this;
    }

    TM::Optional<TM::String> current;
    while ((current = iterator.next()).has_value()) {
        if (current->length() > string->length())
            return this;

        block->run(env, { StringObject::create(current.value(), m_encoding) }, nullptr);
    }

    return this;
}

Value StringObject::reverse(Env *env) {
    auto str = StringObject::create("", m_encoding);
    if (length() == 0)
        return str;
    auto characters = chars(env).as_array();
    for (size_t i = characters->size() - 1;; i--) {
        str->append((*characters)[i]);
        if (i == 0) break;
    }
    return str;
}

Value StringObject::reverse_in_place(Env *env) {
    this->assert_not_frozen(env);
    *this = *reverse(env).as_string();
    return this;
}

bool StringObject::is_ascii_only() const {
    if (!m_encoding->is_ascii_compatible())
        return false;
    return m_string.is_ascii_only();
}

void StringObject::assert_compatible_string(Env *env, const StringObject *other_string) const {
    auto compatible_encoding = EncodingObject::compatible(this, other_string);
    if (compatible_encoding)
        return;

    m_encoding->raise_compatibility_error(env, other_string->m_encoding.ptr());
}

void StringObject::assert_valid_encoding(Env *env) const {
    if (valid_encoding()) return;
    env->raise_invalid_byte_sequence_error(m_encoding.ptr());
}

void StringObject::assert_ascii_compatible_encoding(Env *env) const {
    if (m_encoding->is_ascii_compatible()) return;
    auto CompatibilityError = GlobalEnv::the()->Object()->const_fetch("Encoding"_s).as_module()->const_fetch("CompatibilityError"_s).as_class();
    env->raise(CompatibilityError, "ASCII incompatible encoding: {}", m_encoding->name()->string());
}

void StringObject::assert_compatible_encoding_for_operation(Env *env) const {
    if (!m_encoding->is_dummy()) return;
    auto CompatibilityError = GlobalEnv::the()->Object()->const_fetch("Encoding"_s).as_module()->const_fetch("CompatibilityError"_s).as_class();
    env->raise(CompatibilityError, "incompatible encoding with this operation: {}", m_encoding->name()->string());
}

EncodingObject *StringObject::assert_compatible_string_and_update_encoding(Env *env, StringObject *other_string) {
    auto compatible_encoding = EncodingObject::compatible(this, other_string);
    if (compatible_encoding) {
        if (m_encoding != compatible_encoding)
            m_encoding = compatible_encoding;
        return m_encoding.ptr();
    }

    auto exception_class = fetch_nested_const({ "Encoding"_s, "CompatibilityError"_s }).as_class();
    env->raise(exception_class, "incompatible character encodings: {} and {}", m_encoding->name()->string(), other_string->m_encoding->name()->string());
}

void StringObject::prepend_char(Env *env, char c) {
    m_string.prepend_char(c);
}

void StringObject::append_char(char c) {
    m_string.append_char(c);
}

void StringObject::append(signed char c) {
    m_string.append_char(c);
}

void StringObject::append(unsigned char c) {
    m_string.append_char(c);
}

void StringObject::append(const char *str) {
    m_string.append(str);
}

void StringObject::append(const char *str, size_t bytes) {
    m_string.append(str, bytes);
}

void StringObject::append(int i) {
    m_string.append(i);
}

void StringObject::append(long unsigned int i) {
    m_string.append(i);
}

void StringObject::append(long long int i) {
    m_string.append(i);
}

void StringObject::append(long int i) {
    m_string.append((long long)i);
}

void StringObject::append(unsigned int i) {
    m_string.append((long long)i);
}

void StringObject::append(double d) {
    auto f = FloatObject::create(d);
    m_string.append(f->to_s().as_string()->string());
}

void StringObject::append(const FloatObject *f) {
    m_string.append(f->to_s().as_string()->string());
}

void StringObject::append(const String &str) {
    m_string.append(str);
}

void StringObject::append(const StringView &view) {
    m_string += view;
}

void StringObject::append(const StringObject *str) {
    m_string.append(str->string());
}

void StringObject::append(const SymbolObject *sym) {
    m_string.append(sym->string());
}

void StringObject::append(Value val) {
    if (val.is_integer()) {
        append(val.integer().to_string());
        return;
    }

    switch (val.type()) {
    case Type::Array:
    case Type::Hash:
        append(val->dbg_inspect());
        break;
    case Type::False:
        append("false");
        break;
    case Type::Float:
        append(val.as_float());
        break;
    case Type::Nil:
        append("nil");
        break;
    case Type::String: {
        auto str = val.as_string();
        update_validity(str);
        append(val.as_string());
        break;
    }
    case Type::Symbol:
        append(val.as_symbol());
        break;
    case Type::True:
        append("true");
        break;
    default:
        append(val->dbg_inspect());
    }
}

Value StringObject::strict_convert_integer(Env *env, nat_int_t base) {
    // Only input bases 0, 2..36 allowed.
    // base default of 0 is for automatic base determination.
    if (base < 0 || base == 1 || base > 36) return Value::nil();
    if (m_string.length() < 1) return Value::nil();
    // start/end w/ null byte case
    if (m_string[0] == '\0' || m_string.last_char() == '\0') return Value::nil();
    if (m_string[0] == '_' || m_string.last_char() == '_') return Value::nil();

    auto str = this->strip(env).as_string()->m_string;

    // remove the optional sign character
    auto signchar = str[0];
    auto sign = (signchar == '-') ? -1 : 1;
    if (signchar == '-' || signchar == '+') {
        if (m_string.length() < 2) return Value::nil();
        str = str.substring(1);
    }

    // decode the optional base (0x/0o/0d/0b)
    nat_int_t prefix_base = 0;
    if (str[0] == '0' && str.length() > 1) {
        bool next_underscore_valid = false;
        switch (str[1]) {
        case 'x':
        case 'X':
            if (base == 0 || base == 16) {
                prefix_base = 16;
                str = str.substring(2);
            }
            break;
        case 'd':
        case 'D':
            if (base == 0 || base == 10) {
                prefix_base = 10;
                str = str.substring(2);
            }
            break;
        case 'b':
        case 'B':
            if (base == 0 || base == 2) {
                prefix_base = 2;
                str = str.substring(2);
            }
            break;
        case 'o':
        case 'O':
            if (base == 0 || base == 8) {
                prefix_base = 8;
                str = str.substring(2);
            }
            break;
        default:
            if ((base == 0 || base == 8) && is_ascii_digit(str[1])) {
                // "implicit" octal with leading zero
                prefix_base = 8;
                str = str.substring(1);
            } else if ((base == 0 || base == 8) && str.length() > 2 && str[1] == '_' && is_ascii_digit(str[2])) {
                prefix_base = 8;
                str = str.substring(2);
            }
        }
        // Error if the given input numeric base is not consistent with
        // what is represented in the string.
        if ((base > 0) && (prefix_base > 0) && (base != prefix_base)) {
            return Value::nil();
        }
    } else if (str[0] == '+' || str[0] == '-' || str[0] == '_' || is_strippable_whitespace(str[0])) {
        return Value::nil();
    } else if (str.length() > 0 && str.last_char() == '_') {
        return Value::nil();
    }

    // use the externally given base or the one from the string.
    if (base == 0) {
        base = (prefix_base == 0) ? 10 : prefix_base;
    }
    assert(base >= 2 && base <= 36);

    // invalid for multiple underscores in a row.
    for (size_t i = 0; i < str.length() - 1; ++i) {
        if ((str[i] == '_') && (str[i + 1] == '_')) return Value::nil();
    }

    // remove underscores.
    str.remove('_');

    char *end;
    errno = 0;
    auto convint = strtoll(str.c_str(), &end, base);
    if (errno == ERANGE) {
        if (signchar == '-') str.prepend_char(signchar);
        return Integer(BigInt(str, base));
    }

    if (end == NULL || end[0] == '\0') {
        return Integer(convint * sign);
    }

    return Value::nil();
}

Value StringObject::strict_convert_float() {
    if (m_string.length() == 0 || m_string[0] == '_' || m_string.last_char() == '_')
        return Value::nil();

    auto check_underscores = [this](char delimiter) -> bool {
        ssize_t p = m_string.find(delimiter);
        if (p == -1)
            p = m_string.find((char)toupper(delimiter));

        if (p == -1)
            return true;

        if (p > 0 && m_string[p - 1] == '_')
            return false;

        if (p < (ssize_t)m_string.length() && m_string[p + 1] == '_')
            return false;

        return true;
    };

    if (m_string[0] == '0' && (m_string[1] == 'x' || m_string[1] == 'X') && m_string[2] == '_')
        return Value::nil();
    if (m_string[0] == '0' && m_string[1] == '_' && (m_string[2] == 'x' || m_string[2] == 'X'))
        return Value::nil();

    if (!check_underscores('p') || !check_underscores('e'))
        return Value::nil();

    if (m_string.find(0) != -1)
        return Value::nil();

    char *endptr = nullptr;
    String string = String(m_string);

    // check for two consecutive underscores
    for (size_t i = 1; i < string.length(); ++i) {
        auto c2 = string[i];
        auto c1 = string[i - 1];
        if (c1 == '_' && c2 == '_')
            return Value::nil();
    }

    string.remove('_');
    string.strip_trailing_whitespace();

    if (string.length() == 0)
        return Value::nil();

    double value = strtod(string.c_str(), &endptr);

    if (endptr[0] == '\0') {
        return FloatObject::create(value);
    } else {
        return Value::nil();
    }
}

Value StringObject::delete_prefix(Env *env, Value val) {
    if (!val.is_string())
        val = val.to_str(env);

    auto arg_len = val.as_string()->length();

    if (start_with(env, { val })) {
        auto after_delete = StringObject::create(c_str() + arg_len, length() - arg_len, m_encoding);
        return after_delete;
    }

    return duplicate(env);
}

Value StringObject::delete_prefix_in_place(Env *env, Value val) {
    assert_not_frozen(env);

    StringObject *copy = duplicate(env).as_string();
    *this = *delete_prefix(env, val).as_string();

    if (*this == *copy) {
        return Value::nil();
    }
    return this;
}

Value StringObject::delete_suffix(Env *env, Value val) {
    if (!val.is_string())
        val = val.to_str(env);

    auto arg_len = val.as_string()->length();

    if (end_with(env, val)) {
        return StringObject::create(c_str(), length() - arg_len, m_encoding);
    }

    return duplicate(env).as_string();
}

Value StringObject::delete_suffix_in_place(Env *env, Value val) {
    assert_not_frozen(env);

    StringObject *copy = duplicate(env).as_string();
    *this = *delete_suffix(env, val).as_string();

    if (*this == *copy) {
        return Value::nil();
    }
    return this;
}

Value StringObject::chop(Env *env) const {
    if (this->is_empty())
        return StringObject::create("", m_encoding);

    auto new_str = StringObject::create(m_string, m_encoding);
    new_str->chop_in_place(env);
    return new_str;
}

Value StringObject::chop_in_place(Env *env) {
    assert_not_frozen(env);

    if (this->is_empty()) {
        return Value::nil();
    }

    size_t byte_index = length();
    auto removed_char = prev_char(&byte_index);
    auto last_codept = m_encoding->decode_codepoint(removed_char);
    if (last_codept == 0x0A && byte_index > 0) { // LINE_FEED codepoint 0x0A - "\n"
        auto slashr_byte_index = byte_index;
        removed_char = prev_char(&slashr_byte_index);
        last_codept = m_encoding->decode_codepoint(removed_char);
        if (last_codept == 0x0D) // CARRIAGE_RETURN codepoint 0x0D - "\r"
            byte_index = slashr_byte_index;
    }
    m_string.truncate(byte_index);
    return this;
}

Value StringObject::partition(Env *env, Value val) {
    auto ary = ArrayObject::create();

    if (val.is_regexp()) {
        auto match_result = val.as_regexp()->match(env, this);

        ssize_t start_byte_index;
        ssize_t end_byte_index;

        if (match_result.is_nil()) {
            return ArrayObject::create({ StringObject::create(*this), StringObject::create("", m_encoding), StringObject::create("", m_encoding) });
        } else {
            start_byte_index = match_result.as_match_data()->beg_byte_index(0);
            end_byte_index = match_result.as_match_data()->end_byte_index(0);
            ary->push(StringObject::create(m_string.substring(0, start_byte_index), m_encoding));
        }

        ary->push(StringObject::create(m_string.substring(start_byte_index, end_byte_index - start_byte_index), m_encoding));

        auto last_val_index = start_byte_index + (end_byte_index - start_byte_index);
        auto last_char_index = m_string.length() - 1;
        if (last_val_index < static_cast<long>(last_char_index)) {
            ary->push(StringObject::create(m_string.substring(end_byte_index, m_string.length() - end_byte_index), m_encoding));
            return ary;
        }
    } else {
        if (!val.is_string()) {
            val = val.to_str(env);
        }

        auto query = val.as_string()->string();
        auto query_idx = m_string.find(query);

        if (query_idx == -1) {
            return ArrayObject::create({ StringObject::create(m_string, m_encoding), StringObject::create("", m_encoding), StringObject::create("", m_encoding) });
        } else {
            ary->push(StringObject::create(m_string.substring(0, query_idx), m_encoding));
        }

        ary->push(val);

        auto last_val_index = query_idx + query.length();
        auto last_char_index = m_string.length() - 1;
        if (last_val_index < last_char_index) {
            ary->push(StringObject::create(m_string.substring(query_idx + 1, last_char_index - query_idx), m_encoding));
            return ary;
        }
    }

    ary->push(StringObject::create("", m_encoding));
    return ary;
}

Value StringObject::rpartition(Env *env, Value val) {
    auto ary = ArrayObject::create();

    if (val.is_regexp()) {
        auto match_result = val.as_regexp()->match_at_byte_offset(env, const_cast<StringObject *>(this), bytesize(), true);

        ssize_t start_byte_index;
        ssize_t end_byte_index;

        if (match_result.is_nil()) {
            return ArrayObject::create({ StringObject::create("", m_encoding), StringObject::create("", m_encoding), StringObject::create(m_string, m_encoding) });
        } else {
            start_byte_index = match_result.as_match_data()->beg_byte_index(0);
            end_byte_index = match_result.as_match_data()->end_byte_index(0);
            ary->push(StringObject::create(m_string.substring(0, start_byte_index), m_encoding));
        }

        ary->push(StringObject::create(m_string.substring(start_byte_index, end_byte_index - start_byte_index), m_encoding));

        if (end_byte_index < static_cast<ssize_t>(m_string.length())) {
            ary->push(StringObject::create(m_string.substring(end_byte_index, m_string.length() - end_byte_index), m_encoding));
            return ary;
        }
    } else {
        if (!val.is_string()) {
            val = val.to_str(env);
        }

        auto query = val.as_string();
        auto query_idx = rindex_int(env, query, bytesize());

        if (query_idx < 0) {
            return ArrayObject::create({ StringObject::create("", m_encoding), StringObject::create("", m_encoding), StringObject::create(m_string, m_encoding) });
        } else {
            ary->push(StringObject::create(m_string.substring(0, query_idx), m_encoding));
        }

        ary->push(val);

        auto after_start = static_cast<size_t>(query_idx) + query->bytesize();
        if (after_start < m_string.length()) {
            ary->push(StringObject::create(m_string.substring(after_start, m_string.length() - after_start), m_encoding));
            return ary;
        }
    }

    ary->push(StringObject::create("", m_encoding));
    return ary;
}

Value StringObject::sum(Env *env, Optional<Value> val) {
    int base = 16;
    int sum = 0;

    if (val)
        base = val->to_int(env).to_nat_int_t();

    for (size_t i = 0; i < length(); ++i) {
        sum += m_string[i];
    }

    if (base > 0 && base < 17) {
        int power = ::pow(2, base);
        return Value::integer(sum % power);
    }

    return Value::integer(sum);
}

Value StringObject::try_convert(Env *env, Value val) {
    auto to_str = "to_str"_s;

    if (val.is_string()) {
        return val;
    }

    if (!val.respond_to(env, to_str)) {
        return Value::nil();
    }

    auto result = val.send(env, to_str);

    if (result.is_string() || result.is_nil())
        return result;

    env->raise(
        "TypeError", "can't convert {} to String ({}#to_str gives {})",
        val.klass()->inspect_module(),
        val.klass()->inspect_module(),
        result.klass()->inspect_module());
}
}
