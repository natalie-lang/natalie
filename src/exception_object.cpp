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

extern "C" void nat_rust_init_exception_data(Rust::ExceptionData *, uint64_t) noexcept;
extern "C" void nat_rust_copy_exception_data(Rust::ExceptionData *, const Rust::ExceptionData *) noexcept;
extern "C" bool nat_rust_exception_matches_jump(const Rust::ExceptionData *, int64_t) noexcept;
extern "C" Rust::Status nat_rust_exception_backtrace(ExceptionObject *, bool locations, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_exception_set_backtrace(Env *, ExceptionObject *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_trace_exception_data(const Rust::ExceptionData *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

ExceptionObject::ExceptionObject()
    : ExceptionObject { GlobalEnv::the()->Object()->const_fetch("Exception"_s).as_class() } { }

ExceptionObject::ExceptionObject(ClassObject *klass)
    : ExceptionObject { klass, Value::nil() } { }

ExceptionObject::ExceptionObject(ClassObject *klass, Value message)
    : Object { Object::Type::Exception, klass } {
    nat_rust_init_exception_data(&m_data, nat_llvm_pack(message));
}

ExceptionObject::ExceptionObject(const ExceptionObject &other)
    : Object { other } {
    nat_rust_copy_exception_data(&m_data, &other.m_data);
}

extern "C" const Rust::ExceptionData *nat_rust_exception_data(const ExceptionObject *exception) noexcept {
    return &exception->m_data;
}

enum class RaiseInput : uint8_t {
    Other,
    Class,
    Exception,
    String,
};

enum class RaiseError : uint8_t {
    OnlyCause,
    ExpectedClassOrObject,
    ExpectedException,
};

extern "C" RaiseInput nat_rust_raise_input(uint64_t bits) noexcept {
    auto value = nat_llvm_unpack(bits);
    if (value.is_class())
        return RaiseInput::Class;
    if (value.is_exception())
        return RaiseInput::Exception;
    if (value.is_string())
        return RaiseInput::String;
    return RaiseInput::Other;
}

extern "C" Rust::Status nat_rust_raise_default_class(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(find_top_level_const(env, "RuntimeError"_s)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_raise_check_keywords(Env *env, HashObject *kwargs, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        env->ensure_no_extra_keywords(kwargs);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_raise_convert(Env *env, uint64_t receiver, uint64_t message, bool has_message, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto value = nat_llvm_unpack(receiver);
        auto argument = nat_llvm_unpack(message);
        Rust::CheckedExit exit;
        if (value.respond_to(env, "exception"_s))
            value = value.send(env, "exception"_s, Args { static_cast<size_t>(has_message), &argument }, nullptr, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(value) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_raise_new(Env *env, uint64_t klass, uint64_t message, bool has_message, bool coerce_exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto argument = nat_llvm_unpack(message);
        auto status = Object::new_checked(env, nat_llvm_unpack(klass), Args { static_cast<size_t>(has_message), &argument }, nullptr, native_exception, payload);
        if (status == Rust::Status::Ok && coerce_exception)
            *payload = nat_llvm_pack(nat_llvm_unpack(*payload).as_exception_or_raise(env));
        return status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_raise_argument_error(Env *env, RaiseError error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case RaiseError::OnlyCause:
            env->raise("ArgumentError", "only cause is given with no arguments");
        case RaiseError::ExpectedClassOrObject:
            env->raise("TypeError", "exception class/object expected");
        case RaiseError::ExpectedException:
            env->raise("TypeError", "exception object expected");
        }
        NAT_UNREACHABLE();
    },
        native_exception, payload);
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

ExceptionObject *ExceptionObject::create_for_raise(Env *env, Args &&args, ExceptionObject *current_exception) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_create_exception_for_raise(env, &args, current_exception, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_exception();
}

extern "C" Rust::Status nat_rust_exception_with_message(Env *, uint64_t, uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status with_message_checked(Env *env, Value self, Args &args, bool copy, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto has_message = args.size() == 1;
        auto message = has_message ? args[0] : Value::nil();
        return nat_rust_exception_with_message(env, nat_llvm_pack(self), nat_llvm_pack(message), has_message, copy, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ExceptionObject::initialize_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return with_message_checked(env, self, args, false, native_exception, payload);
}

Rust::Status ExceptionObject::exception_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return with_message_checked(env, self, args, true, native_exception, payload);
}

struct ExceptionClassName {
    bool named;
    bool runtime_error;
};

extern "C" Rust::Status nat_rust_exception_class_name(uint64_t exception, ExceptionClassName *info, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *klass = nat_llvm_unpack(exception).as_exception()->klass();
        info->named = klass->name().has_value();
        info->runtime_error = Value(klass) == GlobalEnv::the()->Object()->const_fetch("RuntimeError"_s);
        return nat_llvm_pack(StringObject::create(klass->inspect_module()));
    },
        native_exception, payload);
}

// Keep these tags in sync with ExceptionMessage in exception_object.rs.
enum class ExceptionMessage : uint8_t {
    ToS,
    Message,
    Inspect,
    Equal,
    Detailed,
    HighlightedDetail,
};

extern "C" Rust::Status nat_rust_exception_message(Env *, uint64_t, ExceptionMessage, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status exception_message_checked(Env *env, Value self, Args &args, ExceptionMessage operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto argument = Value::nil();
        if (operation == ExceptionMessage::Equal) {
            args.ensure_argc_is(env, 1);
            argument = args[0];
        } else if (operation == ExceptionMessage::Detailed) {
            auto kwargs = args.pop_keyword_hash();
            if (kwargs && kwargs->delete_key(env, "highlight"_s, nullptr).is_truthy())
                operation = ExceptionMessage::HighlightedDetail;
            args.ensure_argc_is(env, 0);
        } else {
            args.ensure_argc_is(env, 0);
        }
        return nat_rust_exception_message(env, nat_llvm_pack(self), operation, nat_llvm_pack(argument), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ExceptionObject::eq_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return exception_message_checked(env, self, args, ExceptionMessage::Equal, native_exception, payload);
}

Rust::Status ExceptionObject::inspect_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return exception_message_checked(env, self, args, ExceptionMessage::Inspect, native_exception, payload);
}

Rust::Status ExceptionObject::to_s_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return exception_message_checked(env, self, args, ExceptionMessage::ToS, native_exception, payload);
}

Rust::Status ExceptionObject::message_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return exception_message_checked(env, self, args, ExceptionMessage::Message, native_exception, payload);
}

Rust::Status ExceptionObject::detailed_message_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return exception_message_checked(env, self, args, ExceptionMessage::Detailed, native_exception, payload);
}

StringObject *ExceptionObject::to_s(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_exception_message(env, nat_llvm_pack(this), ExceptionMessage::ToS, NIL_VALUE, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_string();
}

extern "C" Rust::Status nat_rust_exception_render_backtrace(Backtrace *backtrace, bool locations, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(locations ? backtrace->to_ruby_backtrace_locations_array() : backtrace->to_ruby_array());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_exception_wrap_backtrace_string(uint64_t backtrace, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(ArrayObject::create({ nat_llvm_unpack(backtrace) })); }, native_exception, payload);
}

extern "C" bool nat_rust_value_is_backtrace_location(uint64_t value) noexcept {
    return nat_llvm_unpack(value).is_thread_backtrace_location();
}

extern "C" Rust::Status nat_rust_exception_invalid_backtrace(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status { env->raise("TypeError", "backtrace must be an Array of String or an Array of Thread::Backtrace::Location"); }, native_exception, payload);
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
    return nat_rust_exception_matches_jump(&m_data, match_break_point);
}

void ExceptionObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_exception_data(&m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

}
