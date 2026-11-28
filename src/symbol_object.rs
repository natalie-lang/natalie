use crate::{
    args::Args, array_object::ArrayHandle, format_append, format_start, nat_rust_append_symbol, nat_rust_visit_cell,
    method::ParamDescriptor, object::{nat_rust_value_type, SYMBOL}, read_outcome, read_value_outcome,
    regexp_object::{regexp_match, MatchOperation},
    string_object::{byte_order, dispatch_regexp_match, ordering_value, quote_string, slice_string, string_match_index, string_match_pattern},
    value::{forward_send, identity_hash}, write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::mem::size_of;
use core::ptr::{addr_of_mut, null_mut};

extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn abort() -> !;
    fn memcmp(left: *const c_void, right: *const c_void, len: usize) -> c_int;
    fn nat_rust_default_symbol_encoding(ascii: bool) -> *mut c_void;
    fn nat_rust_symbol_allows_non_ascii(encoding: *mut c_void) -> bool;
    fn malloc(size: usize) -> *mut c_void;
    fn memcpy(destination: *mut c_void, source: *const c_void, len: usize) -> *mut c_void;
    fn nat_rust_encoding_default(kind: u8) -> *mut c_void;
}

// A Symbol is an object header followed by this data. Rust lays the object
// out itself; symbol_object.hpp mirrors it for the C++ handle class. The name
// is a StringBuffer (bytes, length, capacity). Symbols are never collected,
// so nothing frees it.
#[repr(C)]
struct SymbolData {
    name_bytes: *mut u8,
    name_length: usize,
    name_capacity: usize,
    name_cache: *mut c_void,
    encoding: *mut c_void,
    name_type: NameType,
}

const SYMBOL_DATA_OFFSET: usize = 48;
const SYMBOL_SIZE: usize = SYMBOL_DATA_OFFSET + size_of::<SymbolData>();
// Keep in sync with EncodingDefault in encoding_object.cpp.
const DEFAULT_EXTERNAL: u8 = 0;
const DEFAULT_INTERNAL: u8 = 1;

fn symbol_data(symbol: *const c_void) -> *mut SymbolData {
    symbol.cast::<u8>().wrapping_add(SYMBOL_DATA_OFFSET).cast_mut().cast()
}

/// The data of a Symbol, for the C++ handle class.
#[no_mangle]
extern "C" fn nat_rust_symbol_data(symbol: *const c_void) -> *mut SymbolData {
    symbol_data(symbol)
}

/// # Safety
///
/// `symbol` must be a live Symbol.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_symbol_bytes(symbol: *const c_void, length: *mut usize) -> *const u8 {
    let data = unsafe { &*symbol_data(symbol) };
    unsafe { length.write(data.name_length) };
    data.name_bytes
}

fn needs_quotes(symbol: *const c_void) -> bool {
    matches!(unsafe { &(*symbol_data(symbol)).name_type }, NameType::Invalid)
}

// Allocates a frozen Symbol holding a copy of the name. Bootstrap interns
// names before the encoding registry is populated, so a null encoding falls
// back to the default internal, then external, encoding.
fn create_symbol(
    bytes: *const u8, len: usize, mut encoding: *mut c_void, name_type: NameType, native_exception: *mut c_void,
) -> RubyResult<*mut c_void> {
    let name = unsafe { malloc(len.wrapping_add(1)) }.cast::<u8>();
    if name.is_null() {
        unsafe { abort() };
    }
    unsafe {
        memcpy(name.cast(), bytes.cast(), len);
        name.wrapping_add(len).write(0);
    }
    if encoding.is_null() {
        encoding = unsafe { nat_rust_encoding_default(DEFAULT_INTERNAL) };
    }
    if encoding.is_null() {
        encoding = unsafe { nat_rust_encoding_default(DEFAULT_EXTERNAL) };
    }
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Symbol) };
    let cell = crate::object::allocate_object(klass, SYMBOL, SYMBOL_SIZE, native_exception)?;
    unsafe {
        symbol_data(cell.cast()).write(SymbolData {
            name_bytes: name,
            name_length: len,
            name_capacity: len,
            name_cache: null_mut(),
            encoding,
            name_type,
        });
        crate::object::nat_rust_freeze_object_data(crate::object::object_header(cell.cast()));
    }
    Ok(cell.cast())
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = unsafe { &*symbol_data(object) };
    let status = unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(data.name_cache as u64), native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(data.encoding as u64), native_exception, payload) }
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
    let symbol = create_symbol(bytes, len, encoding, name_type, native_exception)?;
    let key = SymbolKey { bytes: unsafe { (*symbol_data(symbol)).name_bytes }, ..key };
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

