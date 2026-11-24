#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <cstring>

namespace Natalie {

extern "C" void nat_rust_init_backtrace(void *) noexcept;
extern "C" void nat_rust_drop_backtrace(void *) noexcept;
extern "C" size_t nat_rust_backtrace_len(const void *) noexcept;
extern "C" void nat_rust_push_backtrace_frame(void *, const char *file, size_t file_len, const char *label, size_t label_len, size_t blocks, size_t line) noexcept;
extern "C" Rust::Status nat_rust_capture_backtrace(Env *, void *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_render_backtrace(const void *, ArrayObject *, bool locations, size_t start, size_t count, std::exception_ptr *, uint64_t *) noexcept;

struct CallerArguments {
    int64_t start;
    int64_t end;
    bool range;
    bool inclusive;
};

struct CallerWindow {
    size_t start;
    size_t count;
};

extern "C" Rust::Status nat_rust_select_caller(const void *, Env *, uint64_t start, uint64_t length, CallerWindow *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_read_caller_arguments(Env *env, uint64_t start_bits, uint64_t length_bits, size_t size, CallerArguments *arguments, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto start = nat_llvm_unpack(start_bits);
        auto length = nat_llvm_unpack(length_bits);
        if (length.is_nil() && start.is_range()) {
            auto *range = start.as_range();
            auto begin = range->begin();
            auto end = range->end();
            *arguments = {
                begin.is_nil() ? 0 : IntegerMethods::convert_to_nat_int_t(env, begin),
                end.is_nil() ? static_cast<int64_t>(size) : IntegerMethods::convert_to_nat_int_t(env, end),
                true,
                !range->exclude_end(),
            };
        } else {
            *arguments = {
                IntegerMethods::convert_to_nat_int_t(env, start),
                length.is_nil() ? INT64_MAX : IntegerMethods::convert_to_nat_int_t(env, length),
                false,
                false,
            };
        }
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_negative_caller_argument(Env *env, int64_t value, bool length, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ArgumentError", length ? "negative size ({})" : "negative level ({})", value);
    },
        native_exception, payload);
}

Backtrace::Backtrace() {
    nat_rust_init_backtrace(m_data);
}

Backtrace::~Backtrace() {
    nat_rust_drop_backtrace(m_data);
}

Backtrace *Backtrace::capture(Env *env) {
    auto *backtrace = new Backtrace;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_capture_backtrace(env, backtrace->m_data, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return backtrace;
}

extern "C" Rust::Status nat_rust_capture_backtrace_frame(void *data, const char *file, size_t line, size_t blocks, const Method *method, ModuleObject *module, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        String label = method ? method->name()
            : module          ? module->backtrace_name()
                              : String("<main>");
        nat_rust_push_backtrace_frame(data, file, std::strlen(file), label.c_str(), label.size(), blocks, line);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_append_backtrace_item(ArrayObject *array, const char *file, size_t file_len, const char *label, size_t label_len, size_t line, bool locations, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        String path { file, file_len };
        String name { label, label_len };
        if (locations)
            array->push(new Thread::Backtrace::LocationObject { name, path, line });
        else
            array->push(StringObject::format("{}:{}:in '{}'", path, line, name));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

ArrayObject *Backtrace::render(bool locations, size_t start, size_t count) {
    // The renderer borrows an interior pointer while Ruby allocation can
    // collect. Keep the owning cell visible on the native stack.
    Backtrace *volatile owner = this;
    auto *result = ArrayObject::create(count);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_render_backtrace(m_data, result, locations, start, count, &native_exception, &payload);
    static_cast<void>(owner);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

ArrayObject *Backtrace::to_ruby_array() {
    return render(false, 0, nat_rust_backtrace_len(m_data));
}

ArrayObject *Backtrace::to_ruby_backtrace_locations_array() {
    return render(true, 0, nat_rust_backtrace_len(m_data));
}

Value Backtrace::caller(Env *env, Value start, Value length, bool locations) {
    Backtrace *volatile owner = this;
    CallerWindow window;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_select_caller(m_data, env, nat_llvm_pack(start), nat_llvm_pack(length), &window, &native_exception, &payload);
    if (!Rust::unwrap(status, payload, native_exception))
        return Value::nil();
    return owner->render(locations, window.start, window.count);
}

TM::String Backtrace::dbg_inspect(int indent) const {
    return TM::String::format("<Backtrace {h} size={}>", this, nat_rust_backtrace_len(m_data));
}

}
