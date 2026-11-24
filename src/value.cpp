#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/object_type.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

Value::Value(nat_int_t integer)
    : Value { Integer(integer) } { }

Value::Value(const Integer integer)
    : m_value { integer.m_value } { }

Value Value::integer(TM::String &&str) {
    return Integer(std::move(str));
}

#define PROFILED_SEND(type)                                                             \
    static auto is_profiled = NativeProfiler::the()->enabled();                         \
    NativeProfilerEvent *event = nullptr;                                               \
    if (is_profiled) {                                                                  \
        auto classnameOf = [](Value val) -> String {                                    \
            auto maybe_classname = val.klass()->name();                                 \
            if (maybe_classname.has_value())                                            \
                return maybe_classname.value();                                         \
            else                                                                        \
                return String("Anonymous");                                             \
        };                                                                              \
        auto event_name = String::format("{}.{}(", classnameOf(*this), name->string()); \
        for (size_t i = 0; i < args.size(); ++i) {                                      \
            if (i > 0)                                                                  \
                event_name.append_char(',');                                            \
            event_name.append(classnameOf(args[i]));                                    \
        }                                                                               \
        event_name.append_char(')');                                                    \
        event = NativeProfilerEvent::named(type, event_name)->start_now();              \
    }                                                                                   \
    Defer log_event([&]() {                                                             \
        auto source_filename = env->file();                                             \
        auto source_line = env->line();                                                 \
        if (is_profiled)                                                                \
            NativeProfiler::the()->push(event->end_now());                              \
    });

// FIXME: this doesn't check method visibility, but no tests are failing yet :-)
Value Value::immediate_send(Env *env, SymbolObject *name, Args &&args, Block *block, MethodVisibility visibility, Rust::CheckedExit *exit) {
    auto method_info = klass()->find_method(env, name);
    if (!method_info.is_defined()) {
        // FIXME: store missing reason on current thread
        GlobalEnv::the()->set_method_missing_reason(MethodMissingReason::Undefined);
        return Rust::dispatch_missing(env, *this, name, std::move(args), block, true, exit);
    }

    args.pop_empty_keyword_hash();
    return method_info.method()->call(env, *this, std::move(args), block, exit);
}

extern "C" Rust::Status nat_rust_dispatch_missing(Env *, uint64_t receiver, SymbolObject *, uint64_t hook, Args *, Block *, bool immediate, Rust::CheckedExit *, std::exception_ptr *, uint64_t *) noexcept;

Value Rust::dispatch_missing(Env *env, Value receiver, SymbolObject *name, Args &&args, Block *block, bool immediate, CheckedExit *exit) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_dispatch_missing(env, nat_llvm_pack(receiver), name, nat_llvm_pack("method_missing"_s), &args, block, immediate, exit, &native_exception, &payload);
    return nat_llvm_unpack(unwrap(status, payload, native_exception));
}

// Keep these tags in sync with BuiltinClass in src/object.rs.
enum class BuiltinClass : uint32_t {
    Integer,
    Nil,
    True,
    False,
};

extern "C" ClassObject *nat_rust_builtin_class(BuiltinClass type) noexcept {
    auto *global = GlobalEnv::the();
    switch (type) {
    case BuiltinClass::Integer:
        return global->Integer();
    case BuiltinClass::Nil:
        return global->Object()->const_fetch("NilClass"_s).as_class();
    case BuiltinClass::True:
        return global->Object()->const_fetch("TrueClass"_s).as_class();
    case BuiltinClass::False:
        return global->Object()->const_fetch("FalseClass"_s).as_class();
    }
    NAT_UNREACHABLE();
}

extern "C" ClassObject *nat_rust_value_class(uint64_t) noexcept;
extern "C" ClassObject *nat_rust_value_singleton_class(uint64_t) noexcept;

ClassObject *Value::klass() const {
    return nat_rust_value_class(nat_llvm_pack(*this));
}

ClassObject *Value::singleton_class() const {
    return nat_rust_value_singleton_class(nat_llvm_pack(*this));
}

ClassObject *Value::singleton_class(Env *env) {
    return Object::singleton_class(env, *this);
}

