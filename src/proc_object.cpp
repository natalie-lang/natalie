#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "tm/owned_ptr.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_new_proc(Block *, int64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Block *nat_rust_proc_block(uint64_t) noexcept;
extern "C" void nat_rust_proc_set_block(uint64_t, Block *) noexcept;
extern "C" Rust::Status nat_rust_call_proc_object(Env *, uint64_t, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;

Value proc_new(Block *block, nat_int_t break_point) {
    assert(block);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_new_proc(block, break_point, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Block *proc_block(Value proc) {
    assert(proc.is_proc());
    return nat_rust_proc_block(nat_llvm_pack(proc));
}

Rust::Status proc_call_checked(Env *env, Value proc, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_call_proc_object(env, nat_llvm_pack(proc), &args, block, native_exception, payload);
}

Value proc_call(Env *env, Value proc, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = proc_call_checked(env, proc, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Proc#ruby2_keywords: wraps the block so a trailing keyword hash is passed
// on flagged as ruby2_keywords.
}
