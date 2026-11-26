#include <natalie.hpp>
#include <natalie/binding_object.hpp>

namespace Natalie {

extern "C" const char *nat_rust_binding_location(BindingObject *binding, size_t *line) noexcept {
    auto *env = binding->env();
    *line = env->line();
    return env->file();
}

}