StringObject *Value::to_str(Env *env) {
    if (is_string())
        return as_string();

    auto to_str = "to_str"_s;
    if (!respond_to(env, to_str))
        env->raise_type_error(*this, "String");

    auto result = send(env, to_str);

    if (result.is_string())
        return result.as_string();

    env->raise(
        "TypeError", "can't convert {} to String ({}#to_str gives {})",
        klass()->inspect_module(),
        klass()->inspect_module(),
        result.klass()->inspect_module());
}

// This is just like Value::to_str, but it raises more consistent error messages.
// We still need the old error messages because CRuby is inconsistent. :-(
StringObject *Value::to_str2(Env *env) {
    if (is_string())
        return as_string();

    auto to_str = "to_str"_s;
    if (!respond_to(env, to_str))
        env->raise_type_error2(*this, "String");

    auto result = send(env, to_str);

    if (result.is_string())
        return result.as_string();

    env->raise(
        "TypeError", "can't convert {} to String ({}#to_str gives {})",
        klass()->inspect_module(),
        klass()->inspect_module(),
        result.klass()->inspect_module());
}

Value Value::public_send(Env *env, SymbolObject *name, Args &&args, Block *block, Value sent_from, Rust::CheckedExit *exit) {
    PROFILED_SEND(NativeProfilerEvent::Type::PUBLIC_SEND);

    if (is_integer() || is_nil() || is_true() || is_false())
        return immediate_send(env, name, std::move(args), block, MethodVisibility::Public, exit);

    return object()->public_send(env, name, std::move(args), block, sent_from, exit);
}

Value Value::public_send(Env *env, SymbolObject *name, Args &&args, Block *block, Rust::CheckedExit *exit) {
    PROFILED_SEND(NativeProfilerEvent::Type::PUBLIC_SEND);

    if (is_integer() || is_nil() || is_true() || is_false())
        return immediate_send(env, name, std::move(args), block, MethodVisibility::Public, exit);

    return object()->public_send(env, name, std::move(args), block, {}, exit);
}

Value Value::send(Env *env, SymbolObject *name, Args &&args, Block *block, Rust::CheckedExit *exit) {
    PROFILED_SEND(NativeProfilerEvent::Type::SEND);

    if (is_integer() || is_nil() || is_true() || is_false())
        return immediate_send(env, name, std::move(args), block, MethodVisibility::Private, exit);

    return object()->send(env, name, std::move(args), block, MethodVisibility::Private, {}, exit);
}

Integer Value::integer() const {
    if (!is_integer()) {
        fprintf(stderr, "Fatal: not an Integer\n");
        abort();
    }
    if (is_fixnum())
        return static_cast<nat_int_t>(m_value) >> 1;
    return Integer(reinterpret_cast<BigInt *>(m_value));
}

Integer Value::integer_or_raise(Env *env) const {
    if (!is_integer())
        env->raise_type_error(*this, "Integer");
    return integer();
}

ObjectType Value::type() const {
    if (is_integer())
        return ObjectType::Integer;
    if (is_nil())
        return ObjectType::Nil;
    if (is_true())
        return ObjectType::True;
    if (is_false())
        return ObjectType::False;
    return pointer()->type();
}

bool Value::is_integer() const {
    if (is_fixnum())
        return true;
    if (!is_pointer())
        return false;
    auto ptr = pointer();
    return ptr != 0x0 && ptr->type() == ObjectType::BigInt;
}

bool Value::is_frozen() const {
    return is_integer() || is_float() || is_nil() || is_true() || is_false() || object()->is_frozen();
}

bool Value::has_instance_variables() const {
    switch (type()) {
    case Object::Type::False:
    case Object::Type::Float:
    case Object::Type::Integer:
    case Object::Type::Nil:
    case Object::Type::Symbol:
    case Object::Type::True:
        return false;
    default:
        return true;
    }
}

void Value::assert_integer(Env *env) const {
    if (is_integer())
        return;
    env->raise_type_error(*this, "Integer");
}

void Value::assert_type(Env *env, ObjectType expected_type, const char *expected_class_name) const {
    assert(expected_type != ObjectType::Integer);
    assert(expected_type != ObjectType::Nil);
    assert(expected_type != ObjectType::True);
    assert(expected_type != ObjectType::False);
    if (type() != expected_type)
        env->raise_type_error(*this, expected_class_name);
}

void Value::assert_not_frozen(Env *env) const {
    if (is_integer())
        env->raise("FrozenError", "can't modify frozen Integer: {}", integer().to_string());
    if (is_nil())
        env->raise("FrozenError", "can't modify frozen NilClass: nil");
    if (is_true())
        env->raise("FrozenError", "can't modify frozen TrueClass: true");
    if (is_false())
        env->raise("FrozenError", "can't modify frozen FalseClass: false");

    object()->assert_not_frozen(env);
}

