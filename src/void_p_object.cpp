#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_new_void_p(void *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void *nat_rust_native_data(uint64_t) noexcept;
extern "C" bool nat_rust_set_native_data(uint64_t, void *, VoidPCleanup) noexcept;
extern "C" void nat_rust_void_p_set_visit(uint64_t, void *) noexcept;

Value void_p_create(void *pointer, VoidPCleanup cleanup) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_new_void_p(pointer, &native_exception, &payload);
    auto object = Rust::unwrap(status, payload, native_exception);
    if (cleanup)
        nat_rust_set_native_data(object, pointer, cleanup);
    return nat_llvm_unpack(object);
}

void *void_p_pointer(Value object) {
    return nat_rust_native_data(nat_llvm_pack(object));
}

void void_p_set_pointer(Value object, void *pointer) {
    nat_rust_set_native_data(nat_llvm_pack(object), pointer, nullptr);
}

void void_p_set_visit(Value object, VoidPVisit visit) {
    nat_rust_void_p_set_visit(nat_llvm_pack(object), reinterpret_cast<void *>(visit));
}

}
