#include "natalie/bigint.hpp"
#include <stdexcept>

namespace Natalie {

extern "C" int nat_rust_shift_word_capacity(size_t, uint64_t, bool, bool) noexcept;
extern "C" int nat_rust_shift_words(const uint32_t *, size_t, uint64_t, bool, bool, uint32_t *) noexcept;

BigInt &BigInt::shift_assign(unsigned long long distance, bool left) {
    if (distance == 0 || m_data->size == 0)
        return *this;

    const auto negative = is_negative();
    const auto capacity = nat_rust_shift_word_capacity(m_data->size, distance, left, negative);
    if (capacity < 0)
        throw std::length_error("shift width too big");

    BigInt result;
    bigint_reserve(result.m_data, capacity);
    const auto written = nat_rust_shift_words(m_data->words, m_data->size, distance, left, negative, result.m_data->words);
    result.m_data->size = bigint_raw_truncate(result.m_data->words, written);
    result.m_data->neg = negative && result.m_data->size != 0;
    std::swap(*m_data, *result.m_data);
    return *this;
}

BigInt &BigInt::operator<<=(unsigned long long shift) {
    return shift_assign(shift, true);
}

BigInt &BigInt::operator>>=(unsigned long long shift) {
    return shift_assign(shift, false);
}

extern "C" double nat_rust_integer_words_to_double(const uint32_t *, size_t, bool) noexcept;

double BigInt::to_double() const {
    return nat_rust_integer_words_to_double(m_data->words, m_data->size, is_negative());
}

TM::String BigInt::to_string(int base) const {
    const auto size = bigint_write_size(m_data, base);
    // includes a space for possible `-` and one for the null terminator `\0`
    char buf[size];
    int _size = size;
    bigint_write_base(buf, &_size, m_data, base, 1);
    return TM::String(buf);
}

TM::String BigInt::to_binary() const {
    if (m_data->neg) {
        BigInt temp;
        bigint_cpy(temp.m_data, m_data);
        bigint_convert_to_twos_complement(temp.m_data, m_data->size + 1);
        return temp.to_binary();
    }

    return to_string(2);
}

BigInt &BigInt::operator/=(const BigInt &b) {
    BigInt remainder;
    bigint_div_mod(m_data, remainder.m_data, m_data, b.m_data);

    // Correct division result downwards if up-rounding happened,
    // (for non-zero remainder of sign different than the divisor).
    bool corr = (remainder != 0ll && ((remainder < 0ll) != (b < 0ll)));
    bigint_sub_word(m_data, m_data, corr ? 1 : 0);

    return *this;
}

BigInt &BigInt::operator%=(const BigInt &b) {
    bigint_mod(m_data, m_data, b.m_data);

    if (*this != 0ll && b.m_data->neg != m_data->neg)
        bigint_add(m_data, m_data, b.m_data);

    return *this;
}
}
