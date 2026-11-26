use crate::{float_object::{box_float, float_operand}, rust_call::{rust_call, CallArgs}, RubyResult, Value};
use core::ffi::{c_int, c_void};

extern "C" {
    fn acos(x: f64) -> f64;
    fn acosh(x: f64) -> f64;
    fn asin(x: f64) -> f64;
    fn asinh(x: f64) -> f64;
    fn atan(x: f64) -> f64;
    fn atan2(y: f64, x: f64) -> f64;
    fn atanh(x: f64) -> f64;
    fn cbrt(x: f64) -> f64;
    fn cos(x: f64) -> f64;
    fn cosh(x: f64) -> f64;
    fn erf(x: f64) -> f64;
    fn erfc(x: f64) -> f64;
    fn exp(x: f64) -> f64;
    fn expm1(x: f64) -> f64;
    fn frexp(x: f64, exponent: *mut c_int) -> f64;
    fn ldexp(x: f64, exponent: c_int) -> f64;
    fn lgamma_r(x: f64, sign: *mut c_int) -> f64;
    fn log(x: f64) -> f64;
    fn log10(x: f64) -> f64;
    fn log1p(x: f64) -> f64;
    fn log2(x: f64) -> f64;
    fn sin(x: f64) -> f64;
    fn sinh(x: f64) -> f64;
    fn sqrt(x: f64) -> f64;
    fn tan(x: f64) -> f64;
    fn tanh(x: f64) -> f64;
    fn tgamma(x: f64) -> f64;
}

fn number(args: &CallArgs, index: usize) -> f64 {
    float_operand(args.get(index)).unwrap_or(f64::NAN)
}

fn pair(first: Value, second: Value, ne: *mut c_void) -> RubyResult<Value> {
    let (handle, result) = crate::array_object::ArrayHandle::create(2, ne)?;
    let _lock = crate::gc::GcLock::new();
    unsafe {
        handle.push_locked(first);
        handle.push_locked(second);
    }
    Ok(result)
}

macro_rules! unary_math {
    ($export:ident, $function:ident) => {
        rust_call!($export, |_, _, args, ne| box_float(unsafe { $function(number(&args, 0)) }, ne));
    };
}

unary_math!(nat_rust_math_acos, acos);
unary_math!(nat_rust_math_acosh, acosh);
unary_math!(nat_rust_math_asin, asin);
unary_math!(nat_rust_math_asinh, asinh);
unary_math!(nat_rust_math_atan, atan);
unary_math!(nat_rust_math_atanh, atanh);
unary_math!(nat_rust_math_cbrt, cbrt);
unary_math!(nat_rust_math_cos, cos);
unary_math!(nat_rust_math_cosh, cosh);
unary_math!(nat_rust_math_erf, erf);
unary_math!(nat_rust_math_erfc, erfc);
unary_math!(nat_rust_math_exp, exp);
unary_math!(nat_rust_math_expm1, expm1);
unary_math!(nat_rust_math_log, log);
unary_math!(nat_rust_math_log10, log10);
unary_math!(nat_rust_math_log1p, log1p);
unary_math!(nat_rust_math_log2, log2);
unary_math!(nat_rust_math_sin, sin);
unary_math!(nat_rust_math_sinh, sinh);
unary_math!(nat_rust_math_sqrt, sqrt);
unary_math!(nat_rust_math_tan, tan);
unary_math!(nat_rust_math_tanh, tanh);
unary_math!(nat_rust_math_tgamma, tgamma);

rust_call!(nat_rust_math_atan2, |_, _, args, ne| box_float(unsafe { atan2(number(&args, 0), number(&args, 1)) }, ne));
rust_call!(nat_rust_math_ldexp, |_, _, args, ne| {
    let exponent = args.get(1).as_fixnum().unwrap_or(0);
    let exponent = exponent.max(c_int::MIN as i64).min(c_int::MAX as i64) as c_int;
    box_float(unsafe { ldexp(number(&args, 0), exponent) }, ne)
});
rust_call!(nat_rust_math_frexp, |_, _, args, ne| {
    let mut exponent: c_int = 0;
    let significand = unsafe { frexp(number(&args, 0), &mut exponent) };
    pair(box_float(significand, ne)?, Value::from_fixnum(exponent as i64), ne)
});
rust_call!(nat_rust_math_lgamma, |_, _, args, ne| {
    let mut sign: c_int = 1;
    let value = unsafe { lgamma_r(number(&args, 0), &mut sign) };
    pair(box_float(value, ne)?, Value::from_fixnum(sign as i64), ne)
});
