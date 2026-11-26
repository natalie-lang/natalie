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

extern "C" Rust::Status nat_rust_allocate_array(uint64_t, size_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_copy_object_header(void *, const void *) noexcept;

ArrayObject *ArrayObject::allocate(ClassObject *klass, size_t capacity) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_allocate_array(nat_llvm_pack(klass), capacity, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_array();
}

ArrayObject *ArrayObject::create() {
    return allocate(GlobalEnv::the()->Array(), 10);
}

ArrayObject *ArrayObject::create(ClassObject *klass) {
    return allocate(klass, 10);
}

ArrayObject *ArrayObject::create(size_t initial_capacity) {
    return allocate(GlobalEnv::the()->Array(), initial_capacity);
}

ArrayObject *ArrayObject::create(std::initializer_list<Value> list) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *array = allocate(GlobalEnv::the()->Array(), list.size());
    for (auto v : list) {
        NAT_GC_GUARD_VALUE(v);
        array->storage().push(v);
    }
    return array;
}

ArrayObject *ArrayObject::create(const ArrayObject &other) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *array = allocate(other.klass(), 0);
    nat_rust_copy_object_header(array, &other);
    array->storage().concat(other.storage());
    return array;
}

ArrayObject *ArrayObject::create(size_t argc, const Value *args) {
    return create(argc, args, GlobalEnv::the()->Array());
}

ArrayObject *ArrayObject::create(size_t argc, const Value *args, ClassObject *klass) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *array = allocate(klass, argc);
    for (size_t i = 0; i < argc; i++)
        array->storage().push(args[i]);
    return array;
}

ArrayObject *ArrayObject::create(const Vector<Value> &other) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *array = allocate(GlobalEnv::the()->Array(), other.size());
    for (auto value : other)
        array->storage().push(value);
    return array;
}

ArrayObject *ArrayObject::create(const ArrayStorage &other) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *array = allocate(GlobalEnv::the()->Array(), other.size());
    array->storage().concat(other);
    return array;
}

ArrayObject *ArrayObject::create(ArrayStorage &&other) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *array = allocate(GlobalEnv::the()->Array(), 0);
    array->storage() = std::move(other);
    return array;
}

ArrayObject *ArrayObject::to_a() {
    if (klass() == GlobalEnv::the()->Array()) {
        return this;
    } else {
        return ArrayObject::create(storage());
    }
}

void ArrayObject::push(Value val) {
    NAT_GC_GUARD_VALUE(val);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    storage().push(val);
}

void ArrayObject::set(size_t index, Value value) {
    NAT_GC_GUARD_VALUE(value);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    if (index == storage().size()) {
        storage().push(value);
        return;
    }

    if (index > storage().size()) {
        storage().set_size(index, Value::nil());
        storage().push(value);
        return;
    }

    storage()[index] = value;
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

enum class PackEncoding : uint8_t {
    Unchanged,
    Utf8,
    Ascii,
};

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

extern "C" Rust::Status nat_rust_array_try_convert(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value ArrayObject::try_convert(Env *env, Value val) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_array_try_convert(env, nat_llvm_pack(val), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
