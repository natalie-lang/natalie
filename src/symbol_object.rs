use crate::object::Gc;
use crate::{
    args::Args,
    format_append, format_start,
    method::ParamDescriptor,
    nat_rust_visit_cell,
    object::{type_of, SYMBOL},
    regexp_object::{regexp_match, MatchOperation},
    string_object::{
        byte_order, dispatch_regexp_match, ordering_value, quote_string, slice_string, string_match_index, string_match_pattern,
    },
    value::{forward_send, identity_hash},
    write_value_outcome, ArrayObject, RubyResult, Status, Value,
};
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn memcpy(destination: *mut c_void, source: *const c_void, len: usize) -> *mut c_void;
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

#[repr(C)]
struct SymbolObject {
    base: crate::object::RObject,
    data: SymbolData,
}

unsafe impl crate::object::ObjectType for SymbolObject {
    const TYPE: core::ffi::c_int = crate::object::SYMBOL;
}

const _: () = assert!(core::mem::offset_of!(SymbolObject, data) == 48);
const SYMBOL_SIZE: usize = core::mem::size_of::<SymbolObject>();
// Keep in sync with EncodingDefault in encoding_object.cpp.
const DEFAULT_EXTERNAL: u8 = 0;
const DEFAULT_INTERNAL: u8 = 1;

// The data of a Symbol, which lives as long as the process; aborts for
// anything else.
/// A Symbol.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct SymbolRef(crate::object::Gc<SymbolObject>);

impl PartialEq for SymbolRef {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_ptr() == other.0.as_ptr()
    }
}

impl Eq for SymbolRef {}

impl SymbolRef {
    pub(crate) fn from_value(value: Value) -> Option<Self> {
        crate::object::Gc::<SymbolObject>::from_value_of_types(value, &[crate::object::SYMBOL]).map(Self)
    }

    /// The Symbol `value`; aborts for anything else.
    pub(crate) fn expect(value: Value) -> Self {
        Self::from_value(value).unwrap_or_else(|| crate::abort())
    }

    /// The Symbol at `symbol`, a pointer from native code; aborts for anything else.
    pub(crate) fn expect_ptr(symbol: *const c_void) -> Self {
        Self::expect(Value::from_bits(symbol as u64))
    }

    pub(crate) fn as_void(self) -> *mut c_void {
        self.0.as_ptr().cast()
    }

    pub(crate) fn value(self) -> Value {
        self.0.value()
    }

    /// The symbol's name bytes. Symbols are never collected and their names
    /// never change.
    pub(crate) fn name(self) -> &'static [u8] {
        let data = unsafe { &*symbol_data(self.as_void()) };
        if data.name_length == 0 {
            &[]
        } else {
            unsafe { core::slice::from_raw_parts(data.name_bytes, data.name_length) }
        }
    }
}

fn symbol_data(symbol: *const c_void) -> *mut SymbolData {
    let Some(object) = crate::object::Gc::<SymbolObject>::from_value_of_types(Value::from_bits(symbol as u64), &[crate::object::SYMBOL])
    else {
        crate::abort()
    };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).data) as *mut SymbolData }
}

fn needs_quotes(symbol: *const c_void) -> bool {
    matches!(unsafe { &(*symbol_data(symbol)).name_type }, NameType::Invalid)
}

// Allocates a frozen Symbol holding a copy of the name. Bootstrap interns
// names before the encoding registry is populated, so a null encoding falls
// back to the default internal, then external, encoding.
fn create_symbol(bytes: *const u8, len: usize, mut encoding: *mut c_void, name_type: NameType) -> RubyResult<*mut c_void> {
    let name = unsafe { malloc(len.wrapping_add(1)) }.cast::<u8>();
    if name.is_null() {
        crate::abort();
    }
    unsafe {
        memcpy(name.cast(), bytes.cast(), len);
        name.wrapping_add(len).write(0);
    }
    if encoding.is_null() {
        encoding = crate::encoding::nat_rust_encoding_default(DEFAULT_INTERNAL);
    }
    if encoding.is_null() {
        encoding = crate::encoding::nat_rust_encoding_default(DEFAULT_EXTERNAL);
    }
    let klass = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Symbol);
    let cell = crate::object::allocate_object(klass, SYMBOL, SYMBOL_SIZE)?;
    unsafe {
        symbol_data(cell.cast()).write(SymbolData {
            name_bytes: name,
            name_length: len,
            name_capacity: len,
            name_cache: null_mut(),
            encoding,
            name_type,
        });
        crate::object::freeze_object(Value::from_bits(cell as u64));
    }
    Ok(cell.cast())
}

