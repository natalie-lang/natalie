use crate::{
    args::Args, array_object::ArrayHandle, env::caller_environment, format_append, format_start, nat_rust_append_symbol, nat_rust_visit_cell,
    method::ParamDescriptor, object::{nat_rust_value_type, STRING, SYMBOL}, read_outcome, read_value_outcome,
    regexp_object::{regexp_match, MatchOperation},
    string_object::{byte_order, nat_rust_value_is_regexp, ordering_value, quote_string, send_regexp_match, slice_string, string_match_pattern},
    value::{forward_send, identity_hash}, write_value_outcome, Block, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::mem::size_of;
use core::ptr::{addr_of_mut, null, null_mut};

extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn abort() -> !;
    fn memcmp(left: *const c_void, right: *const c_void, len: usize) -> c_int;
    fn nat_rust_default_symbol_encoding(ascii: bool) -> *mut c_void;
    fn nat_rust_symbol_allows_non_ascii(encoding: *mut c_void) -> bool;
    fn nat_rust_create_interned_symbol(
        bytes: *const u8, len: usize, encoding: *mut c_void, name_type: NameType,
        stored_bytes: *mut *const u8, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

// Keep this C ABI enum in sync with SymbolNameType in symbol_object.hpp.
#[repr(u8)]
enum NameType {
    Local,
    Const,
    Global,
    IVar,
    CVar,
    AttrSet,
    Junk,
    Invalid,
}

fn identifier_start(byte: u8, non_ascii: bool) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || (non_ascii && !byte.is_ascii())
}

fn identifier_continue(byte: u8, non_ascii: bool) -> bool {
    byte.is_ascii_digit() || identifier_start(byte, non_ascii)
}

fn is_identifier(name: &[u8], non_ascii: bool) -> bool {
    match name {
        [first, rest @ ..] => {
            identifier_start(*first, non_ascii)
                && rest.iter().all(|&byte| identifier_continue(byte, non_ascii))
        }
        [] => false,
    }
}

fn is_global_name(name: &[u8], non_ascii: bool) -> bool {
    match name {
        [b'!' | b'?' | b'~' | b'&' | b'`' | b'\'' | b'+' | b'=' | b'\\' | b'/' | b','
            | b';' | b'.' | b'<' | b'>' | b':' | b'"' | b'*' | b'$' | b'@' | b'0'] => true,
        [b'-', byte] => identifier_continue(*byte, non_ascii),
        [b'1'..=b'9', rest @ ..] => rest.iter().all(u8::is_ascii_digit),
        _ => is_identifier(name, non_ascii),
    }
}

fn classify_name(name: &[u8], non_ascii: bool) -> NameType {
    match name {
        [b'$', rest @ ..] if is_global_name(rest, non_ascii) => NameType::Global,
        [b'@', b'@', rest @ ..] if is_identifier(rest, non_ascii) => NameType::CVar,
        [b'@', rest @ ..] if is_identifier(rest, non_ascii) => NameType::IVar,
        b"!" | b"!=" | b"!~" | b"%" | b"&" | b"/" | b"^" | b"`" | b"|" | b"~"
        | b"*" | b"**" | b"+" | b"+@" | b"-" | b"-@" | b"<" | b"<<" | b"<=" | b"<=>"
        | b">" | b">>" | b">=" | b"==" | b"=~" | b"===" | b"[]" | b"[]=" => NameType::Junk,
        [first, rest @ ..] if identifier_start(*first, non_ascii) => {
            let mut suffix = rest;
            while let [byte, tail @ ..] = suffix {
                if !identifier_continue(*byte, non_ascii) {
                    break;
                }
                suffix = tail;
            }
            match suffix {
                [] if first.is_ascii_uppercase() => NameType::Const,
                [] => NameType::Local,
                [b'='] => NameType::AttrSet,
                [b'?' | b'!'] => NameType::Junk,
                _ => NameType::Invalid,
            }
        }
        _ => NameType::Invalid,
    }
}

#[derive(Clone, Copy)]
struct SymbolKey {
    bytes: *const u8,
    len: usize,
    // Null denotes the common ASCII namespace.
    encoding: *mut c_void,
    hash: usize,
}

#[derive(Clone, Copy)]
struct Entry {
    key: SymbolKey,
    symbol: *mut c_void,
}

struct InternTable {
    entries: *mut Entry,
    capacity: usize,
    len: usize,
}

// The native GC lock serializes reads, writes, and visits.
static mut SYMBOLS: InternTable = InternTable { entries: null_mut(), capacity: 0, len: 0 };

impl InternTable {
    unsafe fn slot(&self, key: SymbolKey) -> *mut Entry {
        let mask = self.capacity.wrapping_sub(1);
        let mut index = key.hash & mask;
        loop {
            let entry = unsafe { self.entries.add(index) };
            let existing = unsafe { &*entry };
            if existing.symbol.is_null()
                || (key.hash == existing.key.hash
                    && key.encoding == existing.key.encoding
                    && key.len == existing.key.len
                    && unsafe { memcmp(key.bytes.cast(), existing.key.bytes.cast(), key.len) } == 0)
            {
                return entry;
            }
            index = index.wrapping_add(1) & mask;
        }
    }

    unsafe fn find(&self, key: SymbolKey) -> *mut c_void {
        if self.capacity == 0 {
            return null_mut();
        }
        unsafe { (*self.slot(key)).symbol }
    }

    unsafe fn grow(&mut self) {
        let capacity = self.capacity.saturating_mul(2).max(1024);
        const MAX_CAPACITY: usize = (isize::MAX as usize) / size_of::<Entry>();
        if capacity > MAX_CAPACITY {
            unsafe { abort() };
        }
        let entries = unsafe { calloc(capacity, size_of::<Entry>()) }.cast::<Entry>();
        if entries.is_null() {
            unsafe { abort() };
        }
        let old_entries = self.entries;
        let old_capacity = self.capacity;
        self.entries = entries;
        self.capacity = capacity;
        let mut index = 0;
        while index < old_capacity {
            let entry = unsafe { old_entries.add(index).read() };
            if !entry.symbol.is_null() {
                unsafe { self.slot(entry.key).write(entry) };
            }
            index = index.wrapping_add(1);
        }
        unsafe { free(old_entries.cast()) };
    }

    unsafe fn insert(&mut self, entry: Entry) {
        if self.len >= self.capacity.wrapping_sub(self.capacity >> 2) {
            unsafe { self.grow() };
        }
        unsafe { self.slot(entry.key).write(entry) };
        self.len = self.len.wrapping_add(1);
    }
}

unsafe fn intern(
    bytes: *const u8, len: usize, encoding: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<u64> {
    let mut hash = 0xcbf29ce484222325u64;
    let mut ascii = true;
    let mut offset = 0;
    while offset < len {
        let byte = unsafe { *bytes.add(offset) };
        ascii &= byte < 0x80;
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        offset = offset.wrapping_add(1);
    }
    let encoding = if ascii {
        null_mut()
    } else if encoding.is_null() {
        unsafe { nat_rust_default_symbol_encoding(false) }
    } else {
        encoding
    };
    let key = SymbolKey { bytes, len, encoding, hash: identity_hash(hash ^ encoding as u64) };
    let table = addr_of_mut!(SYMBOLS);
    let existing = unsafe { (*table).find(key) };
    if !existing.is_null() {
        return Ok(existing as u64);
    }

    let encoding = if ascii { unsafe { nat_rust_default_symbol_encoding(true) } } else { encoding };
    let non_ascii = !ascii && unsafe { nat_rust_symbol_allows_non_ascii(encoding) };
    let name = unsafe { &*core::ptr::slice_from_raw_parts(bytes, len) };
    let name_type = classify_name(name, non_ascii);
    let mut stored_bytes = null();
    let mut result = 0;
    let status = unsafe {
        nat_rust_create_interned_symbol(
            bytes, len, encoding, name_type, &mut stored_bytes, native_exception, &mut result,
        )
    };
    let symbol = read_outcome(status, result)? as *mut c_void;
    let key = SymbolKey { bytes: stored_bytes, ..key };
    // The allocator can run the collector before returning the new cell.
    let existing = unsafe { (*table).find(key) };
    if !existing.is_null() {
        return Ok(existing as u64);
    }
    unsafe { (*table).insert(Entry { key, symbol }) };
    Ok(symbol as u64)
}

/// # Safety
///
/// The caller holds the GC lock and supplies live name bytes and writable outcomes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_intern_symbol(
    bytes: *const u8, len: usize, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = unsafe { intern(bytes, len, encoding, native_exception) };
    unsafe { crate::write_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the GC lock and supplies writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_all_symbols(
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let table = addr_of_mut!(SYMBOLS);
        let (_, result) = ArrayHandle::create(unsafe { (*table).len }, native_exception)?;
        let mut index = 0;
        while index < unsafe { (*table).capacity } {
            let symbol = unsafe { (*(*table).entries.add(index)).symbol };
            if !symbol.is_null() {
                let mut detail = 0;
                let status = unsafe {
                    nat_rust_append_symbol(result.to_bits() as *mut c_void, symbol, native_exception, &mut detail)
                };
                read_outcome(status, detail)?;
            }
            index = index.wrapping_add(1);
        }
        Ok::<Value, _>(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller holds the GC lock and supplies a live visitor and writable outcomes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_visit_symbols(
    visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let table = addr_of_mut!(SYMBOLS);
    let mut index = 0;
    while index < unsafe { (*table).capacity } {
        let symbol = unsafe { (*(*table).entries.add(index)).symbol };
        if !symbol.is_null() {
            let status = unsafe { nat_rust_visit_cell(visitor, symbol, native_exception, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

// Keep this in sync with SymbolString in symbol_object.cpp.
#[repr(u8)]
enum SymbolString {
    Chilled,
    Frozen,
    QuoteSource,
}

extern "C" {
    fn nat_rust_symbol_bytes(symbol: *const c_void, length: *mut usize) -> *const u8;
    fn nat_rust_symbol_needs_quotes(symbol: *const c_void) -> bool;
    fn nat_rust_create_symbol_string(
        symbol: *const c_void, kind: SymbolString, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_append_string_bytes(
        output: *mut c_void, bytes: *const u8, length: usize, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

fn create_string(symbol: *const c_void, kind: SymbolString, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_create_symbol_string(symbol, kind, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// # Safety
///
/// The symbol must be live and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_symbol_to_s(
    symbol: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(create_string(symbol, SymbolString::Chilled, native_exception), payload) }
}

/// # Safety
///
/// The symbol and its cache slot must be live, both outcome slots must be
/// writable, and the caller must hold the GC lock.
#[no_mangle]
unsafe extern "C" fn nat_rust_symbol_name(
    symbol: *const c_void, cache: *mut *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let current = unsafe { cache.read() };
        if !current.is_null() {
            return Ok(Value::from_bits(current as u64));
        }

        let name = create_string(symbol, SymbolString::Frozen, native_exception)?;
        unsafe { cache.write(name.to_bits() as *mut c_void) };
        Ok(name)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment and symbol must be live and both outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_symbol_inspect(
    env: *mut c_void, symbol: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let result = format_start(c":", native_exception)?;
        if unsafe { nat_rust_symbol_needs_quotes(symbol) } {
            let source = create_string(symbol, SymbolString::QuoteSource, native_exception)?;
            let quoted = quote_string(env, source.to_bits() as *mut c_void, false, native_exception)?;
            format_append(result, quoted, c"", native_exception)?;
        } else {
            let mut length = 0;
            let bytes = unsafe { nat_rust_symbol_bytes(symbol, &mut length) };
            let mut detail = 0;
            let status = unsafe {
                nat_rust_append_string_bytes(result.to_bits() as *mut c_void, bytes, length, native_exception, &mut detail)
            };
            read_outcome(status, detail)?;
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The symbol and any heap object referenced by the argument must be live.
#[no_mangle]
unsafe extern "C" fn nat_rust_compare_symbols(symbol: *const c_void, other: Value) -> Value {
    if unsafe { nat_rust_value_type(other) } != SYMBOL {
        return Value::NIL;
    }
    let mut left_len = 0;
    let mut right_len = 0;
    let left = unsafe { nat_rust_symbol_bytes(symbol, &mut left_len) };
    let right = unsafe { nat_rust_symbol_bytes(other.to_bits() as *const c_void, &mut right_len) };
    ordering_value(byte_order(left, left_len, right, right_len))
}

/// # Safety
///
/// The symbol must be live.
#[no_mangle]
unsafe extern "C" fn nat_rust_symbol_is_empty(symbol: *const c_void) -> bool {
    let mut length = 0;
    unsafe { nat_rust_symbol_bytes(symbol, &mut length) };
    length == 0
}


extern "C" {
    fn nat_rust_create_symbol_proc(
        symbol: Value, arity: c_int, parameters: *const ParamDescriptor, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_symbol_proc_no_receiver(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

/// # Safety
///
/// The symbol and both outcome slots must be live. The parameter table is
/// promoted to static storage for the lifetime of the Proc.
#[no_mangle]
unsafe extern "C" fn nat_rust_symbol_to_proc(
    symbol: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    const PARAMETERS: &[ParamDescriptor] =
        &[ParamDescriptor::ANONYMOUS_REQUIRED, ParamDescriptor::ANONYMOUS_REST, ParamDescriptor::TERMINATOR];
    unsafe { nat_rust_create_symbol_proc(symbol, -2, PARAMETERS.as_ptr(), native_exception, payload) }
}

/// # Safety
///
/// The invocation frame, captured symbol, arguments and optional block must
/// stay live across dispatch. Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_call_symbol_proc(
    env: *mut c_void, name: *mut c_void, args: *const c_void, block: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let Some((receiver, tail)) = unsafe { Args::split_first(args, native_exception) }? else {
            let mut detail = 0;
            let status = unsafe { nat_rust_symbol_proc_no_receiver(env, native_exception, &mut detail) };
            return read_value_outcome(status, detail);
        };
        unsafe { forward_send(env, receiver, name, &tail, block, true, native_exception) }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}


// Keep this C ABI enum in sync with SymbolMatch in symbol_object.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native bindings select the operation.
enum SymbolMatch {
    Index,
    Match,
    Predicate,
}

extern "C" {
    fn nat_rust_get_symbol_name(
        env: *mut c_void, symbol: *const c_void, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_symbol_match_reverse(
        env: *mut c_void, pattern: Value, subject: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_symbol_match_string_error(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

/// # Safety
///
/// The environment, symbol, pattern, optional position and block must stay
/// live across callbacks. Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_symbol(
    env: *mut c_void, symbol: *const c_void, argument: Value, position: Value, supplied: bool, operation: SymbolMatch,
    block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let pattern = if matches!(operation, SymbolMatch::Index) {
            if unsafe { nat_rust_value_type(argument) } == STRING {
                let status = unsafe { nat_rust_symbol_match_string_error(env, native_exception, &mut detail) };
                return read_value_outcome(status, detail);
            }
            argument
        } else {
            string_match_pattern(env, argument, false, native_exception)?
        };

        let status = unsafe { nat_rust_get_symbol_name(env, symbol, native_exception, &mut detail) };
        let subject = read_value_outcome(status, detail)?;
        let position = supplied.then_some(position);
        match operation {
            SymbolMatch::Match => {
                // Regexp#match publishes directly to the Ruby caller's match scope.
                let caller = unsafe { caller_environment(env) };
                let result = send_regexp_match(caller, pattern, subject, position, null_mut(), native_exception)?;
                if result.is_nil() || block.is_null() {
                    return Ok(result);
                }
                unsafe { Block::new(env, block, native_exception) }.run(&[result])
            }
            SymbolMatch::Predicate => regexp_match(
                env, null_mut(), pattern, subject, position, MatchOperation::Predicate, null_mut(), native_exception,
            ),
            SymbolMatch::Index if unsafe { nat_rust_value_is_regexp(argument) } => {
                let caller = unsafe { caller_environment(env) };
                regexp_match(env, caller, pattern, subject, None, MatchOperation::Index, null_mut(), native_exception)
            }
            SymbolMatch::Index => {
                let status = unsafe { nat_rust_symbol_match_reverse(env, pattern, subject, native_exception, &mut detail) };
                read_value_outcome(status, detail)
            }
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, symbol and arguments must be live across coercion and
/// allocation. Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_slice_symbol(
    env: *mut c_void, symbol: *const c_void, index: Value, count: Value, supplied: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        let mut detail = 0;
        let status = unsafe { nat_rust_get_symbol_name(env, symbol, native_exception, &mut detail) };
        let name = read_value_outcome(status, detail)?;
        slice_string(env, name.to_bits() as *mut c_void, index, supplied.then_some(count), false, native_exception)
    })();
    unsafe { write_value_outcome(result, payload) }
}
