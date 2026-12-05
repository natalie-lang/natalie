use crate::{env::EnvRef, Status, Value};

extern "C" {
    fn nat_c_extension_init(env: EnvRef, init: unsafe extern "C" fn(), payload: &mut u64) -> Status;
    fn nat_json_init_parser();
    fn nat_json_init_generator();
}

// The REPL loads the compiler from a shared library. Referencing the
// initializers here pulls both C objects into the executable's runtime
// archive link, even when the executable itself does not require JSON.
#[no_mangle]
extern "C" fn nat_json_load_parser(env: EnvRef, _: Value, _: *const Value, _: usize, payload: &mut u64) -> Status {
    unsafe { nat_c_extension_init(env, nat_json_init_parser, payload) }
}

#[no_mangle]
extern "C" fn nat_json_load_generator(env: EnvRef, _: Value, _: *const Value, _: usize, payload: &mut u64) -> Status {
    unsafe { nat_c_extension_init(env, nat_json_init_generator, payload) }
}
