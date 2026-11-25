#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <algorithm>
#include <math.h>
#include <natalie/array_object.hpp>
#include <natalie/string_object.hpp>
#include <natalie/symbol_object.hpp>

namespace Natalie {

ArrayObject::ArrayObject(std::initializer_list<Value> list)
    : ArrayObject {} {
    m_vector.set_capacity(list.size());
    for (auto v : list) {
        NAT_GC_GUARD_VALUE(v);
        m_vector.push(v);
    }
}

ArrayObject *ArrayObject::to_a() {
    if (klass() == GlobalEnv::the()->Array()) {
        return this;
    } else {
        return ArrayObject::create(m_vector);
    }
}

void ArrayObject::push(Value val) {
    NAT_GC_GUARD_VALUE(val);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    m_vector.push(val);
}

void ArrayObject::set(size_t index, Value value) {
    NAT_GC_GUARD_VALUE(value);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    if (index == m_vector.size()) {
        m_vector.push(value);
        return;
    }

    if (index > m_vector.size()) {
        m_vector.set_size(index, Value::nil());
        m_vector.push(value);
        return;
    }

    m_vector[index] = value;
}

String ArrayObject::dbg_inspect(int indent) const {
    auto str = String::format("<ArrayObject {h} size={} data=[", this, size());
    for (size_t index = 0; index < size(); index++) {
        str.append_char('\n');
        str.append_char(' ', indent + 2);
        auto item = (*this)[index];
        str.append(item.dbg_inspect(indent + 2));
        if (index < size() - 1)
            str.append_char(',');
    }
    str.append("]>");
    return str;
}

Value ArrayObject::ltlt(Env *env, Value arg) {
    this->assert_not_frozen(env);
    push(arg);
    return this;
}

Value ArrayObject::sum(Env *env, Args &&args, Block *block) {
    // FIXME: this is not exactly the way ruby does it
    auto Enumerable = GlobalEnv::the()->Object()->const_fetch("Enumerable"_s).as_module();
    auto method_info = Enumerable->find_method(env, "sum"_s);
    return method_info.method()->call(env, this, std::move(args), block);
}

Value ArrayObject::any(Env *env, Args &&args, Block *block) {
    // FIXME: delegating to Enumerable#any? like this does not have the same semantics as MRI,
    // i.e. one can override Enumerable#any? in MRI and it won't affect Array#any?.
    bool regexp_pattern = args.size() > 0 && args[0].is_regexp();
    auto Enumerable = GlobalEnv::the()->Object()->const_fetch("Enumerable"_s).as_module();
    auto method_info = Enumerable->find_method(env, "any?"_s);
    auto result = method_info.method()->call(env, this, std::move(args), block);
    if (regexp_pattern)
        env->propagate_last_match_to_caller();
    return result;
}

// Keep these tags in sync with src/array_packer.rs.
enum class PackError : uint8_t {
    TooFewArguments,
    NilString,
    NotString,
    ShortPointerBuffer,
    UnicodeRange,
    NegativeCompression,
    OutsideString,
};

enum class PackEncoding : uint8_t {
    Unchanged,
    Utf8,
    Ascii,
};

extern "C" Rust::Status nat_rust_pack_error(Env *env, PackError error, uint64_t value, int64_t detail, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto object = nat_llvm_unpack(value);
        switch (error) {
        case PackError::TooFewArguments:
            env->raise("ArgumentError", "too few arguments");
        case PackError::NilString:
            env->raise("TypeError", "no implicit conversion of nil into String");
        case PackError::NotString:
            env->raise("TypeError", "no implicit conversion of {} into String", object.klass()->inspect_module());
        case PackError::ShortPointerBuffer:
            env->raise("ArgumentError", "too short buffer for P({} for {})", object.integer().to_nat_int_t(), detail);
        case PackError::UnicodeRange:
            env->raise("RangeError", "pack(U): value out of range");
        case PackError::NegativeCompression:
            env->raise("ArgumentError", "can't compress negative numbers");
        case PackError::OutsideString:
            env->raise("ArgumentError", "X outside of string");
        }
        NAT_UNREACHABLE();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_pack_finish(Env *env, StringObject *buffer, const char *bytes, size_t length, PackEncoding encoding, uint64_t associates, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        buffer->set_str(bytes ? bytes : "", length);
        if (encoding == PackEncoding::Utf8)
            buffer->set_encoding(EncodingObject::get(Encoding::UTF_8));
        else if (encoding == PackEncoding::Ascii)
            buffer->set_encoding(EncodingObject::get(Encoding::US_ASCII));
        auto associated = nat_llvm_unpack(associates);
        if (!associated.is_nil())
            buffer->ivar_set(env, "@__associated__"_s, associated);
        return nat_llvm_pack(buffer);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_pack(Env *, uint64_t, StringObject *, StringObject *, std::exception_ptr *, uint64_t *) noexcept;

Value ArrayObject::pack(Env *env, Value directives, Optional<Value> buffer_arg) {
    if (!directives.is_string())
        directives = directives.to_str(env);

    if (directives.as_string()->is_empty())
        return StringObject::create("", Encoding::US_ASCII);

    StringObject *buffer;
    if (buffer_arg) {
        auto value = buffer_arg.value();
        if (!value.is_string())
            env->raise("TypeError", "buffer must be String, not {}", value.klass()->inspect_module());
        if (value.is_frozen())
            env->raise("FrozenError", "can't modify frozen String: {}", value.inspected(env));
        buffer = value.as_string();
    } else {
        buffer = StringObject::create("", Encoding::ASCII_8BIT);
    }
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_array_pack(env, nat_llvm_pack(this), directives.as_string(), buffer, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ArrayObject::cycle(Env *env, Optional<Value> count, Block *block) {
    // FIXME: delegating to Enumerable#cycle like this does not have the same semantics as MRI,
    // i.e. one can override Enumerable#cycle in MRI and it won't affect Array#cycle.
    auto Enumerable = GlobalEnv::the()->Object()->const_fetch("Enumerable"_s).as_module();
    auto method_info = Enumerable->find_method(env, "cycle"_s);
    auto args = count ? Vector<Value> { count.value() } : Vector<Value> {};
    return method_info.method()->call(env, this, { std::move(args) }, block);
}

Value ArrayObject::none(Env *env, Args &&args, Block *block) {
    // FIXME: delegating to Enumerable#none? like this does not have the same semantics as MRI,
    // i.e. one can override Enumerable#none? in MRI and it won't affect Array#none?.
    bool regexp_pattern = args.size() > 0 && args[0].is_regexp();
    auto Enumerable = GlobalEnv::the()->Object()->const_fetch("Enumerable"_s).as_module();
    auto method_info = Enumerable->find_method(env, "none?"_s);
    auto result = method_info.method()->call(env, this, std::move(args), block);
    if (regexp_pattern)
        env->propagate_last_match_to_caller();
    return result;
}

Value ArrayObject::one(Env *env, Args &&args, Block *block) {
    // FIXME: delegating to Enumerable#one? like this does not have the same semantics as MRI,
    // i.e. one can override Enumerable#one? in MRI and it won't affect Array#one?.
    bool regexp_pattern = args.size() > 0 && args[0].is_regexp();
    auto Enumerable = GlobalEnv::the()->Object()->const_fetch("Enumerable"_s).as_module();
    auto method_info = Enumerable->find_method(env, "one?"_s);
    auto result = method_info.method()->call(env, this, std::move(args), block);
    if (regexp_pattern)
        env->propagate_last_match_to_caller();
    return result;
}

Value ArrayObject::to_h(Env *env, Block *block) {
    // FIXME: this is not exactly the way ruby does it
    auto Enumerable = GlobalEnv::the()->Object()->const_fetch("Enumerable"_s).as_module();
    auto method_info = Enumerable->find_method(env, "to_h"_s);
    return method_info.method()->call(env, this, {}, block);
}

Value ArrayObject::try_convert(Env *env, Value val) {
    auto to_ary = "to_ary"_s;

    if (val.is_array()) {
        return val;
    }

    if (!val.respond_to(env, to_ary)) {
        return Value::nil();
    }

    auto conversion = val.send(env, to_ary);

    if (conversion.is_array() || conversion.is_nil()) {
        return conversion;
    }

    auto original_item_class_name = val.klass()->inspect_module();
    auto new_item_class_name = conversion.klass()->inspect_module();
    env->raise(
        "TypeError",
        "can't convert {} to Array ({}#to_ary gives {})",
        original_item_class_name,
        original_item_class_name,
        new_item_class_name);
}

Value ArrayObject::zip(Env *env, Args &&args, Block *block) {
    // FIXME: this is not exactly the way ruby does it
    auto Enumerable = GlobalEnv::the()->Object()->const_fetch("Enumerable"_s).as_module();
    auto method_info = Enumerable->find_method(env, "zip"_s);
    return method_info.method()->call(env, this, std::move(args), block);
}
}