// A String of the name: chilled for Symbol#to_s, frozen for #name, or
// UTF-8 for quoting the source.
fn create_string(symbol: *const c_void, kind: SymbolString, native_exception: *mut c_void) -> RubyResult<Value> {
    let data = unsafe { &*symbol_data(symbol) };
    let encoding = if matches!(kind, SymbolString::QuoteSource) || data.encoding.is_null() { crate::string_object::utf8_encoding() } else { data.encoding };
    let string = crate::string_object::string_from_bytes(data.name_bytes, data.name_length, encoding, native_exception)?;
    match kind {
        SymbolString::Chilled => crate::string_object::set_chilled_by_symbol(string),
        SymbolString::Frozen => unsafe { crate::object::nat_rust_freeze_value(string) },
        SymbolString::QuoteSource => {}
    }
    Ok(string)
}

/// Symbol#to_s: a chilled String of the name.
pub(crate) fn symbol_to_s(symbol: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    create_string(symbol.to_bits() as *const c_void, SymbolString::Chilled, native_exception)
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

/// Symbol#name: the symbol's frozen, cached name String.
pub(crate) fn symbol_name(symbol: *const c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let cache = unsafe { &raw mut (*symbol_data(symbol)).name_cache };
    let mut detail = 0;
    let status = unsafe { nat_rust_symbol_name(symbol, cache, native_exception, &mut detail) };
    read_value_outcome(status, detail)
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
        if needs_quotes(symbol) {
            let source = create_string(symbol, SymbolString::QuoteSource, native_exception)?;
            let quoted = quote_string(env, source.to_bits() as *mut c_void, false, native_exception)?;
            format_append(result, quoted, c"", native_exception)?;
        } else {
            let mut length = 0;
            let bytes = unsafe { nat_rust_symbol_bytes(symbol, &mut length) };
            let mut detail = 0;
            let status = unsafe {
                crate::string_object::nat_rust_append_string_bytes(result.to_bits() as *mut c_void, bytes, length, native_exception, &mut detail)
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


// The body of a Symbol#to_proc lambda, whose closure holds the symbol.
unsafe extern "C" fn run_symbol_proc(
    env: *mut c_void, _receiver: Value, args: *mut c_void, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let name = unsafe { crate::block::closure_value(env, 0) };
    unsafe { nat_rust_call_symbol_proc(env, name.to_bits() as *mut c_void, args, block, native_exception, payload) }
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
    let closure = crate::block::closure_env(&[symbol]);
    let block = unsafe { crate::block::checked_block(symbol, closure, run_symbol_proc, -2, false, PARAMETERS.as_ptr().cast()) };
    unsafe { crate::block::set_block_type(block, crate::block::LAMBDA_BLOCK) };
    unsafe { write_value_outcome(crate::proc_object::new_proc(block, 0, native_exception), payload) }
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
            let status = unsafe { symbol_proc_no_receiver(env, native_exception, &mut detail) };
            return read_value_outcome(status, detail);
        };
        unsafe { forward_send(env, receiver, name, &tail, block, true, native_exception) }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}


#[derive(Clone, Copy)]
enum SymbolMatch {
    Index,
    Match,
    Predicate,
}


/// # Safety
///
/// The environment, symbol, pattern, optional position and block must stay
/// live across callbacks. Both outcome slots must be writable.
#[no_mangle]
unsafe fn nat_rust_match_symbol(
    env: *mut c_void, symbol: *const c_void, argument: Value, position: Value, supplied: bool, operation: SymbolMatch,
    block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let pattern = if matches!(operation, SymbolMatch::Index) {
            argument
        } else {
            string_match_pattern(env, argument, false, native_exception)?
        };

        let subject = symbol_name(symbol, native_exception)?;
        let position = supplied.then_some(position);
        match operation {
            SymbolMatch::Match => dispatch_regexp_match(env, pattern, subject, position, block, native_exception),
            SymbolMatch::Predicate => regexp_match(
                env, null_mut(), pattern, subject, position, MatchOperation::Predicate, null_mut(), native_exception,
            ),
            SymbolMatch::Index => string_match_index(env, subject, pattern, native_exception),
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, symbol and arguments must be live across coercion and
/// allocation. Both outcome slots must be writable.
#[no_mangle]
unsafe fn nat_rust_slice_symbol(
    env: *mut c_void, symbol: *const c_void, index: Value, count: Value, supplied: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        let name = symbol_name(symbol, native_exception)?;
        slice_string(env, name.to_bits() as *mut c_void, index, supplied.then_some(count), false, native_exception)
    })();
    unsafe { write_value_outcome(result, payload) }
}

fn status_value(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn symbol_pointer(symbol: Value) -> *const c_void {
    symbol.to_bits() as *const c_void
}

fn match_symbol(
    env: *mut c_void, symbol: Value, args: &crate::rust_method::MethodArgs, operation: SymbolMatch, block: *mut c_void,
    ne: *mut c_void,
) -> RubyResult<Value> {
    let supplied = args.len() > 1;
    let position = if supplied { args.get(1) } else { Value::NIL };
    status_value(|payload| unsafe {
        nat_rust_match_symbol(env, symbol_pointer(symbol), args.get(0), position, supplied, operation, block, ne, payload)
    })
}

crate::rust_method::rust_method!(nat_rust_symbol_cmp, |_, symbol, args, _, _, _| {
    Ok(unsafe { nat_rust_compare_symbols(symbol_pointer(symbol), args.get(0)) })
});
crate::rust_method::rust_method!(nat_rust_symbol_match_operator, |env, symbol, args, _, _, ne| {
    match_symbol(env, symbol, &args, SymbolMatch::Index, core::ptr::null_mut(), ne)
});
crate::rust_method::rust_method!(nat_rust_symbol_match, |env, symbol, args, _, block, ne| {
    match_symbol(env, symbol, &args, SymbolMatch::Match, block, ne)
});
crate::rust_method::rust_method!(nat_rust_symbol_match_p, |env, symbol, args, _, _, ne| {
    match_symbol(env, symbol, &args, SymbolMatch::Predicate, core::ptr::null_mut(), ne)
});
crate::rust_method::rust_method!(nat_rust_symbol_slice, |env, symbol, args, _, _, ne| {
    let supplied = args.len() > 1;
    let count = if supplied { args.get(1) } else { Value::NIL };
    status_value(|payload| unsafe { nat_rust_slice_symbol(env, symbol_pointer(symbol), args.get(0), count, supplied, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_symbol_empty_p, |_, symbol, _, _, _, _| {
    Ok(Value::from_bool(unsafe { nat_rust_symbol_is_empty(symbol_pointer(symbol)) }))
});
crate::rust_method::rust_method!(nat_rust_symbol_encoding, |env, symbol, _, _, _, _| {
    extern "C" {
        }
    Ok(Value::from_bits(crate::encoding::nat_rust_value_encoding(env, symbol) as u64))
});
crate::rust_method::rust_method!(nat_rust_symbol_inspect_method, |env, symbol, _, _, _, ne| {
    status_value(|payload| unsafe { nat_rust_symbol_inspect(env, symbol_pointer(symbol), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_symbol_to_s_method, |_, symbol, _, _, _, ne| {
    status_value(|payload| unsafe { nat_rust_symbol_to_s(symbol_pointer(symbol), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_symbol_to_sym, |_, symbol, _, _, _, _| Ok(symbol));
crate::rust_method::rust_method!(nat_rust_symbol_to_proc_method, |_, symbol, _, _, _, ne| {
    status_value(|payload| unsafe { nat_rust_symbol_to_proc(symbol, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_symbol_start_with_p, |env, symbol, args, _, _, ne| {
    extern "C" {
        fn nat_rust_has_string_affix(
            env: *mut c_void, caller: *mut c_void, string: *mut c_void, args: *const c_void, count: usize, suffix: bool,
            native_exception: *mut c_void, payload: *mut u64,
        ) -> Status;
    }
    let string = status_value(|payload| unsafe { nat_rust_symbol_to_s(symbol_pointer(symbol), ne, payload) })?;
    // The caller's frame receives $~ when a Regexp prefix matches.
    let caller = unsafe { crate::env::caller_environment(env) };
    status_value(|payload| unsafe {
        nat_rust_has_string_affix(env, caller, string.to_bits() as *mut c_void, args.frame(), args.len(), false, ne, payload)
    })
});

unsafe fn nat_rust_symbol_name_cache(symbol: Value) -> *mut *mut c_void {
    unsafe { &raw mut (*symbol_data(symbol_pointer(symbol))).name_cache }
}

crate::rust_method::rust_method!(nat_rust_symbol_all_symbols, |_, _, _, _, _, ne| {
    let _lock = crate::gc::GcLock::new();
    status_value(|payload| unsafe { nat_rust_all_symbols(ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_symbol_name_method, |_, symbol, _, _, _, ne| {
    let _lock = crate::gc::GcLock::new();
    status_value(|payload| unsafe { nat_rust_symbol_name(symbol_pointer(symbol), nat_rust_symbol_name_cache(symbol), ne, payload) })
});

unsafe fn symbol_proc_no_receiver(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Text(b"no receiver given")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

fn name_type(symbol: Value) -> &'static NameType {
    unsafe { &(*symbol_data(symbol.to_bits() as *const c_void)).name_type }
}

pub(crate) fn is_local_name(symbol: Value) -> bool {
    matches!(name_type(symbol), NameType::Local)
}

pub(crate) fn is_constant_name(symbol: Value) -> bool {
    matches!(name_type(symbol), NameType::Const)
}

pub(crate) fn is_global_variable_name(symbol: Value) -> bool {
    matches!(name_type(symbol), NameType::Global)
}

pub(crate) fn is_class_variable_name(symbol: Value) -> bool {
    matches!(name_type(symbol), NameType::CVar)
}

// The name's bytes, for messages.
pub(crate) fn name_part(symbol: Value) -> crate::errors::Part<'static> {
    let data = unsafe { &*symbol_data(symbol.to_bits() as *const c_void) };
    crate::errors::Part::Bytes(data.name_bytes, data.name_length)
}

pub(crate) fn is_instance_variable_name(symbol: Value) -> bool {
    matches!(name_type(symbol), NameType::IVar)
}

pub(crate) fn symbol_encoding(symbol: Value) -> *mut c_void {
    unsafe { (*symbol_data(symbol.to_bits() as *const c_void)).encoding }
}
