#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <cstddef>
#include <type_traits>

namespace Natalie {

static_assert(std::is_standard_layout_v<Rust::ExceptionData>);
static_assert(sizeof(Rust::ExceptionData) == 56);
static_assert(alignof(Rust::ExceptionData) == 8);
static_assert(offsetof(Rust::ExceptionData, break_point) == 40);
static_assert(offsetof(Rust::ExceptionData, jump_type) == 48);
static_assert(static_cast<int>(LocalJumpErrorType::Return) == 1
    && static_cast<int>(LocalJumpErrorType::None) == 2);

extern "C" Rust::Status nat_rust_new_exception(uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" bool nat_rust_exception_matches_jump(const Rust::ExceptionData *, int64_t) noexcept;
extern "C" Rust::Status nat_rust_exception_backtrace(ExceptionObject *, bool locations, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_exception_set_backtrace(Env *, ExceptionObject *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

ExceptionObject *ExceptionObject::create() {
    return create(GlobalEnv::the()->Object()->const_fetch("Exception"_s).as_class());
}

ExceptionObject *ExceptionObject::create(ClassObject *klass) {
    return create(klass, Value::nil());
}

ExceptionObject *ExceptionObject::create(ClassObject *klass, Value message) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_new_exception(nat_llvm_pack(klass), nat_llvm_pack(message), &native_exception, &payload);
    return reinterpret_cast<ExceptionObject *>(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_exception_for_raise(Env *, const Args *, size_t, HashObject *, uint64_t cause, bool has_cause, ExceptionObject *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_create_exception_for_raise(Env *env, Args *args, ExceptionObject *current_exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *kwargs = args->pop_keyword_hash();
        auto cause = kwargs ? kwargs->remove(env, "cause"_s) : Optional<Value>();
        args->ensure_argc_between(env, 0, 3);
        if (kwargs && kwargs->is_empty())
            kwargs = nullptr;

        // The cause has been removed from the argument hash. Keep it visible
        // while exception conversion or initialization calls back into Ruby.
        uint64_t volatile cause_owner = nat_llvm_pack(cause.value_or(Value::nil()));
        auto status = nat_rust_exception_for_raise(env, args, args->size(), kwargs, cause_owner, cause.has_value(), current_exception, native_exception, payload);
        static_cast<void>(cause_owner);
        return status;
    },
        native_exception, payload);
}

// Operation 0 is ExceptionMessage::ToS in exception_object.rs.
extern "C" Rust::Status nat_rust_exception_message(Env *, uint64_t, uint8_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

StringObject *ExceptionObject::to_s(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_exception_message(env, nat_llvm_pack(this), 0, NIL_VALUE, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_string();
}

extern "C" Rust::Status nat_rust_exception_render_backtrace(Backtrace *backtrace, bool locations, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(locations ? backtrace->to_ruby_backtrace_locations_array() : backtrace->to_ruby_array());
    },
        native_exception, payload);
}

static Value exception_backtrace(ExceptionObject *exception, bool locations) {
    // Backtrace rendering allocates Ruby objects while Rust holds the payload.
    ExceptionObject *volatile owner = exception;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_exception_backtrace(exception, locations, &native_exception, &payload);
    static_cast<void>(owner);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ExceptionObject::backtrace(Env *) {
    return exception_backtrace(this, false);
}

Value ExceptionObject::backtrace_locations() {
    return exception_backtrace(this, true);
}

Value ExceptionObject::set_backtrace(Env *env, Value backtrace) {
    ExceptionObject *volatile owner = this;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_exception_set_backtrace(env, this, nat_llvm_pack(backtrace), &native_exception, &payload);
    static_cast<void>(owner);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool ExceptionObject::is_local_jump_error_with_break_point(nat_int_t match_break_point) const {
    return nat_rust_exception_matches_jump(nat_rust_exception_data(this), match_break_point);
}

}
