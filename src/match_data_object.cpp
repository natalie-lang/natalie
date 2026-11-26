#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" OnigRegion *nat_rust_match_data_region(const void *) noexcept;
extern "C" StringObject *nat_rust_match_data_subject(const void *) noexcept;
extern "C" Object *nat_rust_match_data_regexp(const void *) noexcept;

extern "C" OnigRegion *nat_rust_copy_match_region(const OnigRegion *source) noexcept {
    auto *copy = onig_region_new();
    if (!copy)
        return nullptr;
    onig_region_copy(copy, source);
    if (copy->num_regs != source->num_regs) {
        onig_region_free(copy, true);
        return nullptr;
    }
    return copy;
}

extern "C" bool nat_rust_match_inputs_equal(const void *left, const void *right) noexcept {
    auto *left_subject = nat_rust_match_data_subject(left);
    auto *right_subject = nat_rust_match_data_subject(right);
    auto *left_regexp = nat_rust_match_data_regexp(left);
    auto *right_regexp = nat_rust_match_data_regexp(right);
    return left_subject && right_subject && left_subject->eql(right_subject)
        && left_regexp && right_regexp && regexp_equal(left_regexp, right_regexp);
}

extern "C" Rust::Status nat_rust_match_hash_inputs(Env *env, const void *match, int64_t *regexp_digest, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *regexp = nat_rust_match_data_regexp(match);
        *regexp_digest = regexp ? regexp_hash(env, regexp).integer().to_nat_int_t() : 0;
        auto *subject = nat_rust_match_data_subject(match);
        return subject ? HashKeyHandler<TM::String>::hash(subject->string()) : 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_append_capture_number(uint64_t output, size_t number, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(output).as_string()->append(number);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_append_inspected(Env *env, uint64_t output, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(output).as_string()->append(nat_llvm_unpack(value).inspected(env));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" size_t nat_rust_match_named_count(const void *match) noexcept {
    auto *regexp = nat_rust_match_data_regexp(match);
    return regexp ? onig_number_of_names(regexp_compiled(regexp)) : 0;
}

extern "C" Rust::Status nat_rust_match_list_names(Env *env, const void *match, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *regexp = nat_rust_match_data_regexp(match);
        return nat_llvm_pack(regexp ? regexp_names(env, regexp) : Value(ArrayObject::create()));
    },
        native_exception, payload);
}

extern "C" bool nat_rust_match_key_at(uint64_t keys, size_t index, uint64_t *value) noexcept {
    const auto *array = nat_llvm_unpack(keys).as_array();
    if (index >= array->size())
        return false;
    *value = nat_llvm_pack((*array)[index]);
    return true;
}

extern "C" Rust::Status nat_rust_match_symbolize_key(Env *env, uint64_t name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(name).as_string()->to_sym(env));
    },
        native_exception, payload);
}

// The group number for a capture name, or -1 when there's no such group and
// missing_ok is set.
extern "C" Rust::Status nat_rust_lookup_capture_name(Env *env, const void *match, uint64_t name_bits, bool missing_ok, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&]() -> uint64_t {
        auto name = nat_llvm_unpack(name_bits);
        if (!name.is_string() && !name.is_symbol())
            return static_cast<uint64_t>(-1);
        const auto &bytes = name.is_string() ? name.as_string()->string() : name.as_symbol()->string();
        const auto *begin = reinterpret_cast<const UChar *>(bytes.c_str());
        auto *regexp = nat_rust_match_data_regexp(match);
        auto index = onig_name_to_backref_number(regexp_compiled(regexp), begin, begin + bytes.size(), nat_rust_match_data_region(match));
        if (index < 0) {
            if (!missing_ok)
                env->raise("IndexError", "undefined group name reference: {}", bytes);
            return static_cast<uint64_t>(-1);
        }
        return static_cast<uint64_t>(index);
    },
        native_exception, payload);
}

}
