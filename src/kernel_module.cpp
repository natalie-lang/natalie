#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "natalie/thread_object.hpp"

#include <cmath>
#include <fcntl.h>
#include <spawn.h>
#include <stdio.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>

extern char **environ;

namespace Natalie {

static bool exception_argument_to_bool(Env *env, Optional<Value> exception_arg) {
    if (!exception_arg)
        return true;
    auto exception = exception_arg.value();
    if (!exception.is_false() && !exception.is_true())
        env->raise("ArgumentError", "expected true or false as exception: {}", exception.inspected(env));
    return exception.is_true();
}

static bool numeric_exception_option(Env *env, const Args &args) {
    auto *exception_key = "exception"_s;
    args.check_keyword_args(env, {}, { exception_key }, Args::KeywordRestType::None);
    auto *keywords = args.keyword_hash();
    return exception_argument_to_bool(env, keywords ? keywords->get(env, exception_key) : Optional<Value> {});
}

// Keep these tags in sync with kernel_module.rs.
enum class CollectionConversion : uint8_t { Array,
    Hash,
    String };

extern "C" Rust::Status nat_rust_kernel_convert_collection(Env *, uint64_t, CollectionConversion, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status collection_conversion_checked(Env *env, const Args &args, CollectionConversion conversion, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_kernel_convert_collection(env, nat_llvm_pack(args.at(0)), conversion, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status KernelModule::Array_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return collection_conversion_checked(env, args, CollectionConversion::Array, native_exception, payload);
}

Rust::Status KernelModule::Hash_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return collection_conversion_checked(env, args, CollectionConversion::Hash, native_exception, payload);
}

Rust::Status KernelModule::String_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return collection_conversion_checked(env, args, CollectionConversion::String, native_exception, payload);
}

// Keep these tags in sync with KernelExit in kernel_module.rs.
enum class KernelExit : uint8_t {
    Exit,
    ExitBang,
    Abort,
};

extern "C" Rust::Status nat_rust_kernel_exit(Env *, KernelExit, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status kernel_exit_checked(Env *env, Args &args, KernelExit operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto has_argument = args.size() == 1;
        auto argument = has_argument ? args[0] : Value::nil();
        return nat_rust_kernel_exit(env, operation, nat_llvm_pack(argument), has_argument, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status KernelModule::abort_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return kernel_exit_checked(env, args, KernelExit::Abort, native_exception, payload);
}

Rust::Status KernelModule::exit_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return kernel_exit_checked(env, args, KernelExit::Exit, native_exception, payload);
}

Rust::Status KernelModule::exit_bang_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return kernel_exit_checked(env, args, KernelExit::ExitBang, native_exception, payload);
}

Value KernelModule::at_exit(Env *env, Block *block) {
    ArrayObject *at_exit_handlers = env->global_get("$NAT_at_exit_handlers"_s).as_array();
    env->ensure_block_given(block);
    Value proc = ProcObject::create(block);
    at_exit_handlers->push(proc);
    return proc;
}

Value KernelModule::backtick(Env *env, Value command) {
    constexpr size_t NAT_SHELL_READ_BYTES = 1024;
    pid_t pid;
    auto process = popen2(command.to_str(env)->c_str(), "r", pid);
    if (!process)
        env->raise_errno();
    char buf[NAT_SHELL_READ_BYTES];
    auto result = fgets(buf, NAT_SHELL_READ_BYTES, process);
    StringObject *out;
    if (result) {
        out = StringObject::create(buf);
        while (1) {
            result = fgets(buf, NAT_SHELL_READ_BYTES, process);
            if (!result) break;
            out->append(buf);
        }
    } else {
        out = StringObject::create();
    }
    int status = pclose2(process, pid);
    set_status_object(env, pid, status);
    return out;
}

Value KernelModule::binding(Env *env) {
    return new BindingObject { env };
}

Value KernelModule::caller(Env *env, Optional<Value> start_arg, Optional<Value> length) {
    return env->backtrace()->caller(env, start_arg.value_or(Value::integer(1)), length.value_or(Value::nil()), false);
}

Value KernelModule::caller_locations(Env *env, Optional<Value> start_arg, Optional<Value> length) {
    return env->backtrace()->caller(env, start_arg.value_or(Value::integer(1)), length.value_or(Value::nil()), true);
}

extern "C" Rust::Status nat_rust_kernel_catch(Env *, Block *, uint64_t tag, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::catch_checked(Env *env, Value, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        if (!block)
            env->raise("LocalJumpError", "no block given");
        auto name = args.size() ? args[0] : Value { Object::create() };

        Env block_env { env };
        block_env.set_caller(env);
        block_env.set_catch(name);
        return nat_rust_kernel_catch(&block_env, block, nat_llvm_pack(name), native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_kernel_complex(Env *, uint64_t, uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_kernel_rational(Env *, uint64_t, uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_kernel_integer(Env *, uint64_t, uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

using NumericPairConversion = decltype(&nat_rust_kernel_complex);

static Rust::Status numeric_pair_checked(Env *env, const Args &args, NumericPairConversion convert, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2, true);
        auto raise = numeric_exception_option(env, args);
        auto has_imaginary = args.size(false) == 2;
        auto imaginary = has_imaginary ? args[1] : Value::nil();
        return convert(env, nat_llvm_pack(args[0]), nat_llvm_pack(imaginary), has_imaginary, raise, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status KernelModule::Complex_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return numeric_pair_checked(env, args, nat_rust_kernel_complex, native_exception, payload);
}

Rust::Status KernelModule::Rational_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return numeric_pair_checked(env, args, nat_rust_kernel_rational, native_exception, payload);
}

extern "C" Rust::Status nat_rust_is_numeric_instance(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto numeric = GlobalEnv::the()->Object()->const_get(env, "Numeric"_s);
        return KernelModule::is_a(env, nat_llvm_unpack(value), numeric);
    },
        native_exception, payload);
}

// Keep these tags in sync with kernel_module.rs.
enum class ComplexConversionError : uint8_t {
    NilArgument,
    NonReal,
    NoConversion,
    InvalidConversion,
};

extern "C" Rust::Status nat_rust_complex_conversion_error(Env *env, ComplexConversionError error, uint64_t input, uint64_t converted, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case ComplexConversionError::NilArgument:
            env->raise("TypeError", "can't convert nil into Complex");
        case ComplexConversionError::NonReal:
            env->raise("TypeError", "not a real");
        case ComplexConversionError::NoConversion: {
            auto value = nat_llvm_unpack(input);
            auto description = value.is_true() || value.is_false() ? value.inspected(env) : value.klass()->inspect_module();
            env->raise("TypeError", "can't convert {} into Complex", description);
        }
        case ComplexConversionError::InvalidConversion: {
            auto type = nat_llvm_unpack(input).klass()->inspect_module();
            auto result_type = nat_llvm_unpack(converted).klass()->inspect_module();
            env->raise("TypeError", "can't convert {} to Complex ({}#to_c gives {})", type, type, result_type);
        }
        }
        NAT_UNREACHABLE();
    },
        native_exception, payload);
}

Value KernelModule::cur_callee(Env *env) {
    auto method = env->caller()->current_method();
    if (method)
        return SymbolObject::intern(method->name());

    return Value::nil();
}

Value KernelModule::cur_dir(Env *env) {
    if (env->file() == nullptr) {
        env->raise("RuntimeError", "could not get current directory");
    } else if (strcmp(env->file(), "-e") == 0) {
        return StringObject::create(".");
    } else {
        Value relative = StringObject::create(env->file());
        StringObject *absolute = FileObject::expand_path(env, relative).as_string();
        size_t last_slash = 0;
        bool found = false;
        for (size_t i = 0; i < absolute->length(); i++) {
            if (absolute->c_str()[i] == '/') {
                found = true;
                last_slash = i;
            }
        }
        if (found)
            absolute->truncate(last_slash);
        return absolute;
    }
}

Rust::Status KernelModule::Integer_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return numeric_pair_checked(env, args, nat_rust_kernel_integer, native_exception, payload);
}

