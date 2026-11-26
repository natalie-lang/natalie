#pragma once

#include "natalie/exception_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/throw_catch_exception.hpp"
#include <cstdint>
#include <exception>

namespace Natalie::Rust {

enum class Status : uint32_t {
    Ok = 0,
    RubyException = 1,
    RubyThrow = 2,
    NativeException = 3,
};

// Keep these tags in sync with NumericComparison in src/rust_runtime.rs.
enum class NumericComparison : uint8_t {
    Equal,
    Eql,
    Order,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
};

// Keep these tags in sync with IvarOperation in src/instance_variables.rs.
enum class IvarOperation : uint32_t {
    Defined,
    Get,
    Set,
    Remove,
    List,
};

extern "C" Status nat_rust_access_compiled_ivar(Env *, uint64_t receiver, SymbolObject *, uint64_t value, IvarOperation, std::exception_ptr *, uint64_t *) noexcept;

// A checked caller supplies a fresh slot for an unhandled Ruby exit.
struct CheckedExit {
    Status status { Status::Ok };
    uint64_t payload { 0 };
};

// Keep this C ABI layout in sync with ArgsSource in src/args.rs.
struct ArgsSource {
    enum class Kind : uint32_t { Tagged = 0,
        Array,
        Stack,
        PrefixedStack };
    Kind kind;
    const void *data { nullptr };
    size_t offset { 0 };
};

// Use SIZE_MAX as the upper bound for an unbounded argument count.
extern "C" bool nat_rust_argc_matches(size_t count, size_t min, size_t max) noexcept;

template <typename Operation>
Status capture_ruby_exit(Operation operation, uint64_t *payload) {
    try {
        return operation();
    } catch (ExceptionObject *exception) {
        *payload = reinterpret_cast<uintptr_t>(exception);
        return Status::RubyException;
    } catch (ThrowCatchException *jump) {
        *payload = reinterpret_cast<uintptr_t>(jump);
        return Status::RubyThrow;
    }
}

// Pass the original exception or jump back to the C++ caller without
// unwinding through Rust.
template <typename Operation>
Status capture_status(Operation operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    try {
        return capture_ruby_exit(operation, payload);
    } catch (...) {
        *native_exception = std::current_exception();
        *payload = 0;
        return Status::NativeException;
    }
}

template <typename Operation>
Status capture(Operation operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        *payload = operation();
        return Status::Ok;
    },
        native_exception, payload);
}

uint64_t unwrap(Status status, uint64_t payload, const std::exception_ptr &native_exception);

Status dig_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status process_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status dir_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status io_buffer_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status file_stat_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status file_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status io_read_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status io_readpartial_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status io_read_nonblock_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status io_write_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status io_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Status env_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
Value dispatch_send(Env *, Value receiver, SymbolObject *, Args &&, Block *, MethodVisibility, const Value *caller, CheckedExit *);

}
