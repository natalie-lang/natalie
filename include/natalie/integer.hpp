#pragma once

#include "natalie/bigint.hpp"
#include "natalie/constants.hpp"
#include "natalie/macros.hpp"
#include "natalie/types.hpp"
#include "tm/optional.hpp"
#include "tm/string.hpp"

#include <math.h>

namespace Natalie {

class Integer {
public:
    Integer(nat_int_t other) {
        if (other >= NAT_MIN_FIXNUM && other <= NAT_MAX_FIXNUM)
            m_value = left_shift_with_undefined_behavior(other, 1) | 0x1;
        else
            m_value = (uintptr_t)BigInt(other).box();
    }

    Integer(long other) {
        if (other >= NAT_MIN_FIXNUM && other <= NAT_MAX_FIXNUM)
            m_value = left_shift_with_undefined_behavior(static_cast<nat_int_t>(other), 1) | 0x1;
        else
            m_value = (uintptr_t)BigInt(other).box();
    }

    Integer(int other) {
        m_value = left_shift_with_undefined_behavior(static_cast<nat_int_t>(other), 1) | 0x1;
    }

    explicit Integer(Object *bignum)
        : m_value((uintptr_t)bignum) { }

    // This is hacky, but we need an Integer representation that
    // is all zeros so Value nullptr works. :-)
    static Integer null() {
        auto i = Integer(0);
        i.m_value = 0;
        return i;
    }

    Integer() { }
    Integer(double);
    Integer(const BigInt &);
    Integer(BigInt &&);
    Integer(const TM::String &);

    static bool will_multiplication_overflow(nat_int_t, nat_int_t);

    // Other
    bool is_zero() const { return m_value == 1; }
    bool equals(const Integer other) const {
        if (is_fixnum() || other.is_fixnum())
            return m_value == other.m_value;
        return *bignum() == *other.bignum();
    }
    bool is_fixnum() const { return (m_value & 0x1) == 0x1; }
    bool is_bignum() const { return (m_value & 0x1) == 0x0; }
    bool is_negative() const;
    double to_double() const;
    TM::String to_string() const;

    BigInt to_bigint() const {
        if (is_bignum())
            return *bignum();
        else
            return BigInt(to_nat_int_t());
    }

    nat_int_t to_nat_int_t() const {
        if (is_fixnum())
            return static_cast<nat_int_t>(m_value) >> 1;
        else if (*bignum() >= LLONG_MIN && *bignum() <= LLONG_MAX)
            return bignum()->to_long_long();
        else
            NAT_UNREACHABLE();
    }

    TM::Optional<nat_int_t> to_nat_int_t_or_none() const {
        if (is_fixnum())
            return static_cast<nat_int_t>(m_value) >> 1;
        else if (*bignum() >= LLONG_MIN && *bignum() <= LLONG_MAX)
            return bignum()->to_long_long();
        else
            return TM::Optional<nat_int_t> {};
    }

    BigInt *bigint_pointer() const {
        if (!is_bignum())
            return nullptr;
        return bignum();
    }

private:
    friend Value;

    // The bigint payload of a heap Integer, which follows its 48-byte header.
    BigInt *bignum() const { return reinterpret_cast<BigInt *>(m_value + 48); }

    __attribute__((no_sanitize("undefined"))) static nat_int_t left_shift_with_undefined_behavior(nat_int_t x, nat_int_t y) {
        return x << y; // NOLINT
    }
    // The least significant bit is used to tag the pointer as either
    // an immediate value (63 bits) or a pointer to a BigInt.
    // If bit is 1, then shift the value to the right to get the actual
    // 63-bit number. If the bit is 0, then treat the value as a BigInt*.
    uintptr_t m_value { 0x1 };
};

Integer operator+(const long long &, const Integer);
Integer operator-(const long long &, const Integer);
Integer operator*(const long long &, const Integer);
Integer operator/(const long long &, const Integer);
Integer operator<(const long long &, const Integer);
Integer operator>(const long long &, const Integer);
Integer operator<=(const long long &, const Integer);
Integer operator>=(const long long &, const Integer);
Integer operator==(const long long &, const Integer);
Integer operator!=(const long long &, const Integer);
Integer pow(Integer, Integer);
Integer abs(const Integer);
}