Value KernelModule::Integer(Env *env, Value value, Optional<Value> base, Optional<Value> exception) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto raise = exception_argument_to_bool(env, exception);
    auto status = nat_rust_kernel_integer(env, nat_llvm_pack(value), nat_llvm_pack(base.value_or(Value::nil())), base.has_value(), raise, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value KernelModule::Integer(Env *env, Value value, nat_int_t base, bool exception) {
    return Integer(env, value, Optional<Value> { Value::integer(base) }, exception ? Value::True() : Value::False());
}

extern "C" Rust::Status nat_rust_integer_radix_int(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return static_cast<int64_t>(IntegerMethods::convert_to_int(env, nat_llvm_unpack(value)));
    },
        native_exception, payload);
}

// Keep these tags in sync with kernel_module.rs.
enum class IntegerConversionError : uint8_t {
    BaseForNonString,
    InvalidBase,
    InvalidBaseResult,
    FloatBaseRange,
    NoConversion,
    InvalidConversion,
};

extern "C" Rust::Status nat_rust_integer_conversion_error(Env *env, IntegerConversionError error, uint64_t input, uint64_t converted, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto value = nat_llvm_unpack(input);
        auto type = value.klass()->inspect_module();
        switch (error) {
        case IntegerConversionError::BaseForNonString:
            env->raise("ArgumentError", "base specified for non string value");
        case IntegerConversionError::InvalidBase:
            if (value.is_nil())
                env->raise("TypeError", "no implicit conversion from nil to integer");
            env->raise("TypeError", "no implicit conversion of {} into Integer", value.is_true() || value.is_false() ? value.inspected(env) : type);
        case IntegerConversionError::InvalidBaseResult:
            env->raise("TypeError", "can't convert {} to Integer ({}#to_int gives {})", type, type, nat_llvm_unpack(converted).klass()->inspect_module());
        case IntegerConversionError::FloatBaseRange: {
            double number = value.as_float()->to_double();
            char text[40];
            if (std::isnan(number))
                env->raise("RangeError", "float NaN out of range of integer");
            if (std::isinf(number))
                env->raise("RangeError", "float {}Inf out of range of integer", std::signbit(number) ? "-" : "");
            snprintf(text, sizeof(text), "%.10g", number);
            env->raise("RangeError", "float {} out of range of integer", text);
        }
        case IntegerConversionError::NoConversion:
            env->raise("TypeError", "can't convert {} into Integer", value.is_nil() || value.is_true() || value.is_false() ? value.inspected(env) : type);
        case IntegerConversionError::InvalidConversion:
            env->raise("TypeError", "can't convert {} to Integer ({}#to_i gives {})", type, type, nat_llvm_unpack(converted).klass()->inspect_module());
        }
        NAT_UNREACHABLE();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_kernel_float(Env *, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::Float_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1, true);
        auto raise = numeric_exception_option(env, args);
        return nat_rust_kernel_float(env, nat_llvm_pack(args[0]), raise, native_exception, payload);
    },
        native_exception, payload);
}