extern "C" bool nat_rust_ancestor_contains_locked(ModuleObject *root, ModuleObject *sought) noexcept {
    return root->ancestors_includes(nullptr, sought);
}

extern "C" bool nat_rust_value_is_a(uint64_t, uint64_t) noexcept;

bool Value::is_a(Env *, Value sought) const {
    return nat_rust_value_is_a(nat_llvm_pack(*this), nat_llvm_pack(sought));
}

extern "C" Rust::Status nat_rust_value_respond_to(Env *, uint64_t receiver, uint64_t name, uint64_t hook, bool include_all, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_value_responds_to(Env *env, uint64_t receiver, SymbolObject *name, bool include_all, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        return nat_rust_value_respond_to(env, receiver, nat_llvm_pack(name), nat_llvm_pack("respond_to?"_s), include_all, native_exception, payload);
    },
        native_exception, payload);
}

bool Value::respond_to(Env *env, SymbolObject *name, bool include_all) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_value_responds_to(env, nat_llvm_pack(*this), name, include_all, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).is_truthy();
}

extern "C" Rust::Status nat_rust_dig(Env *, uint64_t, bool is_array, SymbolObject *, Args *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status Rust::dig_checked(Env *env, Value receiver, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_at_least(env, 1);
        return nat_rust_dig(env, nat_llvm_pack(receiver), receiver.is_array(), "dig"_s, &args, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" uint64_t nat_rust_dig_take_key(Env *env, Args *args, bool *has_more) noexcept {
    auto key = args->shift(env, true);
    *has_more = args->size() != 0;
    return nat_llvm_pack(key);
}

extern "C" Rust::Status nat_rust_dig_array_lookup(Env *env, uint64_t receiver, uint64_t key, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(nat_llvm_unpack(receiver).as_array()->ref(env, nat_llvm_unpack(key))); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_value_send(Env *env, uint64_t receiver, SymbolObject *name, Args *args, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        Rust::CheckedExit exit;
        auto value = nat_llvm_unpack(receiver).send(env, name, std::move(*args), nullptr, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(value) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_dig_missing(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "{} does not have #dig method", nat_llvm_unpack(receiver).klass()->inspect_module());
    },
        native_exception, payload);
}

bool Value::is_fiber() const { return is_pointer() && pointer()->type() == ObjectType::Fiber; }
bool Value::is_enumerator_arithmetic_sequence() const { return is_pointer() && pointer()->type() == ObjectType::EnumeratorArithmeticSequence; }
bool Value::is_array() const { return is_pointer() && pointer()->type() == ObjectType::Array; }
bool Value::is_binding() const { return is_pointer() && pointer()->type() == ObjectType::Binding; }
bool Value::is_method() const { return is_pointer() && pointer()->type() == ObjectType::Method; }
bool Value::is_module() const { return is_pointer() && (pointer()->type() == ObjectType::Module || pointer()->type() == ObjectType::Class); }
bool Value::is_class() const { return is_pointer() && pointer()->type() == ObjectType::Class; }
bool Value::is_complex() const { return is_pointer() && pointer()->type() == ObjectType::Complex; }
bool Value::is_dir() const { return is_pointer() && pointer()->type() == ObjectType::Dir; }
bool Value::is_encoding() const { return is_pointer() && pointer()->type() == ObjectType::Encoding; }
bool Value::is_env() const { return is_pointer() && pointer()->type() == ObjectType::Env; }
bool Value::is_exception() const { return is_pointer() && pointer()->type() == ObjectType::Exception; }
bool Value::is_float() const { return is_pointer() && pointer()->type() == ObjectType::Float; }
bool Value::is_hash() const { return is_pointer() && pointer()->type() == ObjectType::Hash; }
bool Value::is_io() const { return is_pointer() && (pointer()->type() == ObjectType::Io || pointer()->type() == ObjectType::File); }
bool Value::is_file() const { return is_pointer() && pointer()->type() == ObjectType::File; }
bool Value::is_file_stat() const { return is_pointer() && pointer()->type() == ObjectType::FileStat; }
bool Value::is_match_data() const { return is_pointer() && pointer()->type() == ObjectType::MatchData; }
bool Value::is_proc() const { return is_pointer() && pointer()->type() == ObjectType::Proc; }
bool Value::is_random() const { return is_pointer() && pointer()->type() == ObjectType::Random; }
bool Value::is_range() const { return is_pointer() && pointer()->type() == ObjectType::Range; }
bool Value::is_rational() const { return is_pointer() && pointer()->type() == ObjectType::Rational; }
bool Value::is_regexp() const { return is_pointer() && pointer()->type() == ObjectType::Regexp; }
bool Value::is_symbol() const { return is_pointer() && pointer()->type() == ObjectType::Symbol; }
bool Value::is_string() const { return is_pointer() && pointer()->type() == ObjectType::String; }
bool Value::is_thread() const { return is_pointer() && pointer()->type() == ObjectType::Thread; }
bool Value::is_thread_backtrace_location() const { return is_pointer() && pointer()->type() == ObjectType::ThreadBacktraceLocation; }
bool Value::is_thread_group() const { return is_pointer() && pointer()->type() == ObjectType::ThreadGroup; }
bool Value::is_thread_mutex() const { return is_pointer() && pointer()->type() == ObjectType::ThreadMutex; }
bool Value::is_time() const { return is_pointer() && pointer()->type() == ObjectType::Time; }
bool Value::is_unbound_method() const { return is_pointer() && pointer()->type() == ObjectType::UnboundMethod; }
bool Value::is_void_p() const { return is_pointer() && pointer()->type() == ObjectType::VoidP; }

bool Value::is_truthy() const { return !is_falsey(); }
bool Value::is_falsey() const { return is_false() || is_nil(); }
bool Value::is_numeric() const { return is_integer() || is_float(); }
bool Value::is_boolean() const { return is_true() || is_false(); }

Enumerator::ArithmeticSequenceObject *Value::as_enumerator_arithmetic_sequence() const {
    assert(is_enumerator_arithmetic_sequence());
    return reinterpret_cast<Enumerator::ArithmeticSequenceObject *>(m_value);
}

ArrayObject *Value::as_array() const {
    assert(is_array());
    return reinterpret_cast<ArrayObject *>(m_value);
}

BindingObject *Value::as_binding() const {
    assert(is_binding());
    return reinterpret_cast<BindingObject *>(m_value);
}

MethodObject *Value::as_method() const {
    assert(is_method());
    return reinterpret_cast<MethodObject *>(m_value);
}

ModuleObject *Value::as_module() const {
    assert(is_module());
    return reinterpret_cast<ModuleObject *>(m_value);
}

ClassObject *Value::as_class() const {
    assert(is_class());
    return reinterpret_cast<ClassObject *>(m_value);
}

ComplexObject *Value::as_complex() const {
    assert(is_complex());
    return reinterpret_cast<ComplexObject *>(m_value);
}

DirObject *Value::as_dir() const {
    assert(is_dir());
    return reinterpret_cast<DirObject *>(m_value);
}

EncodingObject *Value::as_encoding() const {
    assert(is_encoding());
    return reinterpret_cast<EncodingObject *>(m_value);
}

EnvObject *Value::as_env() const {
    assert(is_env());
    return reinterpret_cast<EnvObject *>(m_value);
}

ExceptionObject *Value::as_exception() const {
    assert(is_exception());
    return reinterpret_cast<ExceptionObject *>(m_value);
}

FiberObject *Value::as_fiber() const {
    assert(is_fiber());
    return reinterpret_cast<FiberObject *>(m_value);
}

FloatObject *Value::as_float() const {
    assert(is_float());
    return reinterpret_cast<FloatObject *>(m_value);
}

HashObject *Value::as_hash() const {
    assert(is_hash());
    return reinterpret_cast<HashObject *>(m_value);
}

IoObject *Value::as_io() const {
    assert(is_io());
    return reinterpret_cast<IoObject *>(m_value);
}

FileObject *Value::as_file() const {
    assert(is_file());
    return reinterpret_cast<FileObject *>(m_value);
}

FileStatObject *Value::as_file_stat() const {
    assert(is_file_stat());
    return reinterpret_cast<FileStatObject *>(m_value);
}

MatchDataObject *Value::as_match_data() const {
    assert(is_match_data());
    return reinterpret_cast<MatchDataObject *>(m_value);
}

ProcObject *Value::as_proc() const {
    assert(is_proc());
    return reinterpret_cast<ProcObject *>(m_value);
}

RandomObject *Value::as_random() const {
    assert(is_random());
    return reinterpret_cast<RandomObject *>(m_value);
}

RangeObject *Value::as_range() const {
    assert(is_range());
    return reinterpret_cast<RangeObject *>(m_value);
}

RationalObject *Value::as_rational() const {
    assert(is_rational());
    return reinterpret_cast<RationalObject *>(m_value);
}

RegexpObject *Value::as_regexp() const {
    assert(is_regexp());
    return reinterpret_cast<RegexpObject *>(m_value);
}

StringObject *Value::as_string() const {
    assert(is_string());
    return reinterpret_cast<StringObject *>(m_value);
}

SymbolObject *Value::as_symbol() const {
    assert(is_symbol());
    return reinterpret_cast<SymbolObject *>(m_value);
}

ThreadObject *Value::as_thread() const {
    assert(is_thread());
    return reinterpret_cast<ThreadObject *>(m_value);
}

Thread::Backtrace::LocationObject *Value::as_thread_backtrace_location() const {
    assert(is_thread_backtrace_location());
    return reinterpret_cast<Thread::Backtrace::LocationObject *>(m_value);
}

ThreadGroupObject *Value::as_thread_group() const {
    assert(is_thread_group());
    return reinterpret_cast<ThreadGroupObject *>(m_value);
}

Thread::MutexObject *Value::as_thread_mutex() const {
    assert(is_thread_mutex());
    return reinterpret_cast<Thread::MutexObject *>(m_value);
}

TimeObject *Value::as_time() const {
    assert(is_time());
    return reinterpret_cast<TimeObject *>(m_value);
}

UnboundMethodObject *Value::as_unbound_method() const {
    assert(is_unbound_method());
    return reinterpret_cast<UnboundMethodObject *>(m_value);
}

VoidPObject *Value::as_void_p() const {
    assert(is_void_p());
    return reinterpret_cast<VoidPObject *>(m_value);
}

ArrayObject *Value::as_array_or_raise(Env *env) const {
    if (!is_array())
        env->raise("TypeError", "{} can't be coerced into Array", klass()->inspect_module());
    return reinterpret_cast<ArrayObject *>(m_value);
}

ClassObject *Value::as_class_or_raise(Env *env) const {
    if (!is_class())
        env->raise("TypeError", "{} can't be coerced into Class", klass()->inspect_module());
    return reinterpret_cast<ClassObject *>(m_value);
}

EncodingObject *Value::as_encoding_or_raise(Env *env) const {
    if (!is_encoding())
        env->raise("TypeError", "{} can't be coerced into Encoding", klass()->inspect_module());
    return reinterpret_cast<EncodingObject *>(m_value);
}

ExceptionObject *Value::as_exception_or_raise(Env *env) const {
    if (!is_exception())
        env->raise("TypeError", "{} can't be coerced into Exception", klass()->inspect_module());
    return reinterpret_cast<ExceptionObject *>(m_value);
}

FloatObject *Value::as_float_or_raise(Env *env) const {
    if (!is_float())
        env->raise("TypeError", "{} can't be coerced into Float", klass()->inspect_module());
    return reinterpret_cast<FloatObject *>(m_value);
}

HashObject *Value::as_hash_or_raise(Env *env) const {
    if (!is_hash())
        env->raise("TypeError", "{} can't be coerced into Hash", klass()->inspect_module());
    return reinterpret_cast<HashObject *>(m_value);
}

MatchDataObject *Value::as_match_data_or_raise(Env *env) const {
    if (!is_match_data())
        env->raise("TypeError", "{} can't be coerced into MatchData", klass()->inspect_module());
    return reinterpret_cast<MatchDataObject *>(m_value);
}

ModuleObject *Value::as_module_or_raise(Env *env) const {
    if (!is_module())
        env->raise("TypeError", "{} can't be coerced into Module", klass()->inspect_module());
    return reinterpret_cast<ModuleObject *>(m_value);
}

RangeObject *Value::as_range_or_raise(Env *env) const {
    if (!is_range())
        env->raise("TypeError", "{} can't be coerced into Range", klass()->inspect_module());
    return reinterpret_cast<RangeObject *>(m_value);
}

StringObject *Value::as_string_or_raise(Env *env) const {
    if (!is_string())
        env->raise("TypeError", "{} can't be coerced into String", klass()->inspect_module());
    return reinterpret_cast<StringObject *>(m_value);
}

ArrayObject *Value::to_ary(Env *env) {
    if (is_array())
        return as_array();

    auto original_class = klass()->inspect_module();

    auto to_ary = "to_ary"_s;

    if (!respond_to(env, to_ary)) {
        if (is_nil())
            env->raise("TypeError", "no implicit conversion of nil into Array");
        env->raise("TypeError", "no implicit conversion of {} into Array", original_class);
    }

    Value val = send(env, to_ary);

    if (val.is_array()) {
        return val.as_array();
    }

    env->raise(
        "TypeError", "can't convert {} to Array ({}#to_ary gives {})",
        original_class,
        original_class,
        val.klass()->inspect_module());
}

IoObject *Value::to_io(Env *env) {
    if (is_io())
        return as_io();

    auto to_io = "to_io"_s;
    if (!respond_to(env, to_io))
        assert_type(env, Object::Type::Io, "IO");

    auto result = send(env, to_io);

    if (result.is_io())
        return result.as_io();

    env->raise(
        "TypeError", "can't convert {} to IO ({}#to_io gives {})",
        klass()->inspect_module(),
        klass()->inspect_module(),
        result.klass()->inspect_module());
}

Integer Value::to_int(Env *env) {
    if (is_integer())
        return integer();

    auto to_int = "to_int"_s;
    if (!respond_to(env, to_int))
        assert_integer(env);

    auto result = send(env, to_int);

    if (result.is_integer())
        return result.integer();

    auto the_klass = klass();
    env->raise(
        "TypeError", "can't convert {} to Integer ({}#to_int gives {})",
        the_klass->inspect_module(),
        the_klass->inspect_module(),
        result.klass()->inspect_module());
}

FloatObject *Value::to_f(Env *env) {
    if (is_float())
        return as_float();

    auto to_f = "to_f"_s;
    if (!respond_to(env, to_f))
        assert_type(env, Object::Type::Float, "Float");

    auto result = send(env, to_f);
    result.assert_type(env, Object::Type::Float, "Float");
    return result.as_float();
}

HashObject *Value::to_hash(Env *env) {
    if (is_hash())
        return as_hash();

    auto original_class = klass()->inspect_module();

    auto to_hash = "to_hash"_s;

    if (!respond_to(env, to_hash)) {
        if (is_nil())
            env->raise("TypeError", "no implicit conversion of nil into Hash");
        env->raise("TypeError", "no implicit conversion of {} into Hash", original_class);
    }

    Value val = send(env, to_hash);

    if (val.is_hash()) {
        return val.as_hash();
    }

    env->raise(
        "TypeError", "can't convert {} to Hash ({}#to_hash gives {})",
        original_class,
        original_class,
        val.klass()->inspect_module());
}

StringObject *Value::to_s(Env *env) {
    auto str = send(env, "to_s"_s);
    if (!str.is_string())
        env->raise("TypeError", "no implicit conversion of {} into String", klass()->name());

    return str.as_string();
}

SymbolObject *Value::to_symbol(Env *env, Conversion conversion) {
    if (is_integer()) {
        if (conversion == Conversion::NullAllowed)
            return nullptr;
        env->raise("TypeError", "{} is not a symbol nor a string", inspected(env));
    }

    if (is_symbol())
        return as_symbol();
    else if (is_string() || respond_to(env, "to_str"_s))
        return to_str(env)->to_symbol(env);
    else if (conversion == Conversion::NullAllowed)
        return nullptr;
    else
        env->raise("TypeError", "{} is not a symbol nor a string", inspected(env));
}

String Value::inspected(Env *env) {
    if (!respond_to(env, "inspect"_s))
        return String::format("#<{}:{}>", klass()->inspect_module(), String::hex(object_id(), String::HexFormat::LowercaseAndPrefixed));
    auto inspected = send(env, "inspect"_s);
    if (!inspected.is_string())
        return ""; // TODO: what to do here?
    return inspected.as_string()->string();
}

String Value::dbg_inspect(int indent) const {
    if (is_integer())
        return integer().to_string();
    if (is_nil())
        return "nil";
    if (is_true())
        return "true";
    if (is_false())
        return "false";
    return object()->dbg_inspect(indent);
}

#undef PROFILED_SEND

}
