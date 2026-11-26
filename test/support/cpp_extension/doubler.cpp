#include "natalie.hpp"

using namespace Natalie;

Value init_doubler(Env *env, Value self) {
    return Value::nil();
}

Value Doubler_double(Env *env, Value self, Args &&args, Block *) {
    args.ensure_argc_is(env, 1);
    return Value::integer(args[0].integer().to_nat_int_t() * 2);
}