Value KernelModule::Float(Env *env, Value value, bool exception) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_kernel_float(env, nat_llvm_pack(value), exception, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_float_conversion_error(Env *env, uint64_t input, uint64_t converted, bool invalid_result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto value = nat_llvm_unpack(input);
        if (invalid_result) {
            auto type = value.klass()->inspect_module();
            auto result_type = nat_llvm_unpack(converted).klass()->inspect_module();
            env->raise("TypeError", "can't convert {} to Float ({}#to_f gives {})", type, type, result_type);
        }
        auto description = value.is_nil() || value.is_true() || value.is_false() ? value.inspected(env) : value.klass()->inspect_module();
        env->raise("TypeError", "can't convert {} into Float", description);
    },
        native_exception, payload);
}

Value KernelModule::fork(Env *env, Block *block) {
    auto pid = ::fork();

    if (pid == -1)
        env->raise_errno();

    if (block) {
        if (pid == 0) {
            // child
            block->run(env, { Value::integer(pid) }, nullptr);
            ::exit(0);
        } else {
            // parent
            return Value::integer(pid);
        }
    } else {
        if (pid == 0) {
            // child
            return Value::nil();
        } else {
            // parent
            return Value::integer(pid);
        }
    }
}

Value KernelModule::gets(Env *env) {
    char buf[2048];
    if (!fgets(buf, 2048, stdin))
        return Value::nil();
    return StringObject::create(buf);
}

