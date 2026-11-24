#include "natalie.hpp"
#include "natalie/rust_runtime.hpp"
#include <stdexcept>

using namespace Natalie;

Value init_fixture(Env *env, Value self) {
    env->global_set("$llvm_extension_initialized"_s, Value::integer(1));
    return Value::nil();
}

Value LlvmFixture_subtract(Env *env, Value self, Args &&args, Block *block) {
    args.ensure_argc_is(env, 2);
    return args[0].send(env, "-"_s, { args[1] });
}

Value LlvmFixture_yield(Env *env, Value self, Args &&args, Block *block) {
    args.ensure_argc_is(env, 1);
    env->ensure_block_given(block);
    return block->run(env, { args[0] });
}

Value LlvmFixture_argument_lookup(Env *, Value, Args &&args, Block *) {
    return ArrayObject::create({ args.at(0), args.at(args.size(), Value::False()), args.at(SIZE_MAX, Value::nil()) });
}

Value LlvmFixture_lookup_method_owner(Env *env, Value, Args &&args, Block *) {
    auto *module = args[0].as_module();
    auto *name = args[1].as_symbol();
    module->find_method(env, name);
    ModuleObject *owner = nullptr;
    module->find_method(env, name, &owner);
    return owner ? Value(owner) : Value::nil();
}

double llvm_fixture_scale(double number, int factor) {
    return number * factor;
}

Value LlvmFixture_allocate(Env *env, Value self) {
    env->global_set("$llvm_allocated"_s, Value::True());
    return self;
}

Value LlvmFixture_fail_allocation(Env *env, Value) {
    env->raise_exception(env->global_get("$allocation_error"_s).as_exception());
}

static Value llvm_fixture_native_autoload(Env *env, Value self, Args &&, Block *) {
    auto attempts = env->global_get("$native_autoload_attempts"_s).integer().to_nat_int_t();
    env->global_set("$native_autoload_attempts"_s, Value::integer(attempts + 1));
    self.as_module()->const_set("NativeAnswer"_s, Value::integer(42));
    if (attempts == 0)
        env->raise("RuntimeError", "native autoload retry");
    return Value::nil();
}

Value LlvmFixture_register_native_autoload(Env *env, Value self, Args &&args, Block *) {
    args.ensure_argc_is(env, 0);
    return Object::const_set(env, self, "NativeAnswer"_s, llvm_fixture_native_autoload, StringObject::create("native-fixture"));
}

Value LlvmFixture_fail(Env *env, Value self, Args &&args, Block *block) {
    env->raise("RuntimeError", "native extension failure");
}

Value LlvmFixture_throw_cpp(Env *, Value, Args &&args, Block *) {
    throw std::runtime_error { args.size() == 0 ? "native failure after cleanup" : args[0].as_string()->c_str() };
}

Value LlvmFixture_catch_cpp(Env *env, Value, Args &&, Block *block) {
    env->ensure_block_given(block);
    try {
        return block->run(env, {});
    } catch (const std::runtime_error &error) {
        return StringObject::create(error.what());
    }
}

Value LlvmFixture_checked_exception(Env *env, Value, Args &&args, Block *) {
    args.ensure_argc_between(env, 2, 3);
    auto receiver = args[0];
    auto name = args[1].as_symbol();
    Rust::CheckedExit exit;
    if (args.at(2, Value::False()).is_truthy())
        receiver.send(env, name, {}, nullptr, &exit);
    else
        receiver.public_send(env, name, {}, nullptr, receiver, &exit);
    if (exit.status != Rust::Status::RubyException)
        env->raise("RuntimeError", "expected a checked exception");
    return reinterpret_cast<ExceptionObject *>(exit.payload);
}

Value LlvmFixture_checked_throw(Env *env, Value, Args &&args, Block *block) {
    args.ensure_argc_between(env, 2, 4);
    auto receiver = args.shift(env);
    auto name = args.shift(env).as_symbol();
    Rust::CheckedExit exit;
    receiver.public_send(env, name, std::move(args), block, receiver, &exit);
    if (exit.status == Rust::Status::RubyThrow)
        return reinterpret_cast<ThrowCatchException *>(exit.payload)->get_value().value_or(Value::nil());
    if (exit.status == Rust::Status::RubyException)
        return reinterpret_cast<ExceptionObject *>(exit.payload);
    env->raise("RuntimeError", "expected a checked throw or exception");
}