/// # Safety
///
/// `object` is a live Symbol cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let data = unsafe { &*symbol_data(object) };
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(data.name_cache as u64)) };
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(data.encoding as u64)) }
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
        [first, rest @ ..] => identifier_start(*first, non_ascii) && rest.iter().all(|&byte| identifier_continue(byte, non_ascii)),
        [] => false,
    }
}

fn is_global_name(name: &[u8], non_ascii: bool) -> bool {
    match name {
        [b'!' | b'?' | b'~' | b'&' | b'`' | b'\'' | b'+' | b'=' | b'\\' | b'/' | b',' | b';' | b'.' | b'<' | b'>' | b':' | b'"' | b'*'
        | b'$' | b'@' | b'0'] => true,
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
        b"!" | b"!=" | b"!~" | b"%" | b"&" | b"/" | b"^" | b"`" | b"|" | b"~" | b"*" | b"**" | b"+" | b"+@" | b"-" | b"-@" | b"<"
        | b"<<" | b"<=" | b"<=>" | b">" | b">>" | b">=" | b"==" | b"=~" | b"===" | b"[]" | b"[]=" => NameType::Junk,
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
    entries: Vec<Option<Entry>>,
    len: usize,
}

// Symbols, found by name and encoding.
static SYMBOLS: crate::gc::GcCell<InternTable> = crate::gc::GcCell::new(InternTable { entries: Vec::new(), len: 0 });

impl SymbolKey {
    fn bytes(&self) -> &[u8] {
        // Keys point at a symbol's name bytes (which live as long as the
        // process) or at the caller's bytes for the lookup's duration.
        if self.len == 0 {
            &[]
        } else {
            unsafe { core::slice::from_raw_parts(self.bytes, self.len) }
        }
    }

    fn matches(&self, other: &SymbolKey) -> bool {
        self.hash == other.hash && self.encoding == other.encoding && self.bytes() == other.bytes()
    }
}

impl InternTable {
    // The index of `key`'s entry, or of the empty slot where it belongs.
    fn slot(&self, key: &SymbolKey) -> usize {
        let mask = self.entries.len().wrapping_sub(1);
        let mut index = key.hash & mask;
        loop {
            match &self.entries[index] {
                Some(existing) if !existing.key.matches(key) => index = index.wrapping_add(1) & mask,
                _ => return index,
            }
        }
    }

    fn find(&self, key: &SymbolKey) -> Option<*mut c_void> {
        if self.entries.is_empty() {
            return None;
        }
        self.entries[self.slot(key)].map(|entry| entry.symbol)
    }

    fn grow(&mut self) {
        let capacity = self.entries.len().saturating_mul(2).max(1024);
        let old = core::mem::replace(&mut self.entries, Vec::new());
        self.entries.resize(capacity, None);
        for entry in old.into_iter().flatten() {
            let index = self.slot(&entry.key);
            self.entries[index] = Some(entry);
        }
    }

    fn insert(&mut self, entry: Entry) {
        let capacity = self.entries.len();
        if self.len >= capacity.wrapping_sub(capacity >> 2) {
            self.grow();
        }
        let index = self.slot(&entry.key);
        self.entries[index] = Some(entry);
        self.len = self.len.wrapping_add(1);
    }

    fn symbols(&self) -> impl Iterator<Item = *mut c_void> + '_ {
        self.entries.iter().flatten().map(|entry| entry.symbol)
    }
}