Value KernelModule::get_usage(Env *env) {
    struct rusage usage;
    if (getrusage(RUSAGE_SELF, &usage) != 0)
        return Value::nil();

    HashObject *hash = HashObject::create();
    hash->put(env, StringObject::create("maxrss"), Value::integer(usage.ru_maxrss));
    hash->put(env, StringObject::create("ixrss"), Value::integer(usage.ru_ixrss));
    hash->put(env, StringObject::create("idrss"), Value::integer(usage.ru_idrss));
    hash->put(env, StringObject::create("isrss"), Value::integer(usage.ru_isrss));
    hash->put(env, StringObject::create("minflt"), Value::integer(usage.ru_minflt));
    hash->put(env, StringObject::create("majflt"), Value::integer(usage.ru_majflt));
    hash->put(env, StringObject::create("nswap"), Value::integer(usage.ru_nswap));
    hash->put(env, StringObject::create("inblock"), Value::integer(usage.ru_inblock));
    hash->put(env, StringObject::create("oublock"), Value::integer(usage.ru_oublock));
    hash->put(env, StringObject::create("msgsnd"), Value::integer(usage.ru_msgsnd));
    hash->put(env, StringObject::create("msgrcv"), Value::integer(usage.ru_msgrcv));
    hash->put(env, StringObject::create("nsignals"), Value::integer(usage.ru_nsignals));
    hash->put(env, StringObject::create("nvcsw"), Value::integer(usage.ru_nvcsw));
    hash->put(env, StringObject::create("nivcsw"), Value::integer(usage.ru_nivcsw));
    return hash;
}

Value KernelModule::global_variables(Env *env) {
    return GlobalEnv::the()->global_list(env);
}

Value KernelModule::lambda(Env *env, Block *block) {
    if (block) {
        block->set_type(Block::BlockType::Lambda);
        return ProcObject::create(block);
    } else {
        env->raise("ArgumentError", "tried to create Proc object without a block");
    }
}

// Keep these tags in sync with KernelOutput in kernel_module.rs.
enum class KernelOutput : uint8_t {
    P,
    Print,
    Puts,
};

extern "C" Rust::Status nat_rust_kernel_output(Env *, KernelOutput, const Args *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::p_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_kernel_output(env, KernelOutput::P, &args, native_exception, payload);
}

Rust::Status KernelModule::print_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_kernel_output(env, KernelOutput::Print, &args, native_exception, payload);
}

Rust::Status KernelModule::puts_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_kernel_output(env, KernelOutput::Puts, &args, native_exception, payload);
}

Value KernelModule::proc(Env *env, Block *block) {
    if (block)
        return ProcObject::create(block);
    else
        env->raise("ArgumentError", "tried to create Proc object without a block");
}

extern "C" Rust::Status nat_rust_kernel_raise(Env *, Args *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::raise_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_kernel_raise(env, &args, native_exception, payload);
}

// Keep these tags in sync with kernel_module.rs.
enum class RationalConversionError : uint8_t {
    NilArgument,
    NotInteger,
    NoConversion,
    InvalidConversion,
};

extern "C" Rust::Status nat_rust_rational_conversion_error(Env *env, RationalConversionError error, uint64_t input, uint64_t converted, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case RationalConversionError::NilArgument:
            env->raise("TypeError", "can't convert nil into Rational");
        case RationalConversionError::NotInteger:
            env->raise("TypeError", "not an integer");
        case RationalConversionError::NoConversion: {
            auto value = nat_llvm_unpack(input);
            auto description = value.is_true() || value.is_false() ? value.inspected(env) : value.klass()->inspect_module();
            env->raise("TypeError", "can't convert {} into Rational", description);
        }
        case RationalConversionError::InvalidConversion: {
            auto type = nat_llvm_unpack(input).klass()->inspect_module();
            auto result_type = nat_llvm_unpack(converted).klass()->inspect_module();
            env->raise("TypeError", "can't convert {} to Rational ({}#to_r gives {})", type, type, result_type);
        }
        }
        NAT_UNREACHABLE();
    },
        native_exception, payload);
}

Value KernelModule::sleep(Env *env, Optional<Value> length_arg) {
    if (FiberObject::scheduler_is_relevant()) {
        if (length_arg.has_value()) {
            return FiberObject::scheduler().send(env, "kernel_sleep"_s, { length_arg.value() });
        } else {
            return FiberObject::scheduler().send(env, "kernel_sleep"_s);
        }
    }

    if (!length_arg || length_arg->is_nil())
        return ThreadObject::current()->sleep(env, -1.0);

    auto length = length_arg.value();

    float secs;
    if (length.is_integer()) {
        secs = length.integer().to_nat_int_t();
    } else if (length.is_float()) {
        secs = length.as_float()->to_double();
    } else if (length.is_rational()) {
        secs = length.as_rational()->to_f(env).as_float()->to_double();
    } else if (length.respond_to(env, "divmod"_s)) {
        auto divmod = length.send(env, "divmod"_s, { Value::integer(1) }).as_array();
        secs = divmod->at(0).to_f(env)->to_double();
        secs += divmod->at(1).to_f(env)->to_double();
    } else {
        env->raise("TypeError", "can't convert {} into time interval", length.klass()->inspect_module());
    }

    if (secs < 0.0)
        env->raise("ArgumentError", "time interval must not be negative");

    return ThreadObject::current()->sleep(env, secs);
}

