#include "natalie.hpp"

#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie::Rust {

extern "C" Status nat_rust_numeric_double(Env *env, uint64_t input, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        auto value = nat_llvm_unpack(input).to_f(env)->to_double();
        uint64_t bits;
        static_assert(sizeof(bits) == sizeof(value));
        memcpy(&bits, &value, sizeof(bits));
        return bits;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_coerce_operands(Env *env, uint64_t *left, uint64_t *right, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        auto [first, second] = Natalie::coerce(env, nat_llvm_unpack(*right), nat_llvm_unpack(*left));
        *left = nat_llvm_pack(first);
        *right = nat_llvm_pack(second);
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_try_coerce_operands(Env *env, uint64_t *left, uint64_t *right, bool allow_nil, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        auto other = nat_llvm_unpack(*right);
        auto name = "coerce"_s;
        if (!other.respond_to(env, name)) {
            *payload = 0;
            return Status::Ok;
        }

        CheckedExit exit;
        auto pair = other.send(env, name, Args { nat_llvm_unpack(*left) }, nullptr, &exit);
        if (exit.status != Status::Ok) {
            *payload = exit.payload;
            return exit.status;
        }
        if (allow_nil && pair.is_nil()) {
            *payload = 0;
            return Status::Ok;
        }
        if (!pair.is_array() || pair.as_array()->size() != 2)
            env->raise("TypeError", "coerce must return [x, y]");

        *left = nat_llvm_pack((*pair.as_array())[0]);
        *right = nat_llvm_pack((*pair.as_array())[1]);
        *payload = 1;
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_responds_to_method(Env *env, uint64_t receiver, const char *method, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        return nat_llvm_unpack(receiver).respond_to(env, SymbolObject::intern(method));
    },
        native_exception, payload);
}

extern "C" Status nat_rust_send_without_arguments(Env *env, uint64_t receiver, const char *method, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        CheckedExit exit;
        auto value = nat_llvm_unpack(receiver).send(env, SymbolObject::intern(method), Args {}, nullptr, &exit);
        *payload = exit.status == Status::Ok ? nat_llvm_pack(value) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_send_binary_operation(Env *env, uint64_t left, const char *method, uint64_t right, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(left).send(env, SymbolObject::intern(method), { nat_llvm_unpack(right) }));
    },
        native_exception, payload);
}

extern "C" Status nat_rust_zero_division(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&]() -> Status {
        env->raise("ZeroDivisionError", "divided by 0");
    },
        native_exception, payload);
}

extern "C" Status nat_rust_box_float(double number, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] { return nat_llvm_pack(FloatObject::create(number)); }, native_exception, payload);
}

extern "C" Status nat_rust_box_rational(uint64_t numerator, uint64_t denominator, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        return nat_llvm_pack(RationalObject::create(nat_llvm_unpack(numerator), nat_llvm_unpack(denominator)));
    },
        native_exception, payload);
}

extern "C" Status nat_rust_box_complex(uint64_t real, uint64_t imaginary, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        return nat_llvm_pack(ComplexObject::create(nat_llvm_unpack(real), nat_llvm_unpack(imaginary)));
    },
        native_exception, payload);
}

extern "C" bool nat_rust_value_is_string(uint64_t value) noexcept {
    return nat_llvm_unpack(value).is_string();
}

extern "C" Status nat_rust_string_create(const char *text, bool ascii, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] { return nat_llvm_pack(ascii ? StringObject::create(text, Encoding::US_ASCII) : StringObject::create(text)); }, native_exception, payload);
}

extern "C" Status nat_rust_assert_not_frozen(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        nat_llvm_unpack(value).assert_not_frozen(env);
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_top_level_constant(Env *env, const char *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] { return nat_llvm_pack(find_top_level_const(env, SymbolObject::intern(name))); }, native_exception, payload);
}

extern "C" Status nat_rust_global_get(Env *env, const char *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] { return nat_llvm_pack(env->global_get(SymbolObject::intern(name))); }, native_exception, payload);
}

extern "C" Status nat_rust_string_append_parts(uint64_t output, const char *prefix, uint64_t fragment, const char *suffix, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        auto *string = nat_llvm_unpack(output).as_string();
        if (prefix)
            string->append(prefix);
        auto value = nat_llvm_unpack(fragment);
        if (!value.is_nil())
            string->append(value.as_string());
        if (suffix)
            string->append(suffix);
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_inspect_fragment(Env *env, uint64_t raw, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        auto value = nat_llvm_unpack(raw);
        return nat_llvm_pack(StringObject::create(value.inspected(env)));
    },
        native_exception, payload);
}

extern "C" Status nat_rust_value_hash(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] { return nat_llvm_pack(nat_llvm_unpack(value).send(env, "hash"_s)); }, native_exception, payload);
}

extern "C" Status nat_rust_hash_as_i64(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] { return static_cast<uint64_t>(IntegerMethods::convert_to_nat_int_t(env, nat_llvm_unpack(value))); }, native_exception, payload);
}

extern "C" Status nat_rust_box_hash(int64_t digest, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] { return nat_llvm_pack(Value::integer(digest)); }, native_exception, payload);
}

enum class Comparison : uint8_t { Equal,
    Eql,
    Order };

extern "C" Status nat_rust_compare_values(Env *env, uint64_t left, uint64_t right, Comparison comparison, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        SymbolObject *method;
        switch (comparison) {
        case Comparison::Equal:
            method = "=="_s;
            break;
        case Comparison::Eql:
            method = "eql?"_s;
            break;
        case Comparison::Order:
            method = "<=>"_s;
            break;
        }
        return nat_llvm_pack(nat_llvm_unpack(left).send(env, method, { nat_llvm_unpack(right) }));
    },
        native_exception, payload);
}

