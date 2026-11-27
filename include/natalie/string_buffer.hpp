#pragma once

#include <new>
#include <string.h>

#include "tm/string.hpp"
#include "tm/string_view.hpp"

namespace Natalie {

struct StringBuffer;

extern "C" bool nat_rust_string_buffer_reserve(StringBuffer *, size_t) noexcept;
extern "C" bool nat_rust_string_buffer_set(StringBuffer *, const char *, size_t) noexcept;
extern "C" bool nat_rust_string_buffer_insert(StringBuffer *, size_t, const char *, size_t) noexcept;
extern "C" void nat_rust_string_buffer_truncate(StringBuffer *, size_t) noexcept;

// The bytes of a String, owned by src/string_buffer.rs: a malloc'd block
// with a NUL after the content, or null before the first write.
struct StringBuffer {
    char *bytes;
    size_t byte_length;
    size_t byte_capacity;

    const char *c_str() const { return bytes ? bytes : ""; }
    size_t size() const { return byte_length; }
    size_t length() const { return byte_length; }
    size_t capacity() const { return byte_capacity; }
    bool is_empty() const { return byte_length == 0; }

    char &operator[](size_t index) { return bytes[index]; }
    char at(size_t index) const {
        assert(index < byte_length);
        return bytes[index];
    }

    TM::StringView view() const { return TM::StringView(c_str(), 0, byte_length); }
    TM::String to_string() const { return TM::String(c_str(), byte_length); }

    void reserve(size_t capacity) { check(nat_rust_string_buffer_reserve(this, capacity)); }
    void set_str(const char *source, size_t length) { check(nat_rust_string_buffer_set(this, source, length)); }
    void set_str(const char *source) { set_str(source, strlen(source)); }
    void set_str(const TM::String &source) { set_str(source.c_str(), source.size()); }
    void insert(size_t at, const char *source, size_t length) { check(nat_rust_string_buffer_insert(this, at, source, length)); }
    void append(const char *source, size_t length) { insert(byte_length, source, length); }
    void append(const char *source) { append(source, strlen(source)); }
    void append(const TM::String &source) { append(source.c_str(), source.size()); }
    void append(const TM::StringView &source) {
        if (!source.is_empty())
            append(source.dangerous_pointer_to_underlying_data(), source.size());
    }
    void append_char(char c) { append(&c, 1); }
    void prepend_char(char c) { insert(0, &c, 1); }
    void truncate(size_t length) { nat_rust_string_buffer_truncate(this, length); }

    bool operator==(const TM::String &other) const { return byte_length == other.size() && memcmp(c_str(), other.c_str(), byte_length) == 0; }
    bool operator==(const StringBuffer &other) const { return byte_length == other.byte_length && memcmp(c_str(), other.c_str(), byte_length) == 0; }
    bool operator==(const char *other) const { return byte_length == strlen(other) && memcmp(c_str(), other, byte_length) == 0; }

private:
    static void check(bool ok) {
        if (!ok)
            throw std::bad_alloc {};
    }
};

}