Value KernelModule::spawn(Env *env, Args &&args) {
    pid_t pid;
    int result;

    Vector<char *> new_env;

    Defer free_new_env([&]() {
        for (auto str : new_env) {
            free(str);
        }
    });

    if (args.size() >= 1 && (args.at(0).is_hash() || args.at(0).respond_to(env, "to_hash"_s))) {
        auto hash = args.shift(env, true).to_hash(env);
        for (auto ep = environ; *ep; ep++)
            new_env.push(strdup(*ep));
        for (auto pair : *hash) {
            auto key = pair.key().to_str(env);
            if (key->include(env, '='))
                env->raise("ArgumentError", "environment name contains a equal : {}", key->string());
            if (key->include(env, '\0'))
                env->raise("ArgumentError", "string contains null byte");
            auto val = pair.val().to_str(env);
            if (val->include(env, '\0'))
                env->raise("ArgumentError", "string contains null byte");
            auto combined = String::format(
                "{}={}",
                key->string(),
                val->string());
            new_env.push(strdup(combined.c_str()));
        }
        new_env.push(nullptr);
    }

    args.ensure_argc_at_least(env, 1);

    if (args.size() == 1) {
        auto arg = args.at(0).to_str(env);
        bool needs_escaping = false;
        for (auto c : *arg) {
            if (c == '"' || c == '\'' || c == '$' || c == '<' || c == '>') {
                needs_escaping = true;
                break;
            }
        }
        if (needs_escaping) {
            const char *cmd[] = {
                "sh",
                "-c",
                arg->c_str(),
                nullptr
            };
            result = posix_spawnp(
                &pid,
                "/bin/sh",
                NULL,
                NULL,
                const_cast<char *const *>(cmd),
                new_env.is_empty() ? environ : new_env.data());
        } else {
            auto splitter = RegexpObject::create(env, "\\s+");
            auto split = arg->split(env, Value(splitter), Value::integer(0)).as_array();
            if (split->is_empty()) {
                errno = ENOENT;
                env->raise_errno();
            }
            const char *cmd[split->size() + 1];
            for (size_t i = 0; i < split->size(); i++) {
                cmd[i] = split->at(i).as_string()->c_str();
            }
            cmd[split->size()] = nullptr;
            result = posix_spawnp(
                &pid,
                cmd[0],
                NULL,
                NULL,
                const_cast<char *const *>(cmd),
                new_env.is_empty() ? environ : new_env.data());
        }
    } else {
        const char *cmd[args.size() + 1];
        for (size_t i = 0; i < args.size(); i++) {
            cmd[i] = args[i].to_str(env)->c_str();
        }
        cmd[args.size()] = nullptr;
        auto program = args[0].to_str(env);
        result = posix_spawnp(
            &pid,
            program->c_str(),
            NULL,
            NULL,
            const_cast<char *const *>(cmd),
            new_env.is_empty() ? environ : new_env.data());
    }

    if (result != 0) {
// MacOS posix_spawnp(2) can return a non-zero value without setting errno.
#ifdef __APPLE__
        env->raise_errno(result);
#endif
        env->raise_errno();
    }

    return Value::integer(pid);
}

Value KernelModule::test(Env *env, Value cmd, Value file) {
    switch (cmd.to_str(env)->string()[0]) {
    case 'A':
        return FileObject::stat(env, file).as_file_stat()->atime(env);
    case 'C':
        return FileObject::stat(env, file).as_file_stat()->ctime(env);
    case 'd':
        return bool_object(FileObject::is_directory(env, file));
    case 'e':
        return bool_object(FileObject::exist(env, file));
    case 'f':
        return bool_object(FileObject::is_file(env, file));
    case 'l':
        return bool_object(FileObject::is_symlink(env, file));
    case 'M':
        return FileObject::stat(env, file).as_file_stat()->mtime(env);
    case 'r':
        return bool_object(FileObject::is_readable(env, file));
    case 'R':
        return bool_object(FileObject::is_readable_real(env, file));
    case 'w':
        return bool_object(FileObject::is_writable(env, file));
    case 'W':
        return bool_object(FileObject::is_writable_real(env, file));
    default:
        env->raise("ArgumentError", "unknown command '{}'", cmd.to_str(env)->string()[0]);
    }
    NAT_UNREACHABLE();
}

