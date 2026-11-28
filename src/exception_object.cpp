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

// Operation 0 is ExceptionMessage::ToS in exception_object.rs.
extern "C" Rust::Status nat_rust_exception_message(Env *, uint64_t, uint8_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_exception_render_backtrace(Backtrace *backtrace, bool locations, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(locations ? backtrace->to_ruby_backtrace_locations_array() : backtrace->to_ruby_array());
    },
        native_exception, payload);
}

}
