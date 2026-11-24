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

ExceptionObject *ExceptionObject::create_for_raise(Env *env, Args &&args, ExceptionObject *current_exception) {
    auto kwargs = args.pop_keyword_hash();
    auto cause = kwargs ? kwargs->remove(env, "cause"_s) : Optional<Value>();
    args.ensure_argc_between(env, 0, 3);
    auto klass = args.maybe_at(0);
    auto message = args.maybe_at(1);
    auto backtrace = args.maybe_at(2);

    if (!message && kwargs && !kwargs->is_empty())
        message = kwargs;
    else
        env->ensure_no_extra_keywords(kwargs);

    if (!klass && !message && cause)
        env->raise("ArgumentError", "only cause is given with no arguments");

    if (klass && klass->is_class() && !message)
        return _new(env, klass->as_class(), {}, nullptr).as_exception_or_raise(env);

    if (klass && !klass->is_class() && klass->respond_to(env, "exception"_s)) {
        Vector<Value> args;
        if (message) args.push(message.value());
        klass = klass->send(env, "exception"_s, std::move(args));
    }

    if (!klass && current_exception)
        klass = current_exception;

    if (!klass) {
        klass = find_top_level_const(env, "RuntimeError"_s);
        message = StringObject::create("");
    }

    if (!message) {
        Value arg = klass.value();
        if (arg.is_string()) {
            klass = find_top_level_const(env, "RuntimeError"_s).as_class();
            message = arg;
        } else if (arg.is_exception()) {
            return arg.as_exception();
        } else if (!arg.is_class()) {
            env->raise("TypeError", "exception class/object expected");
        }
    }

    Vector<Value> exception_args;
    if (message)
        exception_args.push(message.value());

    ExceptionObject *exception;
    if (klass->is_class()) {
        auto possible_exception = _new(env, klass->as_class(), { std::move(exception_args), false }, nullptr);
        if (!possible_exception.is_exception())
            env->raise("TypeError", "exception object expected");
        exception = possible_exception.as_exception();
    } else if (klass->is_exception())
        exception = klass->as_exception();
    else
        env->raise("TypeError", "exception class/object expected");

    if (cause && !cause->is_nil()) {
        if (!cause->is_exception())
            env->raise("TypeError", "exception object expected");
        exception->set_cause(cause->as_exception());
    }

    if (backtrace)
        exception->set_backtrace(env, backtrace.value());

    return exception;
}

Value ExceptionObject::initialize(Env *env, Optional<Value> message) {
    if (message)
        set_message(message.value());
    return this;
}

// static exception
Value ExceptionObject::exception(Env *env, ClassObject *klass, Optional<Value> message) {
    ExceptionObject *exc = nullptr;
    if (klass)
        exc = ExceptionObject::create(klass);
    else
        exc = ExceptionObject::create();
    return exc->initialize(env, message);
}

Value ExceptionObject::exception(Env *env, Optional<Value> val) {
    if (!val) return this;
    if (val.value() == this) return this;
    auto exc = clone(env).as_exception();
    exc->set_message(val.value());
    return exc;
}

bool ExceptionObject::eq(Env *env, Value other) {
    if (!other.is_exception()) return false;
    auto exc = other.as_exception();
    return m_klass == exc->m_klass && message(env).send(env, "=="_s, { exc->message(env) }).is_truthy() && backtrace(env).send(env, "=="_s, { exc->backtrace(env) }).is_truthy();
}

Value ExceptionObject::inspect(Env *env) {
    auto klassname = m_klass->inspect_module();
    auto msgstr = send(env, "to_s"_s);
    msgstr.assert_type(env, Object::Type::String, "String");
    if (msgstr.as_string()->is_empty())
        return StringObject::create(klassname);
    if (msgstr.as_string()->include(env, StringObject::create("\n")))
        return StringObject::format("#<{}: {}>", klassname, klassname);
    return StringObject::format("#<{}: {}>", klassname, msgstr);
}

StringObject *ExceptionObject::to_s(Env *env) {
    if (m_data.message.is_nil()) {
        return StringObject::create(m_klass->inspect_module());
    } else if (m_data.message.is_string()) {
        return m_data.message.as_string();
    }
    auto msgstr = m_data.message.send(env, "to_s"_s);
    msgstr.assert_type(env, Object::Type::String, "String");
    return msgstr.as_string();
}

Value ExceptionObject::message(Env *env) {
    return send(env, "to_s"_s);
}

Value ExceptionObject::detailed_message(Env *env, Args &&args) {
    auto kwargs = args.pop_keyword_hash();
    const auto highlight = kwargs ? kwargs->delete_key(env, "highlight"_s, nullptr).is_truthy() : false;
    args.ensure_argc_is(env, 0);

    auto message = send(env, "message"_s).as_string();
    if (message->is_empty()) {
        if (klass() == find_top_level_const(env, "RuntimeError"_s).as_class()) {
            message->set_str("unhandled exception");
        } else {
            message->set_str(klass()->inspect_module().c_str());
        }
        if (highlight)
            message = StringObject::format("\e[1;4m{}\e[m", message);
        return message;
    }

    if (!klass()->name())
        return message;

    const char *fmt = highlight ? "\e[1m{} (\e[1;4m{}\e[m\e[1m)\e[m" : "{} ({})";
    return StringObject::format(fmt, message, klass()->inspect_module());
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

extern "C" Rust::Status nat_rust_exception_invalid_backtrace(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status { env->raise("TypeError", "backtrace must be Array of String"); }, native_exception, payload);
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

Value ExceptionObject::match_rescue_array(Env *env, Value ary) {
    // NOTE: Even though LocalJumpError is a StandardError, we only
    // want it to match if it was explicitly given in the array,
    // since it's special and controls how `break` works.
    bool match_local_jump_error = false;
    for (auto klass : *ary.as_array()) {
        if (klass.is_class()) {
            auto name = klass.as_class()->name();
            if (name && name.value() == "LocalJumpError")
                match_local_jump_error = true;
        }
    }
    if (!match_local_jump_error && m_data.jump_type != LocalJumpErrorType::None)
        return Value::False();

    for (auto klass : *ary.as_array()) {
        if (klass.send(env, "==="_s, { this }).is_truthy())
            return Value::True();
    }
    return Value::False();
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
