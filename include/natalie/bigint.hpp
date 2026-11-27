#pragma once

// https://github.com/983/bigint

#include "bigint.h"
#include "natalie/gc/cell.hpp"
#include "natalie/object.hpp"
#include "tm/string.hpp"

#include <algorithm>
#include <cfloat>
#include <limits>
#include <math.h>
#include <stdlib.h>
#include <type_traits>

namespace Natalie {

extern "C" void *nat_rust_box_bigint(bigint *) noexcept;

// A bigint value. Heap Integers are Rust objects (src/bignum.rs) whose
// payload is a bigint laid out like this class.
class BigInt {
public:
    BigInt() {
        bigint_init(m_data);
    }

    BigInt(const bigint_word *words, int count, bool negative)
        : BigInt() {
        count = bigint_raw_truncate(words, count);
        if (!count)
            return;
        bigint_reserve(m_data, count);
        memcpy(m_data->words, words, static_cast<size_t>(count) * sizeof(bigint_word));
        m_data->size = count;
        m_data->neg = negative;
    }

    BigInt(int b) {
        bigint_init(m_data);
        bigint_from_int(m_data, b);
    }

    template <typename T>
    explicit BigInt(T b) {
        bigint_init(m_data);
        typename std::make_unsigned<T>::type x;
        if constexpr (std::is_signed_v<T>) {
            x = std::abs(b);
        } else {
            x = b;
        }
        int n = std::max((long unsigned)1, sizeof(x) / sizeof(bigint_word));
        bigint_reserve(m_data, n);
        bigint_raw_zero(m_data->words, 0, n);
        memcpy(m_data->words, &x, sizeof(x));
        m_data->size = bigint_raw_truncate(m_data->words, n);
        if constexpr (std::is_signed_v<T>) {
            bigint_set_neg(m_data, b < 0);
        }
    }

    explicit BigInt(double b) {
        int len = snprintf(nullptr, 0, "%.0f", b);
        char buf[len + 1];
        snprintf(buf, len + 1, "%.0f", b);
        bigint_init(m_data);
        bigint_from_str_base(m_data, buf, 10);
    }

    BigInt(const char *s, int base = 10) {
        bigint_init(m_data);
        bigint_from_str_base(m_data, s, base);
    }

    BigInt(const TM::String &s, int base = 10) {
        bigint_init(m_data);
        bigint_from_str_base(m_data, s.c_str(), base);
    }

    BigInt(const BigInt &b) {
        bigint_init(m_data);
        bigint_cpy(m_data, b.m_data);
    }

    BigInt &operator=(const BigInt &b) {
        bigint_cpy(m_data, b.m_data);
        return *this;
    }

    ~BigInt() {
        bigint_free(m_data);
    }

    bool operator==(const BigInt &b) const { return bigint_cmp(m_data, b.m_data) == 0; }
    bool operator<=(long long b) const { return bigint_cmp(m_data, BigInt(b).m_data) <= 0; }
    bool operator>=(long long b) const { return bigint_cmp(m_data, BigInt(b).m_data) >= 0; }

    long to_long() const {
        char buf[32];
        bigint_write(buf, 32, m_data);
        return strtol(buf, nullptr, 10);
    }

    long long to_long_long() const {
        char buf[32];
        bigint_write(buf, 32, m_data);
        return strtoll(buf, nullptr, 10);
    }

    inline bool is_negative() const { return m_data->neg == 1; }

    double to_double() const;
    TM::String to_string(int base = 10) const;

    // A heap Integer that takes over these words, leaving this empty.
    void *box() { return nat_rust_box_bigint(m_data); }

private:
    bigint m_data[1];
};

}