extern "C" Status nat_rust_comparison_sign(Env *env, uint64_t result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&]() -> int64_t {
        auto value = nat_llvm_unpack(result);
        if (value.is_integer()) {
            auto integer = value.integer();
            if (integer == 0)
                return 0;
            return integer < 0 ? -1 : 1;
        }
        if (value.send(env, ">"_s, { Value::integer(0) }).is_truthy())
            return 1;
        if (value.send(env, "<"_s, { Value::integer(0) }).is_truthy())
            return -1;
        return 0;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_visit_cell(Cell::Visitor *visitor, const Cell *child, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        visitor->visit(child);
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_visit_value(Cell::Visitor *visitor, uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        visitor->visit(nat_llvm_unpack(bits));
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_append_symbol(ArrayObject *result, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        result->push(name);
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_yield(Env *env, Block *block, size_t start, size_t count, uint64_t receiver, bool has_receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        auto args = Args::borrow_stack_frame(start, count);
        Optional<Value> invocation_receiver;
        if (has_receiver)
            invocation_receiver = nat_llvm_unpack(receiver);
        return block->run_checked(env, std::move(args), nullptr, native_exception, payload, invocation_receiver);
    },
        native_exception, payload);
}

extern "C" Status nat_rust_warn_block_overrides_default(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        env->warn("block supersedes default value argument");
        return 0;
    },
        native_exception, payload);
}

uint64_t unwrap(Status status, uint64_t payload, const std::exception_ptr &native_exception) {
    switch (status) {
    case Status::Ok:
        return payload;
    case Status::RubyException:
        throw reinterpret_cast<ExceptionObject *>(payload);
    case Status::RubyThrow:
        throw reinterpret_cast<ThrowCatchException *>(payload);
    case Status::NativeException:
        std::rethrow_exception(native_exception);
    }
    std::terminate();
}

extern "C" Status nat_rust_env_operation(Env *, uint8_t, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Status env_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_between(env, 1, 3);
        auto operation = static_cast<uint8_t>(IntegerMethods::convert_to_nat_int_t(env, args[0]));
        return nat_rust_env_operation(env, operation, nat_llvm_pack(args.at(1, Value::nil())), nat_llvm_pack(args.at(2, Value::nil())), native_exception, payload);
    },
        native_exception, payload);
}

// Environment strings use the default internal encoding when one is set.
extern "C" Status nat_rust_env_string(const char *bytes, size_t length, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture([&] {
        auto *encoding = EncodingObject::default_internal();
        return nat_llvm_pack(encoding ? StringObject::create(bytes, length, encoding) : StringObject::create(bytes, length));
    },
        native_exception, payload);
}

extern "C" Status nat_rust_env_errno(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&]() -> Status { env->raise_errno(); }, native_exception, payload);
}

extern "C" Status nat_rust_process_operation(Env *, uint8_t, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Status process_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_between(env, 1, 3);
        auto operation = static_cast<uint8_t>(IntegerMethods::convert_to_nat_int_t(env, args[0]));
        return nat_rust_process_operation(env, operation, nat_llvm_pack(args.at(1, Value::nil())), nat_llvm_pack(args.at(2, Value::nil())), native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Status nat_rust_set_process_status(Env *env, int pid, int status, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        set_status_object(env, pid, status);
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_dir_operation(Env *, uint64_t, uint8_t, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Status dir_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_between(env, 1, 3);
        auto operation = static_cast<uint8_t>(IntegerMethods::convert_to_nat_int_t(env, args[0]));
        return nat_rust_dir_operation(env, nat_llvm_pack(self), operation, nat_llvm_pack(args.at(1, Value::nil())), nat_llvm_pack(args.at(2, Value::nil())), native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Status nat_rust_io_buffer_operation(Env *, uint64_t, const Args *, std::exception_ptr *, uint64_t *) noexcept;

Status io_buffer_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_at_least(env, 1);
        return nat_rust_io_buffer_operation(env, nat_llvm_pack(self), &args, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Status nat_rust_file_stat(uint64_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

Status file_stat_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_is(env, 3);
        return nat_rust_file_stat(nat_llvm_pack(args[0]), args[1].is_truthy(), args[2].is_truthy(), native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Status nat_rust_file_operation(Env *, const Args *, std::exception_ptr *, uint64_t *) noexcept;

Status file_checked(Env *env, Value, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_at_least(env, 1);
        return nat_rust_file_operation(env, &args, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Status nat_rust_io_operation(Env *, uint64_t, const Args *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Status nat_rust_io_write(Env *, uint64_t, const Args *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Status nat_rust_io_read(Env *, uint64_t, const Args *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Status nat_rust_io_partial_read(Env *, uint64_t, const Args *, bool, std::exception_ptr *, uint64_t *) noexcept;

Status io_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_at_least(env, 1);
        return nat_rust_io_operation(env, nat_llvm_pack(self), &args, native_exception, payload);
    },
        native_exception, payload);
}

Status io_read_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_between(env, 0, 2);
        return nat_rust_io_read(env, nat_llvm_pack(self), &args, native_exception, payload);
    },
        native_exception, payload);
}

Status io_readpartial_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        return nat_rust_io_partial_read(env, nat_llvm_pack(self), &args, false, native_exception, payload);
    },
        native_exception, payload);
}

Status io_read_nonblock_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        args.ensure_argc_is(env, 3);
        return nat_rust_io_partial_read(env, nat_llvm_pack(self), &args, true, native_exception, payload);
    },
        native_exception, payload);
}

Status io_write_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        return nat_rust_io_write(env, nat_llvm_pack(self), &args, native_exception, payload);
    },
        native_exception, payload);
}

}
