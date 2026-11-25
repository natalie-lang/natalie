#include "natalie.hpp"

namespace Natalie {

Value MarshalModule::float_to_string(Env *, Value value) {
    return value.as_float()->to_marshal_string();
}

void MarshalModule::set_exception_cause(Env *env, Value exception, Value cause) {
    exception.as_exception_or_raise(env)->set_cause(cause.as_exception_or_raise(env));
}

}
