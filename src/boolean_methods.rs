// NilClass, TrueClass, and FalseClass methods.

use crate::{rust_method::rust_method, send_with_arguments, RubyResult, Value};
use core::ffi::{c_void, CStr};

type Ne = *mut c_void;

// nil.to_s, true.to_s, and false.to_s each return one frozen string. The
// collector marks them through nat_rust_boolean_string.
static mut NIL_STRING: u64 = 0;
static mut TRUE_STRING: u64 = 0;
static mut FALSE_STRING: u64 = 0;

fn cached_string(env: *mut c_void, slot: *mut u64, text: &CStr, ne: Ne) -> RubyResult<Value> {
    let bits = unsafe { *slot };
    if bits != 0 {
        return Ok(Value::from_bits(bits));
    }
    let string = crate::format_start(text, ne)?;
    send_with_arguments(env, string, c"freeze", &[], ne)?;
    unsafe { *slot = string.to_bits() };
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
        0 => unsafe { NIL_STRING },
        1 => unsafe { TRUE_STRING },
        _ => unsafe { FALSE_STRING },
    }
}

fn empty_array(ne: Ne) -> RubyResult<Value> {
    crate::array_object::ArrayHandle::create(0, ne).map(|(_, array)| array)
}

fn zero_rational(ne: Ne) -> RubyResult<Value> {
    crate::box_rational(Value::from_fixnum(0), Value::from_fixnum(1), ne)
}

rust_method!(nat_rust_nil_and, |_, _, _, _, _, _| Ok(Value::from_bool(false)));
rust_method!(nat_rust_nil_or, |_, _, args, _, _, _| Ok(Value::from_bool(args.get(0).is_truthy())));
rust_method!(nat_rust_nil_match, |_, _, _, _, _, _| Ok(Value::NIL));
rust_method!(nat_rust_nil_inspect, |_, _, _, _, _, ne| crate::format_start(c"nil", ne));
rust_method!(nat_rust_nil_rationalize, |_, _, _, _, _, ne| zero_rational(ne));
rust_method!(nat_rust_nil_to_a, |_, _, _, _, _, ne| empty_array(ne));
rust_method!(nat_rust_nil_to_c, |_, _, _, _, _, ne| crate::box_complex(Value::from_fixnum(0), Value::from_fixnum(0), ne));
rust_method!(nat_rust_nil_to_f, |env, _, _, _, _, ne| send_with_arguments(env, Value::from_fixnum(0), c"to_f", &[], ne));
rust_method!(nat_rust_nil_to_h, |env, _, _, _, _, ne| {
    let hash = crate::top_level_constant(env, c"Hash", ne)?;
    send_with_arguments(env, hash, c"new", &[], ne)
});
rust_method!(nat_rust_nil_to_i, |_, _, _, _, _, _| Ok(Value::from_fixnum(0)));
rust_method!(nat_rust_nil_to_r, |_, _, _, _, _, ne| zero_rational(ne));
rust_method!(nat_rust_nil_to_s, |env, _, _, _, _, ne| cached_string(env, core::ptr::addr_of_mut!(NIL_STRING), c"", ne));
rust_method!(nat_rust_true_and, |_, _, args, _, _, _| Ok(Value::from_bool(args.get(0).is_truthy())));
rust_method!(nat_rust_true_or, |_, _, _, _, _, _| Ok(Value::from_bool(true)));
rust_method!(nat_rust_true_xor, |_, _, args, _, _, _| Ok(Value::from_bool(!args.get(0).is_truthy())));
rust_method!(nat_rust_true_to_s, |env, _, _, _, _, ne| cached_string(env, core::ptr::addr_of_mut!(TRUE_STRING), c"true", ne));
rust_method!(nat_rust_false_and, |_, _, _, _, _, _| Ok(Value::from_bool(false)));
rust_method!(nat_rust_false_or, |_, _, args, _, _, _| Ok(Value::from_bool(args.get(0).is_truthy())));
rust_method!(nat_rust_false_to_s, |env, _, _, _, _, ne| cached_string(env, core::ptr::addr_of_mut!(FALSE_STRING), c"false", ne));
