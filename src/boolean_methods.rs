// NilClass, TrueClass, and FalseClass methods.

use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{rust_method::rust_method, send_with_arguments, RubyResult, Value};
use core::ffi::CStr;

// nil.to_s, true.to_s, and false.to_s each return one frozen string. The
// collector marks them through nat_rust_boolean_string.
static NIL_STRING: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TRUE_STRING: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static FALSE_STRING: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn cached_string(env: crate::env::EnvRef, slot: &core::sync::atomic::AtomicU64, text: &CStr) -> RubyResult<Value> {
    let bits = slot.load(core::sync::atomic::Ordering::Acquire);
    if bits != 0 {
        return Ok(Value::from_bits(bits));
    }
    let string = crate::format_start(text)?;
    send_with_arguments(env, string, c"freeze", &[])?;
    slot.store(string.to_bits(), core::sync::atomic::Ordering::Release);
    Ok(string)
}

/// The cached string for index 0 (nil), 1 (true), or 2 (false), or 0.
///
/// # Safety
///
/// Reads a process-wide cache.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_boolean_string(index: usize) -> u64 {
    match index {
        0 => NIL_STRING.load(core::sync::atomic::Ordering::Acquire),
        1 => TRUE_STRING.load(core::sync::atomic::Ordering::Acquire),
        _ => FALSE_STRING.load(core::sync::atomic::Ordering::Acquire),
    }
}

fn empty_array() -> RubyResult<Value> {
    Gc::<ArrayObject>::create(0).map(|(_, array)| array)
}

fn zero_rational() -> RubyResult<Value> {
    crate::box_rational(Value::from_fixnum(0), Value::from_fixnum(1))
}

rust_method!(nat_rust_nil_and, |_, _, _, _, _| Ok(Value::from_bool(false)));
rust_method!(nat_rust_nil_or, |_, _, args, _, _| Ok(Value::from_bool(args.get(0).is_truthy())));
rust_method!(nat_rust_nil_match, |_, _, _, _, _| Ok(Value::NIL));
rust_method!(nat_rust_nil_inspect, |_, _, _, _, _| crate::format_start(c"nil"));
rust_method!(nat_rust_nil_rationalize, |_, _, _, _, _| zero_rational());
rust_method!(nat_rust_nil_to_a, |_, _, _, _, _| empty_array());
rust_method!(nat_rust_nil_to_c, |_, _, _, _, _| crate::box_complex(Value::from_fixnum(0), Value::from_fixnum(0)));
rust_method!(nat_rust_nil_to_f, |env, _, _, _, _| send_with_arguments(env, Value::from_fixnum(0), c"to_f", &[]));
rust_method!(nat_rust_nil_to_h, |env, _, _, _, _| {
    let hash = crate::top_level_constant(env, c"Hash")?;
    send_with_arguments(env, hash, c"new", &[])
});
rust_method!(nat_rust_nil_to_i, |_, _, _, _, _| Ok(Value::from_fixnum(0)));
rust_method!(nat_rust_nil_to_r, |_, _, _, _, _| zero_rational());
rust_method!(nat_rust_nil_to_s, |env, _, _, _, _| cached_string(env, &NIL_STRING, c""));
rust_method!(nat_rust_true_and, |_, _, args, _, _| Ok(Value::from_bool(args.get(0).is_truthy())));
rust_method!(nat_rust_true_or, |_, _, _, _, _| Ok(Value::from_bool(true)));
rust_method!(nat_rust_true_xor, |_, _, args, _, _| Ok(Value::from_bool(!args.get(0).is_truthy())));
rust_method!(nat_rust_true_to_s, |env, _, _, _, _| cached_string(env, &TRUE_STRING, c"true"));
rust_method!(nat_rust_false_and, |_, _, _, _, _| Ok(Value::from_bool(false)));
rust_method!(nat_rust_false_or, |_, _, args, _, _| Ok(Value::from_bool(args.get(0).is_truthy())));
rust_method!(nat_rust_false_to_s, |env, _, _, _, _| cached_string(env, &FALSE_STRING, c"false"));
