use crate::array_object::fetch_into_array;
use crate::{read_value_outcome, write_outcome, write_value_outcome, Block, RubyResult, Status, Value};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_hash_lookup(
        env: *mut c_void,
        hash: *mut c_void,
        key: Value,
        found: *mut bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_hash_fetch_error(
        env: *mut c_void,
        hash: *mut c_void,
        key: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_hash_send_default(
        env: *mut c_void,
        hash: *mut c_void,
        key: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_hash_call_default_proc(
        env: *mut c_void,
        hash: *mut c_void,
        proc: *mut c_void,
        key: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

// The hash and environment must remain live throughout the lookup.
unsafe fn lookup(
    env: *mut c_void,
    hash: *mut c_void,
    key: Value,
    native_exception: *mut c_void,
) -> RubyResult<Option<Value>> {
    let mut found = false;
    let mut payload = 0;
    let status = unsafe {
        nat_rust_hash_lookup(env, hash, key, &mut found, native_exception, &mut payload)
    };
    let value = read_value_outcome(status, payload)?;
    Ok(found.then_some(value))
}

// The hash must be a live HashObject across callbacks.
unsafe fn fetch(
    hash: *mut c_void,
    block: &mut Block,
    key: Value,
    default_value: Option<Value>,
) -> RubyResult<Value> {
    let has_block = !block.block.is_null();
    if has_block && default_value.is_some() {
        block.warn_overrides_default()?;
    }

    if let Some(value) = unsafe { lookup(block.env, hash, key, block.native_exception) }? {
        return Ok(value);
    }
    if has_block {
        return block.run(&[key]);
    }
    if let Some(value) = default_value {
        return Ok(value);
    }

    let mut payload = 0;
    let status = unsafe {
        nat_rust_hash_fetch_error(block.env, hash, key, block.native_exception, &mut payload)
    };
    read_value_outcome(status, payload)
}

/// # Safety
///
/// The environment, hash, and key must stay live across Ruby calls. Both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_ref(
    env: *mut c_void,
    hash: *mut c_void,
    key: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = (|| {
        if let Some(value) = unsafe { lookup(env, hash, key, native_exception) }? {
            return Ok(value);
        }

        let mut payload = 0;
        let status = unsafe {
            nat_rust_hash_send_default(env, hash, key, native_exception, &mut payload)
        };
        read_value_outcome(status, payload)
    })();
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The environment, hash, and any non-null proc must stay live. The key
/// pointer must be null or point to a live tagged value. Both outcome slots
/// must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_get_default(
    env: *mut c_void,
    hash: *mut c_void,
    default_value: Value,
    proc: *mut c_void,
    key: *const Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = if proc.is_null() {
        Ok(default_value)
    } else if let Some(&key) = unsafe { key.as_ref() } {
        let mut payload = 0;
        let status = unsafe {
            nat_rust_hash_call_default_proc(env, hash, proc, key, native_exception, &mut payload)
        };
        read_value_outcome(status, payload)
    } else {
        Ok(Value::NIL)
    };
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// All handles must stay live. The default pointer must be null or point to
/// a live tagged value. The native exception and outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_fetch(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    hash: *mut c_void,
    key: Value,
    default_value: *const Value,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let default_value = unsafe { default_value.as_ref() }.copied();
    let result = unsafe { fetch(hash, &mut block, key, default_value) };
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// All handles must stay live. The destination must be an initially empty
/// Array owned by this call. The argument frame must have at least count
/// elements. The native exception and outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_fetch_values(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    hash: *mut c_void,
    destination: *mut c_void,
    args: *const c_void,
    count: usize,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let result = unsafe {
        fetch_into_array(destination, args, count, &mut block, |block, key| {
            fetch(hash, block, key, None)
        })
    };
    unsafe { write_outcome(result, payload) }
}
