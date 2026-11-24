use crate::array_object::fetch_into_array;
use crate::{
    nat_rust_visit_value, read_outcome, read_value_outcome, write_outcome, write_value_outcome,
    Block, RubyResult, Status, Value,
};
use core::ffi::c_void;

// The C++ Hash cell provides aligned inline storage. Both values are traced,
// including the static value hidden while a default proc is installed.
#[derive(Clone, Copy)]
pub(crate) struct HashDefault {
    value: Value,
    proc: Value,
}

const _: () = assert!(core::mem::size_of::<HashDefault>() <= 16);
const _: () = assert!(core::mem::align_of::<HashDefault>() <= 8);

// Keep in sync with HashKey::Links in hash_object.hpp. The links point to
// GC cells so a cursor holding a removed entry keeps its successor reachable.
#[repr(C)]
struct HashKeyLinks {
    prev: *mut c_void,
    next: *mut c_void,
    removed: bool,
}

unsafe fn key_links(node: *mut c_void, offset: usize) -> *mut HashKeyLinks {
    unsafe { node.cast::<u8>().add(offset).cast() }
}

/// # Safety
///
/// The head slot must contain a valid circular list or null. The new node
/// must be unlinked. The offset locates the links in every live node.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_link_key(
    head: *mut *mut c_void,
    node: *mut c_void,
    links_offset: usize,
) {
    let first = unsafe { head.read() };
    let links = unsafe { key_links(node, links_offset) };
    if first.is_null() {
        unsafe {
            links.write(HashKeyLinks { prev: node, next: node, removed: false });
            head.write(node);
        }
        return;
    }

    let first_links = unsafe { key_links(first, links_offset) };
    let last = unsafe { (*first_links).prev };
    unsafe {
        links.write(HashKeyLinks { prev: last, next: first, removed: false });
        (*key_links(last, links_offset)).next = node;
        (*first_links).prev = node;
    }
}

/// # Safety
///
/// The node must belong to the live circular list in the head slot. The
/// offset locates the links in every node.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_unlink_key(
    head: *mut *mut c_void,
    node: *mut c_void,
    links_offset: usize,
) {
    let links = unsafe { key_links(node, links_offset) };
    let next = unsafe { (*links).next };
    unsafe { (*links).removed = true };
    if next == node {
        unsafe {
            (*links).prev = core::ptr::null_mut();
            (*links).next = core::ptr::null_mut();
            head.write(core::ptr::null_mut());
        }
        return;
    }

    let prev = unsafe { (*links).prev };
    let first = unsafe { head.read() };
    if first == node {
        unsafe { head.write(next) };
    } else if next == first {
        // A cursor at the old tail is finished when that entry is removed.
        unsafe { (*links).next = core::ptr::null_mut() };
    }
    // Removed entries keep their forward links to any remaining successors.
    unsafe {
        (*key_links(prev, links_offset)).next = next;
        (*key_links(next, links_offset)).prev = prev;
    }
}

/// # Safety
///
/// The head may be null. The cursor and its linked nodes must stay live.
/// The offset locates the links in every node.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_next_key(
    head: *mut c_void,
    node: *mut c_void,
    links_offset: usize,
) -> *mut c_void {
    let mut links = unsafe { key_links(node, links_offset) };
    loop {
        let next = unsafe { (*links).next };
        if next.is_null() || (next == head && !unsafe { (*links).removed }) {
            return core::ptr::null_mut();
        }
        links = unsafe { key_links(next, links_offset) };
        if !unsafe { (*links).removed } {
            return next;
        }
    }
}

// These entry points require initialized storage except when writing the
// whole payload with set_default or copy_default.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_set_default(defaults: *mut HashDefault, value: Value) {
    unsafe { defaults.write(HashDefault { value, proc: Value::NIL }) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_copy_default(
    destination: *mut HashDefault,
    source: *const HashDefault,
) {
    unsafe { destination.write(source.read()) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_set_default_proc(
    defaults: *mut HashDefault,
    proc: Value,
) {
    unsafe { (*defaults).proc = proc };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_default_proc(defaults: *const HashDefault) -> Value {
    unsafe { (*defaults).proc }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_default_value(defaults: *const HashDefault) -> Value {
    unsafe { (*defaults).value }
}

/// # Safety
///
/// The payload, visitor, and both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_trace_default(
    defaults: *const HashDefault,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let defaults = unsafe { defaults.read() };
    let visit = |value: Value| {
        if value.is_nil() {
            return Ok(0);
        }
        let mut payload = 0;
        let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, &mut payload) };
        read_outcome(status, payload)
    };
    let result = visit(defaults.value).and_then(|_| visit(defaults.proc));
    unsafe { write_outcome(result, payload) }
}

extern "C" {
    fn nat_rust_hash_key_eql(
        env: *mut c_void,
        key: Value,
        entry_key: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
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
        proc: Value,
        key: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// Both keys and the environment must stay live across a Ruby call. The
/// caller has already matched the cached hashes. Both outcome slots must be
/// valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_keys_match(
    env: *mut c_void,
    key: Value,
    entry_key: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = if key.to_bits() == entry_key.to_bits() {
        Ok(1)
    } else {
        let mut payload = 0;
        let status = unsafe {
            nat_rust_hash_key_eql(env, key, entry_key, native_exception, &mut payload)
        };
        read_outcome(status, payload)
    };
    unsafe { write_outcome(result, payload) }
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
/// The environment, hash, and initialized default payload must stay live.
/// The key pointer must be null or point to a live tagged value. Both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_get_default(
    env: *mut c_void,
    hash: *mut c_void,
    defaults: *const HashDefault,
    key: *const Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let defaults = unsafe { defaults.read() };
    let result = if defaults.proc.is_nil() {
        Ok(defaults.value)
    } else if let Some(&key) = unsafe { key.as_ref() } {
        let mut payload = 0;
        let status = unsafe {
            nat_rust_hash_call_default_proc(
                env, hash, defaults.proc, key, native_exception, &mut payload,
            )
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
