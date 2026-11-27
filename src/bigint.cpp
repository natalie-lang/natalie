#include "natalie/bigint.hpp"

namespace Natalie {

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

}
