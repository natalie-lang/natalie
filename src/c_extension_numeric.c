#include "../include/natalie/cext/ruby.h"

extern uint32_t nat_cext_integer_bits(VALUE);
extern bool nat_cext_integer_magnitude_bit(VALUE, uint32_t);
extern bool nat_cext_integer_negative(VALUE);
extern bool nat_cext_integer_negative_power_of_two(VALUE);

size_t rb_absint_size(VALUE value, int *leading_zero_bits) {
    uint32_t bits = nat_cext_integer_bits(rb_to_int(value));
    int remainder = bits % CHAR_BIT;
    if (leading_zero_bits)
        *leading_zero_bits = remainder ? CHAR_BIT - remainder : 0;
    return bits / CHAR_BIT + (remainder != 0);
}

int rb_integer_pack(VALUE value, void *words, size_t word_count, size_t word_size, size_t nails, int flags) {
    int word_order = flags & (INTEGER_PACK_MSWORD_FIRST | INTEGER_PACK_LSWORD_FIRST);
    int byte_order = flags & (INTEGER_PACK_MSBYTE_FIRST | INTEGER_PACK_LSBYTE_FIRST | INTEGER_PACK_NATIVE_BYTE_ORDER);
    const int supported = INTEGER_PACK_BIG_ENDIAN | INTEGER_PACK_LITTLE_ENDIAN | INTEGER_PACK_NATIVE_BYTE_ORDER | INTEGER_PACK_2COMP | INTEGER_PACK_FORCE_GENERIC_IMPLEMENTATION;
    if ((flags & ~supported) || (word_order != INTEGER_PACK_MSWORD_FIRST && word_order != INTEGER_PACK_LSWORD_FIRST && (word_order || word_count > 1)))
        rb_raise(rb_eArgError, "invalid integer pack word order or flags");
    if (byte_order != INTEGER_PACK_MSBYTE_FIRST && byte_order != INTEGER_PACK_LSBYTE_FIRST && byte_order != INTEGER_PACK_NATIVE_BYTE_ORDER)
        rb_raise(rb_eArgError, "invalid integer pack byte order");
    if (!word_size || word_size > SIZE_MAX / CHAR_BIT || nails >= word_size * CHAR_BIT || word_count > SIZE_MAX / (word_size * CHAR_BIT))
        rb_raise(rb_eArgError, "invalid integer pack buffer size");

    VALUE integer = rb_to_int(value);
    size_t magnitude_bits = nat_cext_integer_bits(integer);
    size_t word_bits = word_size * CHAR_BIT - nails;
    size_t capacity = word_count * word_bits;
    bool negative = nat_cext_integer_negative(integer);
    bool complement = negative && (flags & INTEGER_PACK_2COMP);
    bool carry = complement;
    bool most_significant_byte_first = byte_order == INTEGER_PACK_MSBYTE_FIRST;
#ifdef WORDS_BIGENDIAN
    most_significant_byte_first |= byte_order == INTEGER_PACK_NATIVE_BYTE_ORDER;
#endif
    unsigned char *output = words;
    for (size_t word = 0; word < word_count; ++word) {
        size_t word_offset = (word_order == INTEGER_PACK_MSWORD_FIRST ? word_count - 1 - word : word) * word_size;
        for (size_t byte = 0; byte < word_size; ++byte) {
            unsigned char packed = 0;
            for (size_t bit = 0; bit < CHAR_BIT && byte * CHAR_BIT + bit < word_bits; ++bit) {
                size_t position = word * word_bits + byte * CHAR_BIT + bit;
                bool set = position < magnitude_bits && nat_cext_integer_magnitude_bit(integer, (uint32_t)position);
                if (complement) {
                    bool inverted = !set;
                    set = inverted != carry;
                    carry = inverted && carry;
                }
                packed |= (unsigned char)set << bit;
            }
            size_t byte_offset = most_significant_byte_first ? word_size - 1 - byte : byte;
            output[word_offset + byte_offset] = packed;
        }
    }

    if (!magnitude_bits)
        return 0;
    bool overflow = magnitude_bits > capacity;
    if (overflow && complement && magnitude_bits - 1 == capacity && nat_cext_integer_negative_power_of_two(integer))
        overflow = false;
    int result = overflow ? 2 : 1;
    return negative ? -result : result;
}