fn intern(name: &[u8], encoding: *mut c_void) -> RubyResult<u64> {
    let (bytes, len) = (name.as_ptr(), name.len());
    let mut hash = 0xcbf29ce484222325u64;
    let mut ascii = true;
    for &byte in name {
        ascii &= byte < 0x80;
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    let encoding = if ascii {
        null_mut()
    } else if encoding.is_null() {
        crate::encoding::nat_rust_default_symbol_encoding(false)
    } else {
        encoding
    };
    let key = SymbolKey { bytes, len, encoding, hash: identity_hash(hash ^ encoding as u64) };
    if let Some(existing) = SYMBOLS.with_ref(|table| table.find(&key)) {
        return Ok(existing as u64);
    }

    let encoding = if ascii { crate::encoding::nat_rust_default_symbol_encoding(true) } else { encoding };
    let non_ascii = !ascii && crate::encoding::nat_rust_symbol_allows_non_ascii(encoding);
    let name_type = classify_name(name, non_ascii);
    let symbol = create_symbol(bytes, len, encoding, name_type)?;
    let key = SymbolKey { bytes: unsafe { (*symbol_data(symbol)).name_bytes }, ..key };
    // The allocator can run the collector before returning the new cell.
    let symbol = SYMBOLS.with(|table| match table.find(&key) {
        Some(existing) => existing,
        None => {
            table.insert(Entry { key, symbol });
            symbol
        }
    });
    Ok(symbol as u64)
}

/// The Symbol named `name` in `encoding` (null for the default).
pub(crate) fn intern_symbol(name: &[u8], encoding: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    intern(name, encoding).map(Value::from_bits)
}

pub(crate) fn intern_method_name(name: &[u8]) -> RubyResult<Value> {
    const CACHE_SIZE: usize = 1024;
    static CACHE: [AtomicPtr<SymbolObject>; CACHE_SIZE] = [const { AtomicPtr::new(null_mut()) }; CACHE_SIZE];
    let index = identity_hash(name.as_ptr() as u64) & (CACHE_SIZE - 1);
    let Some(slot) = CACHE.get(index) else {
        return intern_symbol(name, null_mut());
    };
    let cached = slot.load(Ordering::Acquire);
    if !cached.is_null() {
        // Symbols and their name bytes live for the lifetime of the runtime.
        // Check the bytes even when a caller reuses a name's address, such as
        // when loading another compiled module at the same address.
        let data = unsafe { &raw const (*cached).data };
        let bytes = unsafe { crate::encoding::raw_slice((*data).name_bytes, (*data).name_length) };
        if bytes == name {
            return Ok(Value::from_bits(cached as u64));
        }
    }

    let symbol = intern_symbol(name, null_mut())?;
    // ASCII symbols are canonical across encodings.
    if name.is_ascii() {
        slot.store(SymbolRef::expect(symbol).0.as_ptr(), Ordering::Release);
    }
    Ok(symbol)
}

pub(crate) fn nat_rust_all_symbols(payload: &mut u64) -> Status {
    let outcome = (|| {
        let symbols: Vec<*mut c_void> = SYMBOLS.with_ref(|table| table.symbols().collect());
        let (_, result) = Gc::<ArrayObject>::create(symbols.len())?;
        for symbol in symbols {
            crate::array_object::collect_array_element(result, Value::from_bits(symbol as u64));
        }
        Ok::<Value, _>(result)
    })();
    write_value_outcome(outcome, payload)
}

/// # Safety
///
/// The caller holds the GC lock and supplies a live visitor and writable outcomes.
pub(crate) unsafe fn nat_rust_visit_symbols(visitor: *mut c_void) {
    SYMBOLS.with_ref(|table| {
        for symbol in table.symbols() {
            unsafe { nat_rust_visit_cell(visitor, symbol) };
        }
    })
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
fn create_string(symbol: *const c_void, kind: SymbolString) -> RubyResult<Value> {
    let data = unsafe { &*symbol_data(symbol) };
    let encoding = if matches!(kind, SymbolString::QuoteSource) || data.encoding.is_null() {
        crate::string_object::utf8_encoding()
    } else {
        data.encoding
    };
    let string = unsafe { crate::string_object::string_from_bytes(data.name_bytes, data.name_length, encoding) }?;
    match kind {
        SymbolString::Chilled => crate::string_object::set_chilled_by_symbol(string),
        SymbolString::Frozen => crate::object::nat_rust_freeze_value(string),
        SymbolString::QuoteSource => {}
    }
    Ok(string)
}

/// Symbol#to_s: a chilled String of the name.
pub(crate) fn symbol_to_s(symbol: Value) -> RubyResult<Value> {
    create_string(symbol.to_bits() as *const c_void, SymbolString::Chilled)
}

fn nat_rust_symbol_to_s(symbol: *const c_void) -> RubyResult<Value> {
    create_string(symbol, SymbolString::Chilled)
}

/// # Safety
///
/// The symbol and its cache slot must be live, both outcome slots must be
/// writable, and the caller must hold the GC lock.
unsafe fn nat_rust_symbol_name(symbol: *const c_void, cache: *mut *mut c_void) -> RubyResult<Value> {
    let outcome = (|| {
        let current = unsafe { cache.read() };
        if !current.is_null() {
            return Ok(Value::from_bits(current as u64));
        }

        let name = create_string(symbol, SymbolString::Frozen)?;
        unsafe { cache.write(name.to_bits() as *mut c_void) };
        Ok(name)
    })();
    outcome
}

/// Symbol#name: the symbol's frozen, cached name String.
pub(crate) fn symbol_name(symbol: *const c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let cache = unsafe { &raw mut (*symbol_data(symbol)).name_cache };
    unsafe { nat_rust_symbol_name(symbol, cache) }
}

fn nat_rust_symbol_inspect(env: crate::env::EnvRef, symbol: *const c_void) -> RubyResult<Value> {
    let outcome = (|| {
        let result = format_start(c":")?;
        if needs_quotes(symbol) {
            let source = create_string(symbol, SymbolString::QuoteSource)?;
            let quoted = quote_string(env, source.to_bits() as *mut c_void, false)?;
            format_append(result, quoted, c"")?;
        } else {
            crate::string_object::append_slice(result.to_bits() as *mut c_void, SymbolRef::expect_ptr(symbol).name())?;
        }
        Ok(result)
    })();
    outcome
}

fn nat_rust_compare_symbols(symbol: *const c_void, other: Value) -> Value {
    if type_of(other) != SYMBOL {
        return Value::NIL;
    }
    ordering_value(byte_order(SymbolRef::expect_ptr(symbol).name(), SymbolRef::expect(other).name()))
}

fn nat_rust_symbol_is_empty(symbol: *const c_void) -> bool {
    SymbolRef::expect_ptr(symbol).name().is_empty()
}

/// The body of a Symbol#to_proc lambda, whose closure holds the symbol.
///
/// # Safety
///
/// `env` is the frame of a Symbol#to_proc block, so its closure's local 0
/// holds the Symbol. `args` points to a live native argument frame and `block`
/// (if any) is live.
unsafe extern "C" fn run_symbol_proc(
    env: crate::env::EnvRef,
    _receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let name = crate::block::closure_value(env, 0);
    unsafe {
        crate::write_value_outcome(
            nat_rust_call_symbol_proc(
                env,
                crate::symbol_object::SymbolRef::expect(name),
                crate::rust_method::MethodArgs::from_frame(args),
                block,
            ),
            payload,
        )
    }
}

fn nat_rust_symbol_to_proc(symbol: Value) -> RubyResult<Value> {
    const PARAMETERS: &[ParamDescriptor] =
        &[ParamDescriptor::ANONYMOUS_REQUIRED, ParamDescriptor::ANONYMOUS_REST, ParamDescriptor::TERMINATOR];
    let closure = crate::block::closure_env(&[symbol]);
    let block = unsafe { crate::block::checked_block(symbol, closure, run_symbol_proc, -2, false, PARAMETERS.as_ptr().cast()) };
    crate::block::set_block_type(block, crate::block::LAMBDA_BLOCK);
    crate::proc_object::new_proc(Some(block), 0)
}

fn nat_rust_call_symbol_proc(
    env: crate::env::EnvRef,
    name: crate::symbol_object::SymbolRef,
    args: crate::rust_method::MethodArgs,
    block: Option<crate::block::BlockRef>,
) -> RubyResult<Value> {
    let outcome = (|| {
        let Some((receiver, tail)) = args.with_native(Args::split_first)? else {
            return symbol_proc_no_receiver(env);
        };
        forward_send(env, receiver, name, &tail, block, true)
    })();
    outcome
}

#[derive(Clone, Copy)]
enum SymbolMatch {
    Index,
    Match,
    Predicate,
}

fn nat_rust_match_symbol(
    env: crate::env::EnvRef,
    symbol: *const c_void,
    argument: Value,
    position: Value,
    supplied: bool,
    operation: SymbolMatch,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let outcome = (|| {
        let pattern = if matches!(operation, SymbolMatch::Index) { argument } else { string_match_pattern(env, argument, false)? };

        let subject = symbol_name(symbol)?;
        let position = supplied.then_some(position);
        match operation {
            SymbolMatch::Match => dispatch_regexp_match(env, pattern, subject, position, block),
            SymbolMatch::Predicate => {
                regexp_match(env, env, pattern, subject, position, MatchOperation::Predicate, crate::Block::empty(env))
            }
            SymbolMatch::Index => string_match_index(env, subject, pattern),
        }
    })();
    outcome
}

fn nat_rust_slice_symbol(env: crate::env::EnvRef, symbol: *const c_void, index: Value, count: Value, supplied: bool) -> RubyResult<Value> {
    let result = (|| {
        let name = symbol_name(symbol)?;
        slice_string(env, name.to_bits() as *mut c_void, index, supplied.then_some(count), false)
    })();
    result
}

fn status_value(call: impl FnOnce(&mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn symbol_pointer(symbol: Value) -> *const c_void {
    symbol.to_bits() as *const c_void
}

fn match_symbol(
    env: crate::env::EnvRef,
    symbol: Value,
    args: &crate::rust_method::MethodArgs,
    operation: SymbolMatch,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let supplied = args.len() > 1;
    let position = if supplied { args.get(1) } else { Value::NIL };
    nat_rust_match_symbol(env, symbol_pointer(symbol), args.get(0), position, supplied, operation, block)
}

crate::rust_method::rust_method!(nat_rust_symbol_cmp, |_, symbol, args, _, _| {
    Ok(nat_rust_compare_symbols(symbol_pointer(symbol), args.get(0)))
});
crate::rust_method::rust_method!(nat_rust_symbol_match_operator, |env, symbol, args, _, _| {
    match_symbol(env, symbol, &args, SymbolMatch::Index, crate::Block::empty(env))
});
crate::rust_method::rust_method!(nat_rust_symbol_match, |env, symbol, args, _, block| {
    match_symbol(env, symbol, &args, SymbolMatch::Match, block)
});
crate::rust_method::rust_method!(nat_rust_symbol_match_p, |env, symbol, args, _, _| {
    match_symbol(env, symbol, &args, SymbolMatch::Predicate, crate::Block::empty(env))
});
crate::rust_method::rust_method!(nat_rust_symbol_slice, |env, symbol, args, _, _| {
    let supplied = args.len() > 1;
    let count = if supplied { args.get(1) } else { Value::NIL };
    nat_rust_slice_symbol(env, symbol_pointer(symbol), args.get(0), count, supplied)
});
crate::rust_method::rust_method!(nat_rust_symbol_empty_p, |_, symbol, _, _, _| {
    Ok(Value::from_bool(nat_rust_symbol_is_empty(symbol_pointer(symbol))))
});
crate::rust_method::rust_method!(nat_rust_symbol_encoding, |env, symbol, _, _, _| {
    Ok(Value::from_bits(crate::encoding::nat_rust_value_encoding(env, symbol) as u64))
});
crate::rust_method::rust_method!(nat_rust_symbol_inspect_method, |env, symbol, _, _, _| {
    nat_rust_symbol_inspect(env, symbol_pointer(symbol))
});
crate::rust_method::rust_method!(nat_rust_symbol_to_s_method, |_, symbol, _, _, _| { nat_rust_symbol_to_s(symbol_pointer(symbol)) });
crate::rust_method::rust_method!(nat_rust_symbol_to_sym, |_, symbol, _, _, _| Ok(symbol));
crate::rust_method::rust_method!(nat_rust_symbol_to_proc_method, |_, symbol, _, _, _| { nat_rust_symbol_to_proc(symbol) });
crate::rust_method::rust_method!(nat_rust_symbol_start_with_p, |env, symbol, args, _, _| {
    let string = nat_rust_symbol_to_s(symbol_pointer(symbol))?;
    // The caller's frame receives $~ when a Regexp prefix matches.
    let caller = crate::env::caller_or_self(env);
    crate::string_object::nat_rust_has_string_affix(env, caller, string.to_bits() as *mut c_void, args, args.len(), false)
});

fn nat_rust_symbol_name_cache(symbol: Value) -> *mut *mut c_void {
    unsafe { &raw mut (*symbol_data(symbol_pointer(symbol))).name_cache }
}

crate::rust_method::rust_method!(nat_rust_symbol_all_symbols, |_, _, _, _, _| {
    let _lock = crate::gc::GcLock::new();
    status_value(|payload| nat_rust_all_symbols(payload))
});
crate::rust_method::rust_method!(nat_rust_symbol_name_method, |_, symbol, _, _, _| {
    let _lock = crate::gc::GcLock::new();
    unsafe { nat_rust_symbol_name(symbol_pointer(symbol), nat_rust_symbol_name_cache(symbol)) }
});

fn symbol_proc_no_receiver(env: crate::env::EnvRef) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Text(b"no receiver given")]);
    outcome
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
    crate::errors::Part::Text(SymbolRef::expect(symbol).name())
}

pub(crate) fn is_instance_variable_name(symbol: Value) -> bool {
    matches!(name_type(symbol), NameType::IVar)
}

pub(crate) fn symbol_encoding(symbol: Value) -> *mut c_void {
    unsafe { (*symbol_data(symbol.to_bits() as *const c_void)).encoding }
}
