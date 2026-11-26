#pragma once

#include <assert.h>
#include <stdarg.h>
#include <stdint.h>
#include <string.h>

#include "natalie/class_object.hpp"
#include "natalie/encoding_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "tm/non_null_ptr.hpp"

namespace Natalie {

using namespace TM;

namespace Rust {
    // Keep this in sync with StringIteration in src/string_object.rs.
    enum class StringIteration : uint8_t {
        Byte,
        Character,
        EachCodepoint,
        Codepoint,
        Grapheme,
    };
}

extern "C" Rust::Status nat_rust_next_string_element(Env *, StringObject *, Rust::StringIteration, size_t *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" void *nat_rust_string_data(const void *) noexcept;

// A handle for Strings, which src/string_object.rs allocates and lays out. It
// has no fields of its own.
class StringObject : public Object {

public:
    enum class Chilled {
        None,
        String,
        Symbol,
    };

    enum class Validity {
        Unknown,
        Valid,
        Invalid,
    };

    static StringObject *create(ClassObject *klass);
    static StringObject *create();
    static StringObject *create(NonNullPtr<EncodingObject> encoding);
    static StringObject *create(const char *str);
    static StringObject *create(const char *str, NonNullPtr<EncodingObject> encoding);
    static StringObject *create(const char *str, Encoding encoding);
    static StringObject *create(const char *str, size_t length);
    static StringObject *create(const char *str, size_t length, NonNullPtr<EncodingObject> encoding);
    static StringObject *create(const char *str, size_t length, Encoding encoding);
    static StringObject *create(const StringObject &other);
    static StringObject *create(const String &str);
    static StringObject *create(String &&str);
    static StringObject *create(const String &str, NonNullPtr<EncodingObject> encoding);
    static StringObject *create(String &&str, NonNullPtr<EncodingObject> encoding);
    static StringObject *create(const String &str, Encoding encoding);
    static StringObject *create(String &&str, Encoding encoding);
    static StringObject *create(const StringView &str, NonNullPtr<EncodingObject> encoding);

    const String &string() const { return data()->string; }

    static Value size_fn(Env *env, Value self, Args &&, Block *) {
        return Value::integer(static_cast<nat_int_t>(self.as_string()->char_count(env)));
    }

    static Value bytesize_fn(Env *env, Value self, Args &&, Block *) {
        auto bytesize = self.as_string()->bytesize();
        return Value::integer(bytesize);
    }

    const char *c_str() const { return data()->string.c_str(); }
    size_t bytesize() const { return data()->string.length(); }
    size_t length() const { return data()->string.length(); }
    size_t capacity() const { return data()->string.capacity(); }

    void set_str(const char *str) {
        data()->string.set_str(str);
    }

    void set_str(const char *str, size_t length) {
        data()->string.set_str(str, length);
    }

    void set_str(String &&str) {
        data()->string = std::move(str);
    }

    bool is_chilled() const { return data()->chilled != Chilled::None; }
    Chilled chilled() const { return data()->chilled; }
    void set_chilled(Chilled chilled) { data()->chilled = chilled; }
    void unset_chilled() { data()->chilled = Chilled::None; }

    bool valid_encoding() const;

    void update_validity(StringObject *other) {
        if (data()->validity == Validity::Valid)
            data()->validity = other->valid_encoding() ? Validity::Valid : Validity::Invalid;
        else
            // NOTE: Here we assume that it's *possible* for two invalid strings
            // to be combined in a way that produces a valid string.
            // I'm not sure if that's really possible though!
            data()->validity = Validity::Unknown;
    }

    void force_validity(Validity validity) {
        data()->validity = validity;
    }

    EncodingObject *encoding() const { return data()->encoding.ptr(); }
    Validity *validity_cache() const { return &data()->validity; }
    void set_byte(size_t offset, uint8_t byte) {
        data()->string[offset] = static_cast<char>(byte);
        data()->validity = Validity::Unknown;
    }
    void set_encoding(EncodingObject *encoding) { data()->encoding = encoding; }
    bool is_ascii_only() const;
    void assert_compatible_string(Env *, const StringObject *) const;
    void assert_valid_encoding(Env *) const;
    void assert_ascii_compatible_encoding(Env *) const;
    void assert_compatible_encoding_for_operation(Env *) const;
    EncodingObject *assert_compatible_string_and_update_encoding(Env *, StringObject *);

    void prepend_char(Env *, char);

    void append_char(char);
    void append(signed char);
    void append(unsigned char);
    void append(const char *);
    void append(const char *, size_t);
    void append(int);
    void append(long unsigned int);
    void append(long long int);
    void append(long int);
    void append(unsigned int);
    void append(double);
    void append(const String &);
    void append(const StringView &);
    void append(const StringObject *);
    void append(const SymbolObject *);
    void append(Value);

    void append_sprintf(const char *format, ...) {
        va_list args, args_copy;
        va_start(args, format);
        data()->string.append_vsprintf(format, args);
        va_end(args);
    }

    std::pair<bool, StringView> prev_char_result(size_t *) const;
    StringView prev_char(size_t *) const;
    StringView prev_char(Env *, size_t *) const;
    std::pair<bool, StringView> peek_char_result(size_t) const;
    std::pair<bool, StringView> next_char_result(size_t *) const;
    StringView peek_char(size_t) const;
    StringView next_char(size_t *) const;
    StringView next_char(Env *, size_t *) const;

    SymbolObject *to_symbol(Env *) const;
    Value to_sym(Env *) const;

    StringObject *inspect(Env *) const;

    StringObject &operator=(StringObject other) {
        this->data()->string = other.data()->string;
        this->data()->encoding = other.data()->encoding;
        return *this;
    }

    bool operator==(Value value) const {
        if (!value.is_string())
            return false;
        return *this == *(value.as_string());
    }

    bool operator==(const StringObject &value) const {
        return data()->string == value.data()->string;
    }

    bool operator!=(const StringObject &value) const {
        return data()->string != value.data()->string;
    }

    bool operator==(const String &str) const {
        return str == data()->string;
    }

    bool operator!=(const String &str) const {
        return str != data()->string;
    }

    bool operator==(const StringView &view) const {
        return view == data()->string;
    }

    bool operator!=(const StringView &view) const {
        return view != data()->string;
    }

    bool operator==(const char *str) const {
        return data()->string == str;
    }

    bool operator!=(const char *str) const {
        return data()->string != str;
    }

    void truncate(size_t length) {
        data()->string.truncate(length);
    }

    bool eql(Value) const;

    StringObject *to_s();

    bool is_char_boundary(size_t) const;
    bool is_empty() const { return data()->string.is_empty(); }

    StringObject *capitalize(Env *, Optional<Value>, Optional<Value>);
    Value clear(Env *);
    StringObject *downcase(Env *, Optional<Value> = {}, Optional<Value> = {});
    Value encode(Env *, Optional<Value> = {});
    size_t char_count(Env *) const;
    StringObject *swapcase(Env *, Optional<Value>, Optional<Value>);
    static Value try_convert(Env *, Value);
    StringObject *upcase(Env *, Optional<Value> = {}, Optional<Value> = {});
    Value downcase_in_place(Env *, Optional<Value> = {}, Optional<Value> = {});
    Value delete_prefix(Env *, Value);
    bool include(const char *) const;
    bool include(Env *, nat_int_t) const;
    Value ord(Env *) const;
    Value chomp_in_place(Env *, Optional<Value> = {});

    unsigned char at(size_t index) const {
        return data()->string.at(index);
    }

    template <typename... Args>
    static StringObject *format(const char *fmt, Args... args) {
        auto out = StringObject::create();
        format(out, fmt, args...);
        return out;
    }

    static void format(StringObject *out, const char *fmt) {
        for (const char *c = fmt; *c != 0; c++) {
            out->append_char(*c);
        }
    }

    template <typename T, typename... Args>
    static void format(StringObject *out, const char *fmt, T first, Args... rest) {
        for (const char *c = fmt; *c != 0; c++) {
            if (*c == '{' && *(c + 1) == '}') {
                out->append(first);
                format(out, c + 2, rest...);
                return;
            } else if (*c == '{' && *(c + 1) == 'v' && *(c + 2) == '}') {
                if constexpr (std::is_same_v<Value, std::remove_const<T>> || std::is_base_of_v<Object, std::remove_pointer_t<std::remove_const_t<T>>>)
                    out->append(cell_dbg_inspect(first));
                else
                    out->append(first);
                format(out, c + 3, rest...);
                return;
            } else {
                out->append_char(*c);
            }
        }
    }

    String dbg_inspect(int indent = 0) const;

    bool is_large() {
        return data()->string.capacity() >= 100;
    }

    class iterator {
    public:
        iterator(const StringObject *string, StringView view)
            : m_owner { string }
            , m_view { view } { }

        iterator operator++() {
            size_t byte_index = m_view.offset() + m_view.length();
            m_view = m_owner->next_char(&byte_index);
            return *this;
        }

        iterator operator++(int) {
            iterator i = *this;
            ++(*this);
            return i;
        }

        StringView operator*() const {
            return m_view;
        }

        friend bool operator==(const iterator &i1, const iterator &i2) {
            return i1.m_owner == i2.m_owner && i1.m_view == i2.m_view;
        }

        friend bool operator!=(const iterator &i1, const iterator &i2) {
            return i1.m_owner != i2.m_owner || i1.m_view != i2.m_view;
        }

    private:
        // cannot be heap-allocated, because the GC is not aware of it.
        void *operator new(size_t size) = delete;

        const StringObject *m_owner;
        StringView m_view;
    };

    iterator begin() const {
        size_t index = 0;
        auto view = next_char(&index);
        return iterator { this, view };
    }

    iterator end() const {
        return iterator { this, StringView(&data()->string, data()->string.length(), 0) };
    }

private:
    friend Rust::Status nat_rust_next_string_element(Env *, StringObject *, Rust::StringIteration, size_t *, std::exception_ptr *, uint64_t *) noexcept;

    struct Data {
        String string;
        NonNullPtr<EncodingObject> encoding;
        Chilled chilled;
        Validity validity;
    };

    static StringObject *allocate(ClassObject *klass, EncodingObject *encoding);

    StringObject() = delete;

    Data *data() const { return static_cast<Data *>(nat_rust_string_data(this)); }
};

}