Value KernelModule::this_method(Env *env) {
    auto method = env->caller()->current_method();
    if (method)
        return SymbolObject::intern(method->original_name());
    return Value::nil();
}

extern "C" Rust::Status nat_rust_create_uncaught_throw(Env *env, uint64_t tag, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto name = nat_llvm_unpack(tag);
        auto klass = GlobalEnv::the()->Object()->const_fetch("UncaughtThrowError"_s).as_class();
        auto message = StringObject::format("uncaught throw {}", name.inspected(env));
        auto status = Object::new_checked(env, klass, { name, nat_llvm_unpack(value), message }, nullptr, native_exception, payload);
        if (status == Rust::Status::Ok)
            *payload = reinterpret_cast<uintptr_t>(nat_llvm_unpack(*payload).as_exception());
        return status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_kernel_throw(Env *, uint64_t tag, uint64_t value, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::throw_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        auto value = args.at(1, Value::nil());
        return nat_rust_kernel_throw(env, nat_llvm_pack(args[0]), nat_llvm_pack(value), native_exception, payload);
    },
        native_exception, payload);
}

// Keep these tags in sync with KernelObjectOperation in kernel_module.rs.
enum class KernelObjectOperation : uint8_t {
    Class,
    Extend,
    InitializeCopy,
};

extern "C" Rust::Status nat_rust_kernel_object_operation(Env *, KernelObjectOperation, uint64_t, const Args *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_initialize_copy_class_error(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status { env->raise("TypeError", "initialize_copy should take same class object"); }, native_exception, payload);
}

static Rust::Status kernel_object_checked(Env *env, Value self, Args &args, KernelObjectOperation operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        switch (operation) {
        case KernelObjectOperation::Class:
            args.ensure_argc_is(env, 0);
            break;
        case KernelObjectOperation::Extend:
            args.ensure_argc_at_least(env, 1);
            break;
        case KernelObjectOperation::InitializeCopy:
            args.ensure_argc_is(env, 1);
            break;
        }
        return nat_rust_kernel_object_operation(env, operation, nat_llvm_pack(self), &args, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status KernelModule::klass_obj_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return kernel_object_checked(env, self, args, KernelObjectOperation::Class, native_exception, payload);
}

Rust::Status KernelModule::extend_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return kernel_object_checked(env, self, args, KernelObjectOperation::Extend, native_exception, payload);
}

Rust::Status KernelModule::initialize_copy_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return kernel_object_checked(env, self, args, KernelObjectOperation::InitializeCopy, native_exception, payload);
}

extern "C" Rust::Status nat_rust_singleton_method_body_error(Env *env, uint64_t source, bool supplied, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        if (supplied)
            env->raise("TypeError", "wrong argument type {} (expected Proc/Method/UnboundMethod)", nat_llvm_unpack(source).klass()->inspected(env));
        env->raise("ArgumentError", "called without a block");
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_install_singleton_method(Env *env, uint64_t receiver, uint64_t name, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(Object::define_singleton_method(env, nat_llvm_unpack(receiver), nat_llvm_unpack(name).as_symbol(), block));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_define_singleton_method(Env *, uint64_t receiver, uint64_t name, uint64_t source, bool has_source, Block *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::define_singleton_method_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        return nat_rust_define_singleton_method(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), nat_llvm_pack(args.at(1, Value::nil())), args.size() == 2, block, native_exception, payload);
    },
        native_exception, payload);
}

Value KernelModule::define_singleton_method(Env *env, Value self, Value name, Optional<Value> arg_block, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_define_singleton_method(env, nat_llvm_pack(self), nat_llvm_pack(name), nat_llvm_pack(arg_block.value_or(Value::nil())), arg_block.has_value(), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_object_dup(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::dup_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_object_dup(env, nat_llvm_pack(self), native_exception, payload);
    },
        native_exception, payload);
}

