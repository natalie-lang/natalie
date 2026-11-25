#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"

namespace Natalie {

DirObject::~DirObject() {
    if (m_dir)
        ::closedir(m_dir);
    m_dir = nullptr;
}

extern "C" DIR **nat_rust_dir_handle(DirObject *dir) noexcept {
    return dir->handle_slot();
}

extern "C" void nat_rust_dir_set_state(DirObject *dir, StringObject *path, EncodingObject *encoding) noexcept {
    dir->set_state(path, encoding);
}

extern "C" uint64_t nat_rust_dir_path(DirObject *dir) noexcept {
    auto path = dir->path();
    return path ? nat_llvm_pack(path) : nat_llvm_pack(Value::nil());
}

extern "C" EncodingObject *nat_rust_dir_encoding(DirObject *dir) noexcept {
    return dir->encoding();
}

}
