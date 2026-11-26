#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" RandomState *nat_rust_random_state(RandomObject *random) noexcept {
    return random->state();
}

}