Value KernelModule::dup(Env *env, Value self) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_object_dup(env, nat_llvm_pack(self), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value KernelModule::hash(Env *env, Value self) {
    switch (self.type()) {
    case Object::Type::Integer:
        return Value::integer(HashKeyHandler<TM::String>::hash(self.integer().to_string()));
    // NOTE: string "foo" and symbol :foo will get the same hash.
    // That's probably ok, but maybe worth revisiting.
    case Object::Type::String:
        return Value::integer(HashKeyHandler<TM::String>::hash(self.as_string()->string()));
    case Object::Type::Symbol:
        return Value::integer(HashKeyHandler<TM::String>::hash(self.as_symbol()->string()));
    default: {
        StringObject *inspected = self.send(env, "inspect"_s).as_string();
        nat_int_t hash_value = HashKeyHandler<TM::String>::hash(inspected->string());
        return Value::integer(hash_value);
    }
    }
}

Value KernelModule::inspect(Env *env, Value value) {
    if (value.is_module() && value.as_module()->name())
        return StringObject::create(value.as_module()->name().value());
    else
        return StringObject::format("#<{}:{}>", value.klass()->inspect_module(), value->pointer_id());
}

using Rust::IvarOperation;

extern "C" Object *nat_rust_ivar_receiver(uint64_t receiver) noexcept {
    auto self = nat_llvm_unpack(receiver);
    return self.has_instance_variables() ? self.object() : nullptr;
}

extern "C" Rust::Status nat_rust_coerce_ivar_name(Env *env, uint64_t name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return reinterpret_cast<uintptr_t>(Object::to_instance_variable_name(env, nat_llvm_unpack(name)));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_check_ivar_mutable(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto self = nat_llvm_unpack(receiver);
        self.assert_not_frozen(env);
        return reinterpret_cast<uintptr_t>(self.object());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_reflect_ivar(Env *, uint64_t receiver, uint64_t name, uint64_t value, IvarOperation, std::exception_ptr *, uint64_t *) noexcept;

template <IvarOperation Operation>
static Rust::Status reflect_ivar(Env *env, Value self, Args &args, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        constexpr size_t argc = Operation == IvarOperation::List ? 0 : Operation == IvarOperation::Set ? 2
                                                                                                       : 1;
        args.ensure_argc_is(env, argc);
        auto name = argc > 0 ? nat_llvm_pack(args[0]) : NIL_VALUE;
        auto value = argc > 1 ? nat_llvm_pack(args[1]) : NIL_VALUE;
        return nat_rust_reflect_ivar(env, nat_llvm_pack(self), name, value, Operation, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status KernelModule::instance_variable_defined_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return reflect_ivar<IvarOperation::Defined>(env, self, args, native_exception, payload);
}

Rust::Status KernelModule::instance_variable_get_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return reflect_ivar<IvarOperation::Get>(env, self, args, native_exception, payload);
}

Rust::Status KernelModule::instance_variable_set_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return reflect_ivar<IvarOperation::Set>(env, self, args, native_exception, payload);
}

Rust::Status KernelModule::instance_variables_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return reflect_ivar<IvarOperation::List>(env, self, args, native_exception, payload);
}

Rust::Status KernelModule::remove_instance_variable_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return reflect_ivar<IvarOperation::Remove>(env, self, args, native_exception, payload);
}

bool KernelModule::is_a(Env *env, Value self, Value module) {
    if (!module.is_module())
        env->raise("TypeError", "class or module required");

    return self.is_a(env, module.as_module());
}

