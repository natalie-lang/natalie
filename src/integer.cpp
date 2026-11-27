#include "natalie/integer.hpp"
#include "natalie/constants.hpp"
#include "natalie/macros.hpp"

namespace Natalie {

Integer::Integer(double other) {
    assert(other == ::floor(other));
    auto i = (nat_int_t)other;
    if (i >= NAT_MIN_FIXNUM && i <= NAT_MAX_FIXNUM)
        m_value = left_shift_with_undefined_behavior(i, 1) | 0x1;
    else
        m_value = (uintptr_t)BigInt(other).box();
}

Integer::Integer(const TM::String &other) {
    auto bigint = BigInt(other);
    if (bigint >= NAT_MIN_FIXNUM && bigint <= NAT_MAX_FIXNUM)
        m_value = left_shift_with_undefined_behavior(bigint.to_long_long(), 1) | 0x1;
    else
        m_value = (uintptr_t)bigint.box();
}

Integer::Integer(const BigInt &other) {
    if (other >= NAT_MIN_FIXNUM && other <= NAT_MAX_FIXNUM)
        m_value = left_shift_with_undefined_behavior(other.to_long_long(), 1) | 0x1;
    else
        m_value = (uintptr_t)BigInt(other).box();
}

Integer::Integer(BigInt &&other) {
    if (other >= NAT_MIN_FIXNUM && other <= NAT_MAX_FIXNUM)
        m_value = left_shift_with_undefined_behavior(other.to_long_long(), 1) | 0x1;
    else
        m_value = (uintptr_t)other.box();
}

bool Integer::is_negative() const {
    if (is_bignum())
        return bignum()->is_negative();
    return to_nat_int_t() < 0;
}

double Integer::to_double() const {
    if (is_bignum())
        return bigint_pointer()->to_double();
    else
        return static_cast<double>(to_nat_int_t());
}

TM::String Integer::to_string() const {
    if (is_bignum()) {
        return to_bigint().to_string();
    }
    return TM::String(to_nat_int_t());
}

}