extern "C" Rust::Status nat_rust_loop_enumerator(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto self = nat_llvm_unpack(receiver);
        auto infinity_fn = [](Env *env, Value, Args &&, Block *) -> Value {
            return FloatObject::positive_infinity(env);
        };
        auto size_block = Block::create(*env, self, infinity_fn, 0);
        Rust::CheckedExit exit;
        auto result = self.send(env, "enum_for"_s, Args { "loop"_s }, size_block, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_is_stop_iteration(Env *env, uint64_t exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto stop_iteration = find_top_level_const(env, "StopIteration"_s);
        return Value(reinterpret_cast<ExceptionObject *>(exception)).is_a(env, stop_iteration);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_stop_iteration_result(Env *env, uint64_t exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        GlobalEnv::the()->set_rescued(true);
        Rust::CheckedExit exit;
        auto result = Value { reinterpret_cast<ExceptionObject *>(exception) }.send(env, "result"_s, {}, nullptr, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_kernel_loop(Env *, uint64_t receiver, Block *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_kernel_tap(Env *, uint64_t receiver, Block *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::loop_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_kernel_loop(env, nat_llvm_pack(self), block, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_tap_missing_block(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status { env->raise("LocalJumpError", "no block given (yield)"); }, native_exception, payload);
}

Rust::Status KernelModule::tap_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_kernel_tap(env, nat_llvm_pack(self), block, native_exception, payload);
    },
        native_exception, payload);
}

Value KernelModule::method(Env *env, Value self, Value name) {
    auto name_symbol = name.to_symbol(env, Value::Conversion::Strict);
    auto singleton = self.singleton_class();
    auto module = singleton ? singleton : self.klass();
    auto method_info = module->find_method(env, name_symbol);
    if (!method_info.is_defined()) {
        auto respond_to_missing = module->find_method(env, "respond_to_missing?"_s);
        if (respond_to_missing.is_defined()) {
            if (respond_to_missing.method()->call(env, self, { name_symbol, Value::True() }, nullptr).is_truthy()) {
                auto method_missing = module->find_method(env, "method_missing"_s);
                if (method_missing.is_defined()) {
                    return MethodObject::create(self, method_missing.method(), name_symbol);
                }
            }
        }
        env->raise("NoMethodError", "undefined method `{}' for {}:Class", name_symbol->inspected(env), self.klass()->inspect_module());
    }
    return MethodObject::create(self, method_info.method());
}

Value KernelModule::methods(Env *env, Value self, Optional<Value> regular_val) {
    bool regular = regular_val ? regular_val->is_truthy() : true;
    if (regular) {
        if (self->singleton_class()) {
            return self->singleton_class()->instance_methods(env, Value::True());
        } else {
            return self.klass()->instance_methods(env, Value::True());
        }
    }
    if (self->singleton_class())
        return self->singleton_class()->instance_methods(env, Value::False());
    else
        return ArrayObject::create();
}

bool KernelModule::neqtilde(Env *env, Value self, Value other) {
    return self.send(env, "=~"_s, { other }).is_falsey();
}

Value KernelModule::private_methods(Env *env, Value self, Optional<Value> recur) {
    if (self->singleton_class())
        return self->singleton_class()->private_instance_methods(env, Value::True());
    else
        return self.klass()->private_instance_methods(env, recur);
}

Value KernelModule::protected_methods(Env *env, Value self, Optional<Value> recur) {
    if (self->singleton_class())
        return self->singleton_class()->protected_instance_methods(env, Value::True());
    else
        return self.klass()->protected_instance_methods(env, recur);
}

Value KernelModule::public_methods(Env *env, Value self, Optional<Value> recur) {
    if (self.singleton_class())
        return self.singleton_class()->public_instance_methods(env, Value::True());
    else
        return self.klass()->public_instance_methods(env, recur);
}

extern "C" Rust::Status nat_rust_take_send_name(Env *env, Args *args, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        args->ensure_argc_at_least(env, 1);
        auto *name = args->shift(env, true).to_symbol(env, Value::Conversion::Strict);
        return reinterpret_cast<uintptr_t>(name);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_dynamic_send(Env *, uint64_t receiver, Args *, Block *, bool public_only, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::public_send_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_dynamic_send(env, nat_llvm_pack(self), &args, block, true, native_exception, payload);
}

extern "C" Rust::Status nat_rust_respond_to(Env *, uint64_t receiver, uint64_t name, bool include_all, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status KernelModule::respond_to_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        auto include_all = args.at(1, Value::False()).is_truthy();
        return nat_rust_respond_to(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), include_all, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status KernelModule::respond_to_missing_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        args.ensure_argc_is(env, 2);
        return nat_llvm_pack(Value::False());
    },
        native_exception, payload);
}

Rust::Status KernelModule::send_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_dynamic_send(env, nat_llvm_pack(self), &args, block, false, native_exception, payload);
}

Value KernelModule::singleton_methods(Env *env, Value self, Optional<Value> recur_val) {
    bool recur = recur_val ? recur_val->is_truthy() : true;
    auto result = ArrayObject::create();
    ClassObject *klass = self->singleton_class();
    if (!klass) return result;
    constexpr uint32_t visible = (1u << static_cast<unsigned>(MethodVisibility::Public))
        | (1u << static_cast<unsigned>(MethodVisibility::Protected));
    do {
        ArrayObject *volatile names = klass->snapshot_method_names(visible);
        for (size_t index = 0; index < names->size(); ++index) {
            auto name = names->at(index);
            if (!result->include(env, name))
                result->push(name);
        }
        if (!recur) break;
        klass = klass->chain_super();
    } while (klass && (klass->is_singleton() || klass->is_iclass()));
    return result;
}

}
