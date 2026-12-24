use crate::object::Gc;
use crate::{
    hash_object::{create_hash, store_entry},
    match_data_object::{first_capture_begin, lookup_capture},
    nat_rust_visit_cell,
    object::value_is_frozen,
    read_outcome,
    string_object::{coerce_string_index, hex_digit, regexp_start_byte, write_utf8_character},
    value::{coerce_value, ValueConversion},
    write_outcome, ArrayObject, Block, RubyResult, Status, Value,
};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::ptr::null_mut;

// Keep these tags in sync with regexp_object.cpp.
#[repr(u8)]
enum PatternError {
    AlreadyInitialized,
    Uninitialized,
    OutOfMemory,
    UnicodeList,
    UnicodeRange,
    UnicodeEscape,
    HexEscape,
    ShortEscape,
    BinarySource,
    BinaryUnicodeEscape,
}

struct PatternOutput(Vec<u8>);

impl PatternOutput {
    // An empty output with room for `length * factor + extra` bytes, the
    // largest encoding its caller can write.
    fn with_capacity(length: usize, factor: usize, extra: usize) -> Result<Self, PatternError> {
        let capacity = length.checked_mul(factor).and_then(|size| size.checked_add(extra)).ok_or(PatternError::OutOfMemory)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(capacity).map_err(|_| PatternError::OutOfMemory)?;
        Ok(Self(bytes))
    }

    fn push(&mut self, byte: u8) {
        self.0.push(byte);
    }

    fn append(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    fn push_codepoint(&mut self, character: char) {
        if character.is_ascii() {
            // Let Onigmo decode the byte as a literal, even inside a character
            // class or an extended-mode pattern.
            let digit = |value: u8| {
                if value < 10 {
                    b'0'.wrapping_add(value)
                } else {
                    b'a'.wrapping_add(value.wrapping_sub(10))
                }
            };
            let byte = character as u8;
            self.push(b'\\');
            self.push(b'x');
            self.push(digit(byte >> 4));
            self.push(digit(byte & 15));
            return;
        }

        let mut encoded = [0u8; 4];
        let width = write_utf8_character(character, &mut encoded);
        self.append(&encoded[..width.min(4)]);
    }
}

struct PatternEncoding {
    fixed: bool,
    non_ascii_unicode: bool,
}

impl PatternEncoding {
    fn record_unicode(&mut self, character: char) {
        self.non_ascii_unicode |= !character.is_ascii();
        self.fixed |= !character.is_ascii();
    }
}

fn prepare_unicode_list(
    input: &mut impl Iterator<Item = u8>,
    output: &mut PatternOutput,
    encoding: &mut PatternEncoding,
) -> Result<(), PatternError> {
    let mut next = input.next();
    loop {
        while matches!(next, Some(byte) if byte.is_ascii_whitespace() || byte == b'\x0b') {
            next = input.next();
        }

        let mut codepoint = 0;
        let mut digits = 0u8;
        while let Some(digit) = next.and_then(hex_digit) {
            if digits == 6 {
                return Err(PatternError::UnicodeRange);
            }
            digits = digits.wrapping_add(1);
            codepoint = (codepoint << 4) | digit;
            next = input.next();
        }
        if digits == 0 {
            return Err(PatternError::UnicodeList);
        }
        let character = char::from_u32(codepoint).ok_or(PatternError::UnicodeRange)?;
        encoding.record_unicode(character);
        output.push_codepoint(character);

        while matches!(next, Some(byte) if byte.is_ascii_whitespace() || byte == b'\x0b') {
            next = input.next();
        }
        match next {
            Some(b'}') => return Ok(()),
            Some(byte) if byte.is_ascii_hexdigit() => {}
            _ => return Err(PatternError::UnicodeList),
        }
    }
}

fn prepare_pattern(bytes: &[u8], output: &mut PatternOutput, encoding: &mut PatternEncoding) -> Result<(), PatternError> {
    let mut input = bytes.iter();
    while let Some(&byte) = input.next() {
        if byte != b'\\' {
            encoding.fixed |= !byte.is_ascii();
            output.push(byte);
            continue;
        }
        let escape = *input.next().ok_or(PatternError::ShortEscape)?;
        if escape == b'u' {
            let first = *input.next().ok_or(PatternError::UnicodeEscape)?;
            if first == b'{' {
                prepare_unicode_list(&mut input.by_ref().copied(), output, encoding)?;
                continue;
            }
            let mut codepoint = hex_digit(first).ok_or(PatternError::UnicodeEscape)?;
            output.push(b'\\');
            output.push(b'u');
            output.push(first);
            let mut remaining = 3u8;
            while remaining != 0 {
                let digit = *input.next().ok_or(PatternError::UnicodeEscape)?;
                codepoint = (codepoint << 4) | hex_digit(digit).ok_or(PatternError::UnicodeEscape)?;
                output.push(digit);
                remaining = remaining.wrapping_sub(1);
            }
            encoding.record_unicode(char::from_u32(codepoint).ok_or(PatternError::UnicodeRange)?);
            continue;
        }

        output.push(b'\\');
        output.push(escape);
        match escape {
            b'p' => {
                encoding.fixed = true;
                if let Some(&byte) = input.next() {
                    output.push(byte);
                    if byte == b'{' {
                        // Onigmo needs a closing brace to report a bad property.
                        for byte in input.by_ref().copied().take_while(|byte| !matches!(*byte, b'}' | 0)) {
                            output.push(byte);
                        }
                        output.push(b'}');
                    }
                }
            }
            b'x' => {
                let first = *input.next().ok_or(PatternError::HexEscape)?;
                let mut byte = hex_digit(first).ok_or(PatternError::HexEscape)?;
                output.push(first);
                if let Some(&second) = input.clone().next() {
                    if let Some(digit) = hex_digit(second) {
                        input.next();
                        output.push(second);
                        byte = (byte << 4) | digit;
                    }
                }
                encoding.fixed |= byte > 0x7f;
            }
            _ => {}
        }
    }
    Ok(())
}

// Rewrites `input` into the pattern Onigmo compiles.
fn prepare_buffer(input: &[u8], encoding: &mut PatternEncoding) -> Result<Vec<u8>, PatternError> {
    // A one-digit codepoint and its delimiter can expand to a four-byte hex
    // escape. Reserve one more byte for an unclosed property.
    let mut output = PatternOutput::with_capacity(input.len(), 2, 1)?;
    prepare_pattern(input, &mut output, encoding)?;
    Ok(output.0)
}

// Keep these bits in sync with RegexOpts in regexp_object.hpp.
const IGNORE_CASE: c_int = 1;
const EXTENDED: c_int = 2;
const MULTILINE: c_int = 4;
const FIXED_ENCODING: c_int = 16;
const NO_ENCODING: c_int = 32;
const DISPLAYED_OPTIONS: c_int = IGNORE_CASE | EXTENDED | MULTILINE;
const RUBY_OPTIONS: c_int = DISPLAYED_OPTIONS | FIXED_ENCODING | NO_ENCODING;
const OPTION_LETTERS: [(c_int, u8); 3] = [(MULTILINE, b'm'), (IGNORE_CASE, b'i'), (EXTENDED, b'x')];

// Like MRI's rb_regexp_variant, entries are immutable after publication
// and owned by the regexp. Only the head of the list changes.
struct RegexpVariant {
    encoding: usize,
    compiled: *mut c_void,
    next: *mut RegexpVariant,
}

// `compiled` is published last, with Release ordering, so a reader that
// sees it non-null also sees `pattern` and `options`, which then never
// change.
#[repr(C)]
struct RegexpState {
    variants: core::sync::atomic::AtomicPtr<RegexpVariant>,
    compiled: core::sync::atomic::AtomicPtr<c_void>,
    pattern: *const c_void,
    options: c_int,
}

const _: () = assert!(core::mem::size_of::<RegexpState>() == 32);
const _: () = assert!(core::mem::align_of::<RegexpState>() == 8);

impl RegexpState {
    fn empty() -> Self {
        Self::new(null_mut(), core::ptr::null(), -1)
    }

    fn new(compiled: *mut c_void, pattern: *const c_void, options: c_int) -> Self {
        Self {
            variants: core::sync::atomic::AtomicPtr::new(null_mut()),
            compiled: core::sync::atomic::AtomicPtr::new(compiled),
            pattern,
            options,
        }
    }

    fn compiled(&self) -> *mut c_void {
        self.compiled.load(core::sync::atomic::Ordering::Acquire)
    }
}

impl Drop for RegexpState {
    fn drop(&mut self) {
        let mut next = *self.variants.get_mut();
        while !next.is_null() {
            let variant = unsafe { Box::from_raw(next) };
            unsafe { onig_free(variant.compiled) };
            next = variant.next;
        }
        let compiled = *self.compiled.get_mut();
        if !compiled.is_null() {
            unsafe { onig_free(compiled) };
        }
    }
}

/// # Safety
///
/// `state` points to writable, uninitialized RegexpState storage.
unsafe fn nat_rust_init_regexp(state: *mut RegexpState) {
    unsafe { state.write(RegexpState::empty()) };
}

/// A copy of a Regexp's state. Once compiled, a Regexp's state never
/// changes, and it's freed only with the Regexp, so the view's pointers stay
/// valid while the caller holds the Regexp.
#[derive(Clone, Copy)]
struct RegexpView {
    compiled: *mut c_void,
    pattern: *const c_void,
    options: c_int,
}

impl RegexpView {
    fn is_initialized(&self) -> bool {
        !self.compiled.is_null()
    }

    fn has_fixed_encoding(&self) -> bool {
        self.is_initialized() && self.options & FIXED_ENCODING != 0
    }
}

/// A Regexp.
#[derive(Clone, Copy)]
pub(crate) struct RegexpRef(Gc<RegexpObject>);

impl RegexpRef {
    pub(crate) fn from_value(value: Value) -> Option<Self> {
        Gc::<RegexpObject>::from_value_of_types(value, &[crate::object::REGEXP]).map(Self)
    }

    /// The Regexp `value`; aborts for anything else.
    pub(crate) fn expect(value: Value) -> Self {
        Self::from_value(value).unwrap_or_else(|| crate::abort())
    }

    fn state(self) -> *mut RegexpState {
        unsafe { core::ptr::addr_of_mut!((*self.0.as_ptr()).state) }
    }

    fn view(self) -> RegexpView {
        let state = self.state();
        // Only the atomic is read until it shows the state is published.
        let compiled = unsafe { (*core::ptr::addr_of!((*state).compiled)).load(core::sync::atomic::Ordering::Acquire) };
        if compiled.is_null() {
            return RegexpView { compiled, pattern: core::ptr::null(), options: -1 };
        }
        let (pattern, options) = unsafe { (core::ptr::addr_of!((*state).pattern).read(), core::ptr::addr_of!((*state).options).read()) };
        RegexpView { compiled, pattern, options }
    }

    // Installs a compiled state, handing it back if the Regexp was compiled
    // in the meantime. Installers serialize on the GC lock.
    fn install(self, mut compiled: RegexpState) -> Result<(), RegexpState> {
        use core::sync::atomic::Ordering;
        let _lock = crate::gc::GcLock::new();
        let state = self.state();
        if !unsafe { (*core::ptr::addr_of!((*state).compiled)).load(Ordering::Acquire) }.is_null() {
            return Err(compiled);
        }
        let engine = core::mem::replace(compiled.compiled.get_mut(), null_mut());
        unsafe {
            core::ptr::addr_of_mut!((*state).pattern).write(compiled.pattern);
            core::ptr::addr_of_mut!((*state).options).write(compiled.options);
            (*state).compiled.store(engine, Ordering::Release);
        }
        Ok(())
    }

    fn value(self) -> Value {
        Value::from_bits(self.0.as_ptr() as u64)
    }
}

// Keep these tags in sync with regexp_object.cpp.
#[repr(u8)]
enum OptionError {
    Unknown,
    NullByte,
    IntegerRange,
}

fn option_error<T>(env: crate::env::EnvRef, option: Value, error: OptionError) -> RubyResult<T> {
    nat_rust_regexp_option_error(env, option, error)?;
    crate::abort()
}

fn warn_on_options(env: crate::env::EnvRef, option: Value, ignored: bool) -> RubyResult<()> {
    nat_rust_regexp_option_warning(env, option, ignored).map(|_| ())
}

fn initialization_options(env: crate::env::EnvRef, option: Value) -> RubyResult<c_int> {
    if let Some(number) = option.as_fixnum() {
        return match c_int::try_from(number) {
            Ok(flags) => Ok(flags & RUBY_OPTIONS),
            Err(_) => option_error(env, option, OptionError::IntegerRange),
        };
    }
    if crate::object::is_string(option) {
        let string = option.to_bits() as *mut c_void;
        let copy = crate::string_object::string_to_vec(string);
        let bytes = &copy[..];
        if bytes.iter().any(|&byte| byte == 0) {
            return option_error(env, option, OptionError::NullByte);
        }
        let mut flags = 0;
        for &byte in bytes {
            flags |= match byte {
                b'i' => IGNORE_CASE,
                b'm' => MULTILINE,
                b'x' => EXTENDED,
                _ => return option_error(env, option, OptionError::Unknown),
            };
        }
        return Ok(flags);
    }
    if !option.is_truthy() {
        return Ok(0);
    }
    if !option.is_true() {
        warn_on_options(env, option, false)?;
    }
    Ok(IGNORE_CASE)
}

fn check_mutable(env: crate::env::EnvRef, regexp: Value) -> RubyResult<()> {
    if !value_is_frozen(regexp) {
        return Ok(());
    }
    nat_rust_regexp_assert_mutable(env, regexp).map(|_| ())
}

fn copy_inputs(env: crate::env::EnvRef, regexp: Value) -> RubyResult<(*mut c_void, c_int, *mut c_void)> {
    check_initialized(env, regexp)?;
    let view = RegexpRef::expect(regexp).view();
    let (pattern, flags) = (view.pattern.cast_mut(), view.options);
    let encoding = regexp_encoding(&view);
    // Retain the original preparation encoding for searches that recompile
    // an unfixed pattern against a different subject encoding.
    Ok((pattern, flags, encoding))
}

fn copy_into(target: RegexpRef, env: crate::env::EnvRef, source: Value) -> RubyResult<()> {
    let (pattern, options, encoding) = copy_inputs(env, source)?;
    compile_into(target, env, pattern, options, encoding)
}

fn regexp_initialize(env: crate::env::EnvRef, regexp: Value, source: Value, option: Value) -> RubyResult<Value> {
    let target = RegexpRef::expect(regexp);
    check_mutable(env, regexp)?;
    if target.view().is_initialized() {
        return pattern_error(env, null_mut(), PatternError::AlreadyInitialized);
    }
    let (pattern, options, encoding) = if crate::object::is_regexp(source) {
        if !option.is_nil() {
            warn_on_options(env, option, true)?;
        }
        copy_inputs(env, source)?
    } else {
        let options = initialization_options(env, option)?;
        let pattern = coerce_value(env, source, ValueConversion::String)?;
        (pattern.to_bits() as *mut c_void, options, null_mut())
    };
    // Option warnings and coercion can freeze or initialize the receiver.
    check_mutable(env, regexp)?;
    compile_into(target, env, pattern, options, encoding)?;
    Ok(regexp)
}

// Compiles `pattern` into `target`; a failure leaves `target` as it was.
fn compile_into(
    target: RegexpRef,
    env: crate::env::EnvRef,
    pattern: *mut c_void,
    options: c_int,
    explicit_encoding: *mut c_void,
) -> RubyResult<()> {
    if target.view().is_initialized() {
        return pattern_error(env, pattern, PatternError::AlreadyInitialized);
    }
    let compiled = compile_pattern(env, pattern, options, explicit_encoding)?;
    target.install(compiled).or_else(|_| pattern_error(env, pattern, PatternError::AlreadyInitialized))
}

// A compiled pattern, owned until it's installed in a Regexp.
fn compile_pattern(
    env: crate::env::EnvRef,
    pattern: *mut c_void,
    mut options: c_int,
    explicit_encoding: *mut c_void,
) -> RubyResult<RegexpState> {
    let outcome = (|| {
        let mut detail = 0;
        let mut pattern = snapshot_pattern(pattern, null_mut())?;
        let mut pattern_encoding = PatternEncoding { fixed: options & FIXED_ENCODING != 0, non_ascii_unicode: false };
        let prepared = crate::string_object::with_string_bytes(pattern, |input| prepare_buffer(input, &mut pattern_encoding))
            .or_else(|error| pattern_error(env, pattern, error))?;

        let no_encoding = options & NO_ENCODING != 0;
        let source_encoding = crate::string_object::string_encoding(pattern);
        if no_encoding {
            let binary = nat_rust_regexp_ascii_encoding(true);
            if !nat_rust_regexp_pattern_is_ascii(pattern) {
                if source_encoding != binary {
                    return pattern_error(env, pattern, PatternError::BinarySource);
                }
                pattern_encoding.fixed = true;
            }
            if pattern_encoding.non_ascii_unicode {
                return pattern_error(env, pattern, PatternError::BinaryUnicodeEscape);
            }
            let encoding = if pattern_encoding.fixed { binary } else { nat_rust_regexp_ascii_encoding(false) };
            if source_encoding != encoding {
                pattern = snapshot_pattern(pattern, encoding)?;
            }
        }
        if pattern_encoding.fixed {
            options |= FIXED_ENCODING;
        }
        let engine_options = options & !(FIXED_ENCODING | NO_ENCODING);
        let encoding = if !explicit_encoding.is_null() {
            explicit_encoding
        } else if !no_encoding && (pattern_encoding.fixed || !nat_rust_regexp_pattern_is_ascii(pattern)) {
            source_encoding
        } else {
            null_mut()
        };

        let status = unsafe {
            nat_rust_onig_compile_regexp(
                env,
                pattern,
                prepared.as_ptr_range().start,
                prepared.as_ptr_range().end,
                engine_options,
                encoding,
                &mut detail,
            )
        };
        let compiled = read_outcome(status, detail)? as *mut c_void;
        Ok(RegexpState::new(compiled, pattern, options))
    })();
    outcome
}

fn snapshot_pattern(pattern: *mut c_void, encoding: *mut c_void) -> RubyResult<*mut c_void> {
    Ok(nat_rust_regexp_snapshot(pattern, encoding)? as *mut c_void)
}

fn pattern_error<T>(env: crate::env::EnvRef, pattern: *mut c_void, error: PatternError) -> RubyResult<T> {
    nat_rust_regexp_pattern_error(env, pattern, error)?;
    // The native error adapter always raises.
    crate::abort()
}

/// # Safety
///
/// `state` holds an initialized RegexpState that nothing uses afterward.
unsafe fn nat_rust_drop_regexp(state: *mut RegexpState) {
    unsafe { state.drop_in_place() };
}

fn regexp_read_options(env: crate::env::EnvRef, view: RegexpView, casefold: bool) -> RubyResult<u64> {
    if !view.is_initialized() {
        pattern_error(env, null_mut(), PatternError::Uninitialized)
    } else if casefold {
        Ok(u64::from(view.options & IGNORE_CASE != 0))
    } else {
        Ok(view.options as u64)
    }
}

fn nat_rust_regexp_last_match(env: crate::env::EnvRef, caller: crate::env::EnvRef, key: Value, supplied: bool) -> RubyResult<Value> {
    let matched = crate::env::last_match(caller);
    let outcome = if supplied && !matched.is_nil() { lookup_capture(env, matched, key) } else { Ok(matched) };
    outcome
}

fn regexp_encoding(state: &RegexpView) -> *mut c_void {
    if state.compiled.is_null() {
        return nat_rust_regexp_ascii_encoding(true);
    }
    let encoding = crate::onigmo::nat_rust_onig_to_ruby_encoding(unsafe { onig_get_encoding(state.compiled) }.cast());
    if state.has_fixed_encoding() && encoding == nat_rust_regexp_ascii_encoding(false) {
        // Onigmo uses its single-byte ASCII engine for binary regexps.
        let binary = nat_rust_regexp_ascii_encoding(true);
        if crate::string_object::string_encoding(state.pattern.cast_mut()) == binary {
            return binary;
        }
    }
    encoding
}

pub(crate) fn compiled_regexp(value: Value) -> *mut c_void {
    RegexpRef::expect(value).view().compiled
}

/// Run a C extension's Onigmo operation against a regexp prepared for its
/// subject. The callback borrows the engine for the duration of the call.
pub(crate) fn with_c_extension_regexp(
    env: crate::env::EnvRef,
    regexp: Value,
    string: *mut c_void,
    run: impl FnOnce(*mut c_void),
) -> RubyResult<Value> {
    check_initialized(env, regexp)?;
    let owner = RegexpRef::expect(regexp);
    run(prepare_regexp(env, owner, &owner.view(), string)?);
    core::hint::black_box(owner);
    Ok(Value::NIL)
}

fn prepare_regexp(env: crate::env::EnvRef, owner: RegexpRef, state: &RegexpView, string: *mut c_void) -> RubyResult<*mut c_void> {
    use crate::errors::{raise, Part};
    use crate::string_object::{encoding_name, encoding_number, string_encoding};

    crate::string_object::nat_rust_check_string_encoding(env, string)?;

    let source = regexp_encoding(state);
    let target = string_encoding(string);
    if target == source {
        return Ok(state.compiled);
    }
    let ascii_only = crate::string_object::nat_rust_string_ascii_only(string);
    if ascii_only && source == nat_rust_regexp_ascii_encoding(false) {
        return Ok(state.compiled);
    }
    let ascii_compatible = crate::encoding::is_ascii_compatible;
    if !ascii_compatible(encoding_number(target))
        || (state.has_fixed_encoding() && (!ascii_compatible(encoding_number(source)) || !ascii_only))
    {
        return raise(
            env,
            c"Encoding::CompatibilityError",
            &[
                Part::Text(b"incompatible encoding regexp match ("),
                Part::CText(encoding_name(source)),
                Part::Text(b" regexp with "),
                Part::CText(encoding_name(target)),
                Part::Text(b" string)"),
            ],
        );
    }
    if state.has_fixed_encoding() {
        return Ok(state.compiled);
    }

    let encoding = encoding_number(target);
    let variants = unsafe { &(*owner.state()).variants };
    use core::sync::atomic::Ordering;
    let mut head = variants.load(Ordering::Acquire);
    let mut candidate: Option<RegexpState> = None;
    loop {
        let mut current = head;
        while !current.is_null() {
            // The owner stays live throughout the search. Published nodes
            // cannot be removed or mutated while the regexp is live.
            let variant = unsafe { &*current };
            if variant.encoding == encoding {
                return Ok(variant.compiled);
            }
            current = variant.next;
        }

        let mut engine = match candidate.take() {
            Some(engine) => engine,
            None => compile_pattern(env, state.pattern.cast_mut(), state.options, target)?,
        };
        let node = Box::new(RegexpVariant { encoding, compiled: engine.compiled(), next: head });
        let ptr = Box::into_raw(node);
        match variants.compare_exchange(head, ptr, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Ok(core::mem::replace(engine.compiled.get_mut(), null_mut())),
            Err(previous) => {
                // Another thread added a variant. Check for our encoding
                // again before retrying publication.
                drop(unsafe { Box::from_raw(ptr) });
                candidate = Some(engine);
                head = previous;
            }
        }
    }
}

fn regexp_source(env: crate::env::EnvRef, regexp: RegexpRef) -> RubyResult<Value> {
    let outcome = (|| {
        let state = regexp.view();
        if !state.is_initialized() {
            return pattern_error(env, null_mut(), PatternError::Uninitialized);
        }
        let pattern = state.pattern.cast_mut();
        let encoding = regexp_encoding(&state);
        let copy = crate::string_object::string_to_vec(pattern);
        let text = nat_rust_regexp_text(&copy, encoding);
        core::hint::black_box(regexp);
        text
    })();
    outcome
}

fn regexp_equal(left: RegexpRef, right: RegexpRef) -> bool {
    if left.value().to_bits() == right.value().to_bits() {
        return true;
    }
    let (left_state, right_state) = (left.view(), right.view());
    if left_state.pattern.is_null() || right_state.pattern.is_null() {
        return false;
    }
    // Encoding and all Ruby options except /n participate in equality.
    if (left_state.options ^ right_state.options) & !NO_ENCODING != 0 || regexp_encoding(&left_state) != regexp_encoding(&right_state) {
        return false;
    }
    let left_pattern = left_state.pattern.cast_mut();
    let right_pattern = right_state.pattern.cast_mut();
    crate::string_object::with_string_bytes(left_pattern, |left| {
        crate::string_object::with_string_bytes(right_pattern, |right| left == right)
    })
}

fn regexp_equal_checked(env: crate::env::EnvRef, left: RegexpRef, right: RegexpRef) -> RubyResult<bool> {
    if left.value().to_bits() == right.value().to_bits() {
        Ok(true)
    } else if !left.view().is_initialized() || !right.view().is_initialized() {
        pattern_error(env, null_mut(), PatternError::Uninitialized)
    } else {
        Ok(regexp_equal(left, right))
    }
}

fn regexp_hash(env: crate::env::EnvRef, regexp: RegexpRef) -> RubyResult<Value> {
    let outcome = (|| {
        let state = regexp.view();
        if !state.is_initialized() {
            return pattern_error(env, null_mut(), PatternError::Uninitialized);
        }
        let pattern = state.pattern.cast_mut();
        let digest = crate::string_object::with_string_bytes(pattern, |bytes| {
            let mut digest = 5381u32;
            for &byte in bytes {
                // Preserve the existing djb2 hash over native char values.
                digest = digest.wrapping_mul(33).wrapping_add(byte as c_char as u32);
            }
            digest
        });
        let options = state.options & !(FIXED_ENCODING | NO_ENCODING);
        Ok(Value::from_fixnum(i64::from(digest.wrapping_add(options as u32))))
    })();
    outcome
}

/// # Safety
///
/// The visitor may trace the pattern in the live state and write the outcome.
unsafe fn nat_rust_trace_regexp(state: *const RegexpState, visitor: *mut c_void) {
    unsafe { nat_rust_visit_cell(visitor, (*state).pattern) };
}

enum CaptureDestination {
    Names(Value),
    Groups(Value),
    Labels(Gc<ArrayObject>),
}

struct CaptureTable {
    env: crate::env::EnvRef,
    destination: CaptureDestination,
    encoding: *mut c_void,
    outcome: RubyResult<()>,
}

fn push_capture(array: Value, value: Value) -> RubyResult<()> {
    crate::array_object::collect_array_element(array, value);
    Ok(())
}

/// # Safety
///
/// Onigmo calls this from `onig_foreach_name` with `data` pointing to a live
/// CaptureTable, `name..end` a readable byte range, and `groups` pointing to
/// `count` group numbers.
unsafe extern "C" fn collect_capture_name(
    name: *const u8,
    end: *const u8,
    count: c_int,
    groups: *const c_int,
    _regexp: *mut c_void,
    data: *mut c_void,
) -> c_int {
    let table = unsafe { &mut *data.cast::<CaptureTable>() };
    table.outcome = (|| {
        let length = (end as usize).wrapping_sub(name as usize);
        let name = nat_rust_regexp_text(unsafe { crate::encoding::raw_slice(name, length) }, table.encoding)?;
        let groups = unsafe { &*core::ptr::slice_from_raw_parts(groups, count as usize) };
        match &table.destination {
            CaptureDestination::Groups(hash) => {
                let (_, indices) = Gc::<ArrayObject>::create(groups.len())?;
                for &group in groups {
                    push_capture(indices, Value::from_fixnum(i64::from(group)))?;
                }
                store_entry(table.env, *hash, name, indices)
            }
            CaptureDestination::Labels(labels) => {
                let context = Block::empty(table.env);
                for &group in groups {
                    labels.store(&context, group as usize, name)?;
                }
                Ok(())
            }
            CaptureDestination::Names(names) => push_capture(*names, name),
        }
    })();
    if table.outcome.is_ok() {
        0
    } else {
        1
    }
}

/// # Safety
///
/// `compiled` is the live compiled pattern of `owner`.
unsafe fn visit_capture_names(owner: *const c_void, compiled: *mut c_void, mut table: CaptureTable) -> RubyResult<()> {
    unsafe { onig_foreach_name(compiled, collect_capture_name, (&mut table as *mut CaptureTable).cast()) };
    // Onigmo lends pointers into the compiled object while callbacks allocate.
    core::hint::black_box(owner);
    table.outcome
}

pub(crate) fn capture_labels(env: crate::env::EnvRef, regexp: Value, count: usize) -> RubyResult<Value> {
    if regexp.is_nil() {
        return Ok(Value::NIL);
    }
    let owner = regexp.to_bits() as *const c_void;
    let state = RegexpRef::expect(regexp).view();
    if !state.is_initialized() || unsafe { onig_number_of_names(state.compiled) } == 0 {
        return Ok(Value::NIL);
    }
    let (labels, result) = Gc::<ArrayObject>::create(count)?;
    let table = CaptureTable { env, destination: CaptureDestination::Labels(labels), encoding: regexp_encoding(&state), outcome: Ok(()) };
    unsafe { visit_capture_names(owner, state.compiled, table) }?;
    Ok(result)
}

fn regexp_captures(env: crate::env::EnvRef, regexp: RegexpRef, grouped: bool) -> RubyResult<Value> {
    let owner = regexp.value().to_bits() as *const c_void;
    let state = regexp.view();
    let outcome = (|| {
        let compiled = state.compiled;
        if compiled.is_null() {
            return pattern_error(env, null_mut(), PatternError::Uninitialized);
        }
        let (result, destination, encoding) = if grouped {
            let hash = create_hash()?;
            (hash, CaptureDestination::Groups(hash), nat_rust_regexp_ascii_encoding(true))
        } else {
            let count = unsafe { onig_number_of_names(compiled) } as usize;
            let (_, names) = Gc::<ArrayObject>::create(count)?;
            (names, CaptureDestination::Names(names), regexp_encoding(&state))
        };
        let table = CaptureTable { env, destination, encoding, outcome: Ok(()) };
        unsafe { visit_capture_names(owner, compiled, table) }?;
        Ok(result)
    })();
    outcome
}

fn finish_text(output: &PatternOutput, encoding: *mut c_void) -> RubyResult<Value> {
    nat_rust_regexp_text(&output.0, encoding)
}

fn try_convert(env: crate::env::EnvRef, argument: Value) -> RubyResult<Value> {
    if crate::object::is_regexp(argument) {
        return Ok(argument);
    }
    let converted = regexp_conversion(env, argument)?;
    if converted.is_nil() || crate::object::is_regexp(converted) {
        return Ok(converted);
    }
    regexp_conversion_error(env, argument, converted)
}

fn nat_rust_regexp_try_convert(env: crate::env::EnvRef, argument: Value) -> RubyResult<Value> {
    try_convert(env, argument)
}

struct UnionEncoding {
    ascii_only: bool,
    fixed: *mut c_void,
    incompatible: *mut c_void,
}

fn union_encoding_error<T>(env: crate::env::EnvRef, left: *mut c_void, right: *mut c_void) -> RubyResult<T> {
    regexp_union_encoding_error(env, left, right)?;
    crate::abort()
}

impl UnionEncoding {
    fn record(&mut self, env: crate::env::EnvRef, encoding: *mut c_void, ascii_compatible: bool, fixed: bool) -> RubyResult<()> {
        let selected = if !ascii_compatible {
            &mut self.incompatible
        } else if fixed {
            &mut self.fixed
        } else {
            self.ascii_only = true;
            return Ok(());
        };
        if !selected.is_null() && *selected != encoding {
            return union_encoding_error(env, *selected, encoding);
        }
        *selected = encoding;
        Ok(())
    }

    fn resolve(&self, env: crate::env::EnvRef) -> RubyResult<(*mut c_void, c_int)> {
        if !self.incompatible.is_null() {
            if !self.fixed.is_null() || self.ascii_only {
                return union_encoding_error(env, self.incompatible, self.fixed);
            }
            Ok((self.incompatible, FIXED_ENCODING))
        } else if !self.fixed.is_null() {
            Ok((self.fixed, 0))
        } else {
            Ok((nat_rust_regexp_ascii_encoding(false), 0))
        }
    }
}

fn union_part(env: crate::env::EnvRef, argument: Value, regexp: Value) -> RubyResult<(Value, *mut c_void, bool)> {
    if regexp.is_nil() {
        let text = crate::regexp_object::regexp_quote(env, argument)?;
        let string = text.to_bits() as *mut c_void;
        return Ok((text, crate::string_object::string_encoding(string), !nat_rust_regexp_pattern_is_ascii(string)));
    }
    check_initialized(env, regexp)?;
    let state = RegexpRef::expect(regexp).view();
    let encoding = regexp_encoding(&state);
    let fixed = state.options & FIXED_ENCODING != 0;
    let rendered = nat_rust_render_regexp(env, state, encoding, false);
    core::hint::black_box(regexp);
    Ok((rendered?, encoding, fixed))
}

fn nat_rust_regexp_union(env: crate::env::EnvRef, args: crate::rust_method::MethodArgs, count: usize) -> RubyResult<Value> {
    let outcome = (|| {
        let array = if count == 1 {
            let argument = args.get(0);
            nat_rust_regexp_union_array(env, argument)?
        } else {
            Value::NIL
        };
        let items = Gc::<ArrayObject>::from_value(array);
        let count = items.as_ref().map_or(count, Gc::<ArrayObject>::len);
        let ascii = nat_rust_regexp_ascii_encoding(false);
        let initial = if count == 0 { b"(?!)".as_slice() } else { b"".as_slice() };
        let source = nat_rust_regexp_text(&initial, ascii)?;
        let mut encodings = UnionEncoding { ascii_only: false, fixed: null_mut(), incompatible: null_mut() };
        let mut index = 0;
        while index < count {
            let argument = match &items {
                Some(array) => array.get(index).unwrap_or(Value::NIL),
                None => args.get(index),
            };
            let regexp = try_convert(env, argument)?;
            if count == 1 && !regexp.is_nil() {
                return Ok(regexp);
            }
            let (part, encoding, fixed) = union_part(env, argument, regexp)?;
            let ascii_compatible = nat_rust_regexp_ascii_compatible(encoding);
            encodings.record(env, encoding, ascii_compatible, fixed)?;
            let separator = if index == 0 {
                null_mut()
            } else if ascii_compatible {
                ascii
            } else {
                encoding
            };
            nat_rust_regexp_union_append(source, part, separator)?;
            index = index.wrapping_add(1);
        }
        core::hint::black_box(array);
        let (encoding, options) = encodings.resolve(env)?;
        regexp_union_compile(env, source, encoding, options)
    })();
    outcome
}

fn append_encoded_ascii(output: &mut PatternOutput, bytes: &[u8], encoding: *mut c_void, capacity: usize) -> RubyResult<()> {
    use crate::encoding::{nat_rust_encoding_codepoint, CodepointOperation};
    let number = crate::string_object::encoding_number(encoding);
    let mut remaining = capacity;
    for &byte in bytes {
        let codepoint = nat_rust_encoding_codepoint(number, CodepointOperation::FromUnicode, i64::from(byte));
        let mut encoded = [0u8; 8];
        let size = crate::encoding::nat_rust_encoding_encode(number, codepoint, &mut encoded);
        if size > remaining {
            return crate::errors::raise_no_memory();
        }
        output.append(&encoded[..size]);
        remaining -= size;
    }
    Ok(())
}

fn quote_escape(byte: u8) -> Option<u8> {
    match byte {
        b'\\' | b'*' | b'?' | b'{' | b'}' | b'.' | b'+' | b'^' | b'$' | b'[' | b']' | b'(' | b')' | b'-' | b' ' | b'#' | b'|' => Some(byte),
        b'\n' => Some(b'n'),
        b'\r' => Some(b'r'),
        b'\x0c' => Some(b'f'),
        b'\t' => Some(b't'),
        b'\x0b' => Some(b'v'),
        _ => None,
    }
}

/// Regexp.escape: `argument` with regexp metacharacters escaped.
pub(crate) fn regexp_quote(env: crate::env::EnvRef, argument: Value) -> RubyResult<Value> {
    (|| {
        let string = nat_rust_regexp_match_input(env, argument)?.to_bits() as *mut c_void;
        let source = crate::string_object::string_to_vec(string);
        let length = source.len();
        let mut output = PatternOutput::with_capacity(length, 2, 1).or_else(|error| pattern_error(env, string, error))?;
        let encoding = crate::string_object::string_encoding(string);
        let ascii_bytes = nat_rust_regexp_quote_uses_ascii_bytes(encoding);
        let mut offset = 0;
        while offset < length {
            let start = offset;
            let first = source[start];
            let character = if ascii_bytes && first.is_ascii() {
                offset = offset.wrapping_add(1);
                c_int::from(first)
            } else {
                nat_rust_regexp_quote_character(string, &mut offset)
            };
            let width = offset.wrapping_sub(start);
            if let Some(escaped) = u8::try_from(character).ok().and_then(quote_escape) {
                let pair = [b'\\', escaped];
                if ascii_bytes {
                    output.append(&pair);
                } else {
                    append_encoded_ascii(&mut output, &pair, encoding, width.wrapping_mul(2))?;
                }
            } else {
                output.append(source.get(start..offset).unwrap_or(&[]));
            }
        }
        let encoding = if nat_rust_regexp_pattern_is_ascii(string) { nat_rust_regexp_ascii_encoding(false) } else { encoding };
        finish_text(&output, encoding)
    })()
}

fn option_prefix(bytes: &[u8], mut options: c_int) -> Option<(c_int, &[u8], bool)> {
    let [b'(', b'?', rest @ ..] = bytes else { return None };
    let mut remaining = rest;
    let mut enabled = true;
    let mut seen = false;
    while let [letter, rest @ ..] = remaining {
        remaining = rest;
        let flag = match letter {
            b'm' => MULTILINE,
            b'i' => IGNORE_CASE,
            b'x' => EXTENDED,
            b'-' if enabled => {
                enabled = false;
                continue;
            }
            b')' if seen => return Some((options, remaining, false)),
            b':' => return Some((options, remaining, true)),
            _ => return None,
        };
        seen = true;
        if enabled {
            options |= flag;
        } else {
            options &= !flag;
        }
    }
    None
}

fn normalized_options(mut pattern: &[u8], compiled: *mut c_void, mut options: c_int) -> (c_int, &[u8]) {
    while let Some((candidate, rest, scoped)) = option_prefix(pattern, options) {
        if scoped {
            if let [inner @ .., b')'] = rest {
                // A group cannot end before the last byte unless another
                // closing parenthesis occurs in the candidate body.
                if !inner.iter().any(|&byte| byte == b')') {
                    return (candidate, inner);
                }
                let mut encoding = PatternEncoding { fixed: false, non_ascii_unicode: false };
                if let Ok(prepared) = prepare_buffer(inner, &mut encoding) {
                    // Onigmo checks that the inner expression stands on its own,
                    // including escaped delimiters, classes, and comments.
                    let range = prepared.as_ptr_range();
                    if unsafe { nat_rust_regexp_valid_group(compiled, range.start, range.end, candidate & DISPLAYED_OPTIONS) } {
                        return (candidate, inner);
                    }
                }
            }
            break;
        }
        options = candidate;
        pattern = rest;
    }
    (options, pattern)
}

fn append_pattern(output: &mut PatternOutput, mut bytes: &[u8], escape_high_bytes: bool) {
    while let [byte, rest @ ..] = bytes {
        bytes = rest;
        match *byte {
            b'\\' => {
                output.push(b'\\');
                if let [escaped, rest @ ..] = bytes {
                    output.push(*escaped);
                    bytes = rest;
                }
            }
            b'/' => output.append(b"\\/"),
            byte if (byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c'))
                || byte == 0x7f
                || (escape_high_bytes && !byte.is_ascii()) =>
            {
                let digit = |value: u8| {
                    if value < 10 {
                        b'0'.wrapping_add(value)
                    } else {
                        b'A'.wrapping_add(value.wrapping_sub(10))
                    }
                };
                output.append(&[b'\\', b'x', digit(byte >> 4), digit(byte & 15)]);
            }
            byte => output.push(byte),
        }
    }
}

fn append_options(options: c_int, enabled: bool, mut push: impl FnMut(u8)) {
    for &(flag, letter) in &OPTION_LETTERS {
        if (options & flag != 0) == enabled {
            push(letter);
        }
    }
}

fn nat_rust_render_regexp(env: crate::env::EnvRef, state: RegexpView, encoding: *mut c_void, inspect: bool) -> RubyResult<Value> {
    let outcome = (|| {
        let (pattern, compiled, options) = (state.pattern, state.compiled, state.options);
        let pattern = pattern.cast_mut();
        let length = crate::string_object::string_length_at(pattern);
        let mut output = PatternOutput::with_capacity(length, 4, 32).or_else(|error| pattern_error(env, pattern, error))?;
        let copy = crate::string_object::string_to_vec(pattern);
        let bytes = &copy[..copy.len().min(length)];
        let ascii_compatible = nat_rust_regexp_ascii_compatible(encoding);
        if inspect {
            output.push(b'/');
            if ascii_compatible {
                let binary = nat_rust_regexp_ascii_encoding(true);
                append_pattern(&mut output, bytes, encoding == binary);
            } else {
                output.append(bytes);
            }
            output.push(b'/');
            append_options(options, true, |letter| output.push(letter));
            if options & NO_ENCODING != 0 {
                output.push(b'n');
            }
        } else {
            let (options, pattern) = if ascii_compatible { normalized_options(bytes, compiled, options) } else { (options, bytes) };
            // Two opening bytes, one byte per option, an optional dash,
            // and the closing colon.
            let mut prefix_bytes = [0; OPTION_LETTERS.len() + 4];
            let mut prefix_length = 0usize;
            let mut push = |byte| {
                if let Some(slot) = prefix_bytes.get_mut(prefix_length) {
                    *slot = byte;
                    prefix_length = prefix_length.wrapping_add(1);
                }
            };
            push(b'(');
            push(b'?');
            append_options(options, true, &mut push);
            if options & DISPLAYED_OPTIONS != DISPLAYED_OPTIONS {
                push(b'-');
                append_options(options, false, &mut push);
            }
            push(b':');
            let prefix = prefix_bytes.get(..prefix_length).unwrap_or_default();
            if ascii_compatible {
                output.append(prefix);
                append_pattern(&mut output, pattern, false);
                output.push(b')');
            } else {
                append_encoded_ascii(&mut output, prefix, encoding, 28)?;
                output.append(pattern);
                append_encoded_ascii(&mut output, b")", encoding, 4)?;
            }
        }
        let encoding = if inspect && !ascii_compatible { nat_rust_regexp_ascii_encoding(false) } else { encoding };
        finish_text(&output, encoding)
    })();
    outcome
}

// Keep the mismatch code in sync with onigmo.h.
const MISMATCH: isize = -1;

enum SearchDirection {
    Forward,
    Reverse,
    Anchored,
}

impl SearchDirection {
    fn from_reverse(reverse: bool) -> Self {
        if reverse {
            Self::Reverse
        } else {
            Self::Forward
        }
    }
}

fn search_region(
    env: crate::env::EnvRef,
    owner: RegexpRef,
    string: *mut c_void,
    offset: usize,
    region: *mut c_void,
    direction: SearchDirection,
) -> RubyResult<isize> {
    let state = owner.view();
    let pattern = state.pattern;
    if state.compiled.is_null() {
        return pattern_error(env, null_mut(), PatternError::Uninitialized);
    }
    let length = crate::string_object::string_length_at(string);
    if offset > length {
        return Ok(MISMATCH);
    }
    let compiled = prepare_regexp(env, owner, &state, string)?;
    // Keep the subject bytes stable. Onigmo retains pointers
    // into the input for the duration of the search.
    let mut inline = [0u8; 128];
    let mut heap;
    let (bytes, length) = if value_is_frozen(Value::from_bits(string as u64)) {
        // Frozen MatchData subjects can be searched repeatedly without copying.
        (crate::string_object::string_bytes_address(string), length)
    } else {
        let subject = if length < inline.len() {
            &mut inline[..]
        } else {
            heap = PatternOutput::with_capacity(length, 1, 1).or_else(|error| pattern_error(env, pattern.cast_mut(), error))?.0;
            heap.resize(length.wrapping_add(1), 0);
            &mut heap[..]
        };
        let length = crate::string_object::copy_subject(string, &mut subject[..length]);
        if offset > length {
            return Ok(MISMATCH);
        }
        (subject.as_ptr(), length)
    };
    let end = bytes.wrapping_add(length);
    let start = bytes.wrapping_add(offset);
    let result = unsafe {
        match direction {
            SearchDirection::Forward => onig_search(compiled, bytes, end, start, end, region, 0),
            SearchDirection::Reverse => onig_search(compiled, bytes, end, start, bytes, region, 0),
            SearchDirection::Anchored => onig_match(compiled, bytes, end, start, region, 0),
        }
    };
    core::hint::black_box(string);
    core::hint::black_box(owner);
    Ok(result)
}

pub(crate) fn is_empty_pattern(env: crate::env::EnvRef, regexp: Value) -> RubyResult<bool> {
    check_initialized(env, regexp)?;
    let state = RegexpRef::expect(regexp).view();
    Ok(crate::string_object::string_length_at(state.pattern.cast_mut()) == 0)
}

// The fixed prefix of OnigRegion. Builds with capture history have
// an additional field after the two capture arrays.
#[repr(C)]
struct RegionCaptures {
    allocated: c_int,
    count: c_int,
    starts: *const isize,
    ends: *const isize,
}

pub(crate) struct SearchRegion(*mut c_void);

impl SearchRegion {
    pub(crate) fn new(env: crate::env::EnvRef) -> RubyResult<Self> {
        let region = unsafe { onig_region_new() };
        if region.is_null() {
            return pattern_error(env, null_mut(), PatternError::OutOfMemory);
        }
        Ok(Self(region))
    }

    pub(crate) fn search(&mut self, env: crate::env::EnvRef, regexp: Value, string: *mut c_void, offset: usize) -> RubyResult<bool> {
        let result = search_region(env, RegexpRef::expect(regexp), string, offset, self.0, SearchDirection::Forward)?;
        if result < MISMATCH {
            nat_rust_regexp_search_error(env, result)?;
        }
        Ok(result != MISMATCH)
    }

    pub(crate) fn span(&self, index: usize) -> Option<(usize, usize)> {
        let captures = unsafe { &*self.0.cast::<RegionCaptures>() };
        if index >= captures.count as usize {
            return None;
        }
        let start = unsafe { *captures.starts.add(index) };
        if start < 0 {
            return None;
        }
        Some((start as usize, unsafe { *captures.ends.add(index) } as usize))
    }

    pub(crate) fn count(&self) -> usize {
        unsafe { (*self.0.cast::<RegionCaptures>()).count as usize }
    }
}

impl Drop for SearchRegion {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { onig_region_free(self.0, 1) };
        }
    }
}

fn search_match(
    env: crate::env::EnvRef,
    pattern: Value,
    string: *mut c_void,
    offset: usize,
    direction: SearchDirection,
    capture: bool,
    failed_search: &mut bool,
) -> RubyResult<Value> {
    let owner = pattern.to_bits() as *mut c_void;
    let mut region = if capture { SearchRegion::new(env)? } else { SearchRegion(null_mut()) };
    let search = search_region(env, RegexpRef::expect(pattern), string, offset, region.0, direction)?;
    if search == MISMATCH {
        return Ok(if capture { Value::NIL } else { Value::from_bool(false) });
    }
    if search < 0 {
        *failed_search = true;
        return nat_rust_regexp_search_error(env, search).map(Value::from_bits);
    }
    if !capture {
        return Ok(Value::from_bool(true));
    }
    let matched = nat_rust_regexp_match_result(owner, string, region.0)?;
    region.0 = null_mut(); // MatchData owns the region after successful construction.
    Ok(matched)
}

extern "C" {
    fn onig_free(compiled: *mut c_void);
    fn onig_get_encoding(compiled: *const c_void) -> *const c_void;
    fn onig_search(
        regexp: *mut c_void,
        bytes: *const u8,
        end: *const u8,
        start: *const u8,
        range: *const u8,
        region: *mut c_void,
        options: c_uint,
    ) -> isize;
    fn onig_match(regexp: *mut c_void, bytes: *const u8, end: *const u8, start: *const u8, region: *mut c_void, options: c_uint) -> isize;
    fn onig_region_new() -> *mut c_void;
    fn onig_region_free(region: *mut c_void, free_self: c_int);
    fn onig_number_of_names(compiled: *const c_void) -> c_int;
    fn onig_foreach_name(
        compiled: *mut c_void,
        visitor: unsafe extern "C" fn(*const u8, *const u8, c_int, *const c_int, *mut c_void, *mut c_void) -> c_int,
        data: *mut c_void,
    ) -> c_int;
}

#[repr(C)]
struct OnigErrorInfo {
    encoding: *const c_void,
    par: *mut u8,
    par_end: *mut u8,
}

const ONIG_MAX_ERROR_MESSAGE_LEN: usize = 90;

extern "C" {
    static OnigDefaultSyntax: *const c_void;
    fn onig_new(
        regexp: *mut *mut c_void,
        pattern: *const u8,
        pattern_end: *const u8,
        options: c_uint,
        encoding: *const c_void,
        syntax: *const c_void,
        error: *mut OnigErrorInfo,
    ) -> c_int;
    fn onig_error_code_to_str(message: *mut u8, code: isize, ...) -> c_int;
}

fn raise_message<T>(env: crate::env::EnvRef, class: &core::ffi::CStr, parts: &[crate::errors::Part]) -> RubyResult<T> {
    crate::errors::raise(env, class, parts)
}

fn string_pointer(value: Value) -> *mut c_void {
    value.to_bits() as *mut c_void
}

fn nat_rust_regexp_text(bytes: &[u8], encoding: *mut c_void) -> RubyResult<Value> {
    crate::string_object::string_from_slice(bytes, encoding)
}

// Keep these tags in sync with OptionError above.
fn nat_rust_regexp_option_error(env: crate::env::EnvRef, option: Value, error: OptionError) -> RubyResult<u64> {
    use crate::errors::Part;
    let outcome: RubyResult<u64> = match error {
        OptionError::Unknown => raise_message(env, c"ArgumentError", &[Part::Text(b"unknown regexp option: "), Part::Display(option)]),
        OptionError::NullByte => raise_message(env, c"ArgumentError", &[Part::Text(b"string contains null byte")]),
        OptionError::IntegerRange => {
            let negative = crate::send_with_arguments(env, option, c"negative?", &[]).map(|value| value.is_truthy());
            match negative {
                Ok(negative) => raise_message(
                    env,
                    c"RangeError",
                    &[
                        Part::Text(b"integer "),
                        Part::Display(option),
                        Part::Text(if negative { b" too small to convert to 'int'" } else { b" too big to convert to 'int'" }),
                    ],
                ),
                Err(error) => Err(error),
            }
        }
    };
    outcome
}

fn nat_rust_regexp_option_warning(env: crate::env::EnvRef, option: Value, ignored: bool) -> RubyResult<u64> {
    use crate::errors::Part;
    let outcome = (|| {
        if ignored {
            crate::errors::warn(env, &[Part::Text(b"flags ignored")])?;
        } else {
            crate::errors::verbose_warn(env, &[Part::Text(b"expected true or false as ignorecase: "), Part::Inspect(option)])?;
        }
        Ok(0)
    })();
    outcome
}

fn nat_rust_regexp_assert_mutable(env: crate::env::EnvRef, regexp: Value) -> RubyResult<u64> {
    crate::assert_not_frozen(env, regexp).map(|_| 0)
}

fn nat_rust_regexp_union_array(env: crate::env::EnvRef, argument: Value) -> RubyResult<Value> {
    crate::array_object::try_convert_array(env, argument)
}

// Appends `part` to a Regexp.union source, after a "|" in the separator's
// encoding when there is one.
fn nat_rust_regexp_union_append(output: Value, part: Value, separator: *mut c_void) -> RubyResult<u64> {
    use crate::encoding::{nat_rust_encoding_codepoint, nat_rust_encoding_property, CodepointOperation, EncodingProperty};
    let outcome = (|| {
        let output = string_pointer(output);
        if !separator.is_null() {
            let number = crate::string_object::encoding_number(separator);
            let mut bar = [b'|', 0, 0, 0];
            let mut length = 1;
            if !crate::encoding::is_ascii_compatible(number) && nat_rust_encoding_property(number, EncodingProperty::Dummy) == 0 {
                let codepoint = nat_rust_encoding_codepoint(number, CodepointOperation::FromUnicode, i64::from(b'|'));
                length = crate::encoding::nat_rust_encoding_encode(number, codepoint, &mut bar);
            }
            crate::string_object::append_slice(output, bar.get(..length).unwrap_or(&bar))?;
        }
        let part = string_pointer(part);
        crate::string_object::append_slice(output, &crate::string_object::string_to_vec(part))?;
        Ok(0)
    })();
    outcome
}

fn regexp_union_compile(env: crate::env::EnvRef, source: Value, encoding: *mut c_void, options: c_int) -> RubyResult<Value> {
    let string = string_pointer(source);
    crate::string_object::set_encoding(string, encoding);
    crate::object::nat_rust_freeze_value(source);
    new_regexp_with(env, string, options, null_mut())
}

// Keep these tags in sync with PatternError above.
fn nat_rust_regexp_pattern_error(env: crate::env::EnvRef, pattern: *mut c_void, error: PatternError) -> crate::RubyResult<u64> {
    use crate::errors::Part;
    let message: &[u8] = match error {
        PatternError::AlreadyInitialized => {
            return raise_message::<u64>(env, c"TypeError", &[Part::Text(b"already initialized regexp")]);
        }
        PatternError::Uninitialized => {
            return raise_message::<u64>(env, c"TypeError", &[Part::Text(b"uninitialized Regexp")]);
        }
        PatternError::OutOfMemory => {
            return crate::errors::raise_no_memory::<u64>();
        }
        PatternError::UnicodeList => b"invalid Unicode list",
        PatternError::UnicodeRange => b"invalid Unicode range",
        PatternError::UnicodeEscape => b"invalid Unicode escape",
        PatternError::HexEscape => b"invalid hex escape",
        PatternError::ShortEscape => b"too short escape sequence",
        PatternError::BinarySource => b"/.../n has a non escaped non ASCII character in non ASCII-8BIT script",
        PatternError::BinaryUnicodeEscape => b"incompatible character encoding",
    };
    let outcome: RubyResult<u64> = raise_message(
        env,
        c"RegexpError",
        &[Part::Text(message), Part::Text(b": /"), Part::Display(Value::from_bits(pattern as u64)), Part::Text(b"/")],
    );
    outcome
}

// The frozen pattern a Regexp keeps: the pattern itself when it's frozen
// and keeps its encoding, else a frozen copy.
fn nat_rust_regexp_snapshot(pattern: *mut c_void, encoding: *mut c_void) -> RubyResult<u64> {
    let outcome = (|| {
        let change_encoding = !encoding.is_null() && encoding != crate::string_object::string_encoding(pattern);
        if value_is_frozen(Value::from_bits(pattern as u64)) && !change_encoding {
            return Ok(pattern as u64);
        }
        let length = crate::string_object::string_length_at(pattern);
        let snapshot = crate::string_object::copy_string_span(pattern, 0, length)?;
        if change_encoding {
            crate::string_object::set_encoding(string_pointer(snapshot), encoding);
        }
        crate::object::nat_rust_freeze_value(snapshot);
        Ok(snapshot.to_bits())
    })();
    outcome
}

fn nat_rust_regexp_pattern_is_ascii(pattern: *mut c_void) -> bool {
    crate::string_object::nat_rust_string_ascii_only(pattern)
}

fn nat_rust_regexp_ascii_encoding(binary: bool) -> *mut c_void {
    if binary {
        crate::encoding::nat_rust_binary_encoding()
    } else {
        crate::encoding::nat_rust_ascii_encoding()
    }
}

/// # Safety
///
/// `env` is live, `pattern` is a live object, `start..end` is a readable byte
/// range, and `encoding` is null or a live Encoding.
unsafe fn nat_rust_onig_compile_regexp(
    env: crate::env::EnvRef,
    pattern: *mut c_void,
    start: *const u8,
    end: *const u8,
    options: c_int,
    encoding: *mut c_void,
    payload: &mut u64,
) -> Status {
    use crate::errors::Part;
    let onig = if encoding.is_null() { crate::onigmo::ascii() } else { crate::onigmo::nat_rust_onig_encoding(encoding) };
    let mut compiled = null_mut();
    let mut error = OnigErrorInfo { encoding: core::ptr::null(), par: null_mut(), par_end: null_mut() };
    let result = unsafe { onig_new(&mut compiled, start, end, options as c_uint, onig.cast(), OnigDefaultSyntax, &mut error) };
    if result == 0 {
        *payload = compiled as u64;
        return Status::Ok;
    }
    let mut message = [0u8; ONIG_MAX_ERROR_MESSAGE_LEN];
    let length = unsafe { onig_error_code_to_str(message.as_mut_ptr(), result as isize, &mut error as *mut OnigErrorInfo) };
    let outcome: RubyResult<u64> = raise_message(
        env,
        c"RegexpError",
        &[
            Part::Text(message.get(..length.max(0) as usize).unwrap_or(&message)),
            Part::Text(b": /"),
            Part::Display(Value::from_bits(pattern as u64)),
            Part::Text(b"/"),
        ],
    );
    write_outcome(outcome, payload)
}

pub(crate) fn nat_rust_regexp_ascii_compatible(encoding: *mut c_void) -> bool {
    crate::encoding::is_ascii_compatible(crate::string_object::encoding_number(encoding))
}

// Dummy encodings expose raw bytes without a character conversion.
pub(crate) fn nat_rust_regexp_quote_uses_ascii_bytes(encoding: *mut c_void) -> bool {
    let number = crate::string_object::encoding_number(encoding);
    crate::encoding::is_ascii_compatible(number)
        || crate::encoding::nat_rust_encoding_property(number, crate::encoding::EncodingProperty::Dummy) != 0
}

// The ASCII character at `offset`, moving past it; -1 for anything else.
pub(crate) fn nat_rust_regexp_quote_character(string: *mut c_void, offset: &mut usize) -> c_int {
    use crate::encoding::{nat_rust_encoding_codepoint, CodepointOperation};
    let encoding = crate::string_object::string_encoding(string);
    let number = crate::string_object::encoding_number(encoding);
    let start = *offset;
    let decoded = crate::string_object::with_string_bytes(string, |bytes| {
        let mut size = 0;
        let valid = crate::encoding::nat_rust_encoding_next_char(number, bytes, bytes.len(), offset, &mut size);
        if size == 0 {
            *offset = start.wrapping_add(1);
            return None;
        }
        if !valid {
            return None;
        }
        Some(crate::encoding::nat_rust_encoding_decode(number, bytes.get(start..).unwrap_or(&[]), size))
    });
    let Some(codepoint) = decoded else { return -1 };
    let ascii = if nat_rust_regexp_quote_uses_ascii_bytes(encoding) {
        codepoint
    } else {
        nat_rust_encoding_codepoint(number, CodepointOperation::ToUnicode, codepoint)
    };
    if (0..128).contains(&ascii) {
        ascii as c_int
    } else {
        -1
    }
}

/// Whether a group compiles on its own with these options.
///
/// # Safety
///
/// `regexp` is a live compiled Onigmo pattern, and `start..end` is a readable
/// byte range.
unsafe fn nat_rust_regexp_valid_group(regexp: *mut c_void, start: *const u8, end: *const u8, options: c_int) -> bool {
    let mut inner = null_mut();
    let mut error = OnigErrorInfo { encoding: core::ptr::null(), par: null_mut(), par_end: null_mut() };
    let status = unsafe { onig_new(&mut inner, start, end, options as c_uint, onig_get_encoding(regexp), OnigDefaultSyntax, &mut error) };
    if status != 0 {
        return false;
    }
    unsafe { onig_free(inner) };
    true
}

// Regexp#=== input: a Symbol's name, else String.try_convert.
fn nat_rust_regexp_case_input(env: crate::env::EnvRef, subject: Value) -> RubyResult<Value> {
    let outcome = if crate::object::type_of(subject) == crate::object::SYMBOL {
        crate::symbol_object::symbol_to_s(subject)
    } else {
        crate::string_object::try_convert_string(env, subject)
    };
    outcome
}

// $_ when it's a String, else nil.
fn nat_rust_regexp_last_line(env: crate::env::EnvRef) -> RubyResult<Value> {
    let outcome = crate::read_global(env, c"$_").map(|value| if crate::object::is_string(value) { value } else { Value::NIL });
    outcome
}

// Regexp#match input: a Symbol's name, else to_str.
fn nat_rust_regexp_match_input(env: crate::env::EnvRef, subject: Value) -> RubyResult<Value> {
    let outcome = if crate::object::type_of(subject) == crate::object::SYMBOL {
        crate::symbol_object::symbol_to_s(subject)
    } else {
        coerce_value(env, subject, ValueConversion::String)
    };
    outcome
}

// A MatchData over a frozen subject: the String itself when frozen, else a
// frozen copy of its class.
fn nat_rust_regexp_match_result(owner: *mut c_void, string: *mut c_void, region: *mut c_void) -> RubyResult<Value> {
    let outcome = (|| {
        let mut subject = string;
        if !value_is_frozen(Value::from_bits(string as u64)) {
            let klass = crate::object::real_class(Value::from_bits(string as u64));
            let encoding = crate::string_object::string_encoding(string);
            let copy = crate::string_object::allocate_string(klass, encoding)?;
            let pointer = string_pointer(copy);
            crate::string_object::set_slice(pointer, &crate::string_object::string_to_vec(string))?;
            crate::object::nat_rust_freeze_value(copy);
            subject = pointer;
        }
        crate::match_data_object::nat_rust_new_match_data(region, subject, owner)
    })();
    outcome
}

fn nat_rust_regexp_search_error(env: crate::env::EnvRef, error: isize) -> RubyResult<u64> {
    let mut message = [0u8; ONIG_MAX_ERROR_MESSAGE_LEN];
    let length = unsafe { onig_error_code_to_str(message.as_mut_ptr(), error) };
    let outcome: RubyResult<u64> =
        raise_message(env, c"RuntimeError", &[crate::errors::Part::Text(message.get(..length.max(0) as usize).unwrap_or(&message))]);
    outcome
}

// Keep these tags in sync with regexp_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
pub(crate) enum MatchOperation {
    Match,
    Predicate,
    CaseEqual,
    Index,
    LastLine,
}

fn check_initialized(env: crate::env::EnvRef, regexp: Value) -> RubyResult<()> {
    if !RegexpRef::expect(regexp).view().is_initialized() {
        return pattern_error(env, null_mut(), PatternError::Uninitialized);
    }
    Ok(())
}

pub(crate) fn match_at_byte_offset(
    env: crate::env::EnvRef,
    caller: crate::env::EnvRef,
    pattern: Value,
    string: *mut c_void,
    offset: usize,
    reverse: bool,
) -> RubyResult<Value> {
    match_and_publish(env, caller, pattern, string, offset, SearchDirection::from_reverse(reverse))
}

pub(crate) fn match_at_start(env: crate::env::EnvRef, caller: crate::env::EnvRef, pattern: Value, string: *mut c_void) -> RubyResult<bool> {
    let result = match_and_publish(env, caller, pattern, string, 0, SearchDirection::Anchored)?;
    Ok(!result.is_nil())
}

fn match_and_publish(
    env: crate::env::EnvRef,
    caller: crate::env::EnvRef,
    pattern: Value,
    string: *mut c_void,
    offset: usize,
    direction: SearchDirection,
) -> RubyResult<Value> {
    let mut failed_search = false;
    let result = search_match(env, pattern, string, offset, direction, true, &mut failed_search);
    if let Ok(matched) = result {
        crate::env::set_last_match(caller, matched);
    } else if failed_search {
        crate::env::set_last_match(caller, Value::NIL);
    }
    result
}

fn nat_rust_regexp_match(
    env: crate::env::EnvRef,
    caller: crate::env::EnvRef,
    pattern: Value,
    subject: Value,
    position: Value,
    supplied: bool,
    operation: MatchOperation,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let position = supplied.then_some(position);
    let outcome = regexp_match(env, caller, pattern, subject, position, operation, block);
    outcome
}

pub(crate) fn regexp_match(
    env: crate::env::EnvRef,
    caller: crate::env::EnvRef,
    pattern: Value,
    subject: Value,
    position: Option<Value>,
    operation: MatchOperation,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let check_first = matches!(operation, MatchOperation::Match | MatchOperation::Predicate);
    if check_first {
        check_initialized(env, pattern)?;
    }
    let index = match position {
        Some(position) => coerce_string_index(env, position)?,
        None => 0,
    };
    let converted = match operation {
        MatchOperation::CaseEqual => nat_rust_regexp_case_input(env, subject)?,
        MatchOperation::LastLine => nat_rust_regexp_last_line(env)?,
        _ if subject.is_nil() => Value::NIL,
        _ => nat_rust_regexp_match_input(env, subject)?,
    };
    if !check_first && !converted.is_nil() {
        check_initialized(env, pattern)?;
    }
    let string = if converted.is_nil() { null_mut() } else { converted.to_bits() as *mut c_void };
    let predicate = matches!(operation, MatchOperation::Predicate);
    let offset = if string.is_null() { None } else { regexp_start_byte(string, index, !predicate) };
    let Some(offset) = offset else {
        if predicate {
            return Ok(Value::from_bool(false));
        }
        crate::env::set_last_match(caller, Value::NIL);
        return Ok(if matches!(operation, MatchOperation::CaseEqual) { Value::from_bool(false) } else { Value::NIL });
    };
    if predicate {
        return search_match(env, pattern, string, offset, SearchDirection::Forward, false, &mut false);
    }

    let result = match_at_byte_offset(env, caller, pattern, string, offset, false)?;
    match operation {
        MatchOperation::CaseEqual => Ok(Value::from_bool(!result.is_nil())),
        MatchOperation::Index | MatchOperation::LastLine if !result.is_nil() => Ok(first_capture_begin(result.to_bits() as *const c_void)),
        _ if !result.is_nil() && !block.is_null() => block.run(&[result]),
        _ => Ok(result),
    }
}

fn match_with(
    env: crate::env::EnvRef,
    regexp: Value,
    args: &crate::rust_method::MethodArgs,
    operation: MatchOperation,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let subject = if args.len() > 0 { args.get(0) } else { Value::NIL };
    let supplied = args.len() > 1;
    let position = if supplied { args.get(1) } else { Value::NIL };
    // The caller's frame receives $~.
    let caller = crate::env::caller_or_self(env);
    nat_rust_regexp_match(env, caller, regexp, subject, position, supplied, operation, block)
}

fn render(env: crate::env::EnvRef, regexp: Value, inspect: bool) -> RubyResult<Value> {
    let state = RegexpRef::expect(regexp).view();
    nat_rust_render_regexp(env, state, regexp_encoding(&state), inspect)
}

fn is_initialized(regexp: Value) -> bool {
    RegexpRef::expect(regexp).view().is_initialized()
}

crate::rust_method::rust_method!(nat_rust_regexp_compile, |env, class, args, _, _| {
    let regexp = crate::send_with_arguments(env, class, c"allocate", &[])?;
    if args.len() > 1 {
        crate::send_with_arguments(env, regexp, c"initialize", &[args.get(0), args.get(1)])?;
    } else {
        crate::send_with_arguments(env, regexp, c"initialize", &[args.get(0)])?;
    }
    Ok(regexp)
});
crate::rust_method::rust_method!(nat_rust_regexp_escape, |env, _, args, _, _| { regexp_quote(env, args.get(0)) });
crate::rust_method::rust_method!(nat_rust_regexp_last_match_method, |env, _, args, _, _| {
    let supplied = args.len() > 0;
    let key = if supplied { args.get(0) } else { Value::NIL };
    let caller = crate::env::caller_or_self(env);
    nat_rust_regexp_last_match(env, caller, key, supplied)
});
crate::rust_method::rust_method!(nat_rust_regexp_try_convert_method, |env, _, args, _, _| {
    nat_rust_regexp_try_convert(env, args.get(0))
});
crate::rust_method::rust_method!(nat_rust_regexp_union_method, |env, _, args, _, _| { nat_rust_regexp_union(env, args, args.len()) });
crate::rust_method::rust_method!(nat_rust_regexp_case_equal, |env, regexp, args, _, _| {
    match_with(env, regexp, &args, MatchOperation::CaseEqual, crate::Block::empty(env)).map(|value| Value::from_bool(value.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_regexp_match_operator, |env, regexp, args, _, _| {
    match_with(env, regexp, &args, MatchOperation::Index, crate::Block::empty(env))
});
crate::rust_method::rust_method!(nat_rust_regexp_tilde, |env, regexp, args, _, _| {
    match_with(env, regexp, &args, MatchOperation::LastLine, crate::Block::empty(env))
});
crate::rust_method::rust_method!(nat_rust_regexp_match_method, |env, regexp, args, _, block| {
    match_with(env, regexp, &args, MatchOperation::Match, block)
});
crate::rust_method::rust_method!(nat_rust_regexp_match_p, |env, regexp, args, _, _| {
    match_with(env, regexp, &args, MatchOperation::Predicate, crate::Block::empty(env)).map(|value| Value::from_bool(value.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_regexp_casefold_p, |env, regexp, _, _, _| {
    Ok(Value::from_bool(regexp_read_options(env, RegexpRef::expect(regexp).view(), true)? != 0))
});
crate::rust_method::rust_method!(nat_rust_regexp_options_method, |env, regexp, _, _, _| {
    Ok(Value::from_fixnum(regexp_read_options(env, RegexpRef::expect(regexp).view(), false)? as i32 as i64))
});
crate::rust_method::rust_method!(nat_rust_regexp_encoding_method, |_, regexp, _, _, _| {
    Ok(Value::from_bits(regexp_encoding(&RegexpRef::expect(regexp).view()) as u64))
});
crate::rust_method::rust_method!(nat_rust_regexp_eql, |env, regexp, args, _, _| {
    let other = args.get(0);
    if !crate::object::is_regexp(other) {
        return Ok(Value::from_bool(false));
    }
    Ok(Value::from_bool(regexp_equal_checked(env, RegexpRef::expect(regexp), RegexpRef::expect(other))?))
});
crate::rust_method::rust_method!(nat_rust_regexp_fixed_encoding_p, |_, regexp, _, _, _| {
    Ok(Value::from_bool(RegexpRef::expect(regexp).view().has_fixed_encoding()))
});
crate::rust_method::rust_method!(nat_rust_regexp_hash_method, |env, regexp, _, _, _| { regexp_hash(env, RegexpRef::expect(regexp)) });
crate::rust_method::rust_method!(nat_rust_regexp_initialize_method, |env, regexp, args, _, _| {
    let option = if args.len() > 1 { args.get(1) } else { Value::NIL };
    regexp_initialize(env, regexp, args.get(0), option)
});
crate::rust_method::rust_method!(nat_rust_regexp_inspect, |env, regexp, _, _, _| {
    if !is_initialized(regexp) {
        return crate::kernel_module::default_inspect(env, regexp);
    }
    render(env, regexp, true)
});
crate::rust_method::rust_method!(nat_rust_regexp_named_captures, |env, regexp, _, _, _| {
    regexp_captures(env, RegexpRef::expect(regexp), true)
});
crate::rust_method::rust_method!(nat_rust_regexp_names, |env, regexp, _, _, _| { regexp_captures(env, RegexpRef::expect(regexp), false) });
crate::rust_method::rust_method!(nat_rust_regexp_source_method, |env, regexp, _, _, _| { regexp_source(env, RegexpRef::expect(regexp)) });
crate::rust_method::rust_method!(nat_rust_regexp_to_s, |env, regexp, _, _, _| {
    if !is_initialized(regexp) {
        return crate::integer_methods::integer_error(env, c"TypeError", c"uninitialized Regexp");
    }
    render(env, regexp, false)
});

fn regexp_conversion_error(env: crate::env::EnvRef, argument: Value, converted: Value) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = {
        let parts = [
            Part::Text(b"can't convert "),
            Part::ClassOf(argument),
            Part::Text(b" to Regexp ("),
            Part::ClassOf(argument),
            Part::Text(b"#to_regexp gives "),
            Part::ClassOf(converted),
            Part::Text(b")"),
        ];
        raise(env, c"TypeError", &parts)
    };
    outcome
}

fn regexp_union_encoding_error(env: crate::env::EnvRef, left: *mut c_void, right: *mut c_void) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = {
        let left = Value::from_bits(left as u64);
        if right.is_null() {
            raise(env, c"ArgumentError", &[Part::Text(b"ASCII incompatible encoding: "), Part::Display(left)])
        } else {
            let parts = [
                Part::Text(b"incompatible encodings: "),
                Part::Display(left),
                Part::Text(b" and "),
                Part::Display(Value::from_bits(right as u64)),
            ];
            raise(env, c"ArgumentError", &parts)
        }
    };
    outcome
}

fn regexp_conversion(env: crate::env::EnvRef, argument: Value) -> RubyResult<Value> {
    let outcome = match crate::responds_to(env, argument, c"to_regexp") {
        Ok(true) => crate::send_with_arguments(env, argument, c"to_regexp", &[]),
        Ok(false) => Ok(Value::NIL),
        Err(error) => Err(error),
    };
    outcome
}

#[repr(C)]
struct RegexpObject {
    base: crate::object::RObject,
    state: RegexpState,
}

unsafe impl crate::object::ObjectType for RegexpObject {
    const TYPE: core::ffi::c_int = crate::object::REGEXP;
}

const _: () = assert!(core::mem::offset_of!(RegexpObject, state) == 48);
const _: () = assert!(core::mem::size_of::<RegexpObject>() == 48 + core::mem::size_of::<RegexpState>());

fn allocate_regexp(klass: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, crate::object::REGEXP, core::mem::size_of::<RegexpObject>())?;
    let regexp = Value::from_bits(cell as u64);
    unsafe { nat_rust_init_regexp(RegexpRef::expect(regexp).state()) };
    Ok(regexp)
}

fn regexp_class() -> *mut c_void {
    crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Regexp)
}

/// Regexp.allocate, or the Regexp class when `klass` is null.
///
pub(crate) fn construct_regexp(klass: Value) -> RubyResult<Value> {
    let klass = if klass.to_bits() == 0 { regexp_class() } else { klass.to_bits() as *mut c_void };
    allocate_regexp(klass)
}

/// A Regexp compiled from `pattern`, a String.
fn new_regexp_with(env: crate::env::EnvRef, pattern: *mut c_void, options: c_int, encoding: *mut c_void) -> RubyResult<Value> {
    let regexp = allocate_regexp(regexp_class())?;
    compile_into(RegexpRef::expect(regexp), env, pattern, options, encoding)?;
    Ok(regexp)
}

/// A Regexp compiled from `pattern` without calling Regexp.new.
pub(crate) fn new_regexp(env: crate::env::EnvRef, pattern: *mut c_void) -> RubyResult<Value> {
    new_regexp_with(env, pattern, 0, core::ptr::null_mut())
}

/// Regexp.allocate followed by initialize(pattern).
pub(crate) fn compile_regexp(env: crate::env::EnvRef, pattern: Value) -> RubyResult<Value> {
    let regexp = allocate_regexp(regexp_class())?;
    crate::send_with_arguments(env, regexp, c"initialize", &[pattern])?;
    Ok(regexp)
}

/// Raises TypeError for an uninitialized Regexp, else returns its source.
pub(crate) fn initialized_pattern(env: crate::env::EnvRef, regexp: Value) -> RubyResult<*mut c_void> {
    if !is_initialized(regexp) {
        return crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(b"uninitialized Regexp")]);
    }
    Ok(RegexpRef::expect(regexp).view().pattern.cast_mut())
}

/// The compiled Onigmo pattern of a Regexp, or null for anything else.
pub(crate) fn regexp_engine(regexp: *mut c_void) -> *mut c_void {
    RegexpRef::from_value(Value::from_bits(regexp as u64)).map_or(core::ptr::null_mut(), |regexp| regexp.view().compiled)
}

pub(crate) fn regexps_equal(left: *mut c_void, right: *mut c_void) -> bool {
    regexp_equal(RegexpRef::expect(Value::from_bits(left as u64)), RegexpRef::expect(Value::from_bits(right as u64)))
}

pub(crate) fn regexp_digest(env: crate::env::EnvRef, regexp: *mut c_void) -> RubyResult<i64> {
    Ok(regexp_hash(env, RegexpRef::expect(Value::from_bits(regexp as u64)))?.as_fixnum().unwrap_or(0))
}

pub(crate) fn regexp_names(env: crate::env::EnvRef, regexp: *mut c_void) -> RubyResult<Value> {
    regexp_captures(env, RegexpRef::expect(Value::from_bits(regexp as u64)), false)
}

/// A copy of a Regexp, for dup and clone. Like Regexp.new(source), it's a
/// plain Regexp that doesn't share the source's state.
pub(crate) fn copy_regexp(env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let outcome = (|| {
        let regexp = allocate_regexp(regexp_class())?;
        copy_into(RegexpRef::expect(regexp), env, source)?;
        Ok(regexp)
    })();
    outcome
}

/// # Safety
///
/// `object` is a Regexp cell being freed; nothing uses it afterward.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { nat_rust_drop_regexp(RegexpRef::expect(Value::from_bits(object as u64)).state()) };
}

/// # Safety
///
/// `object` is a live Regexp cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    unsafe { nat_rust_trace_regexp(RegexpRef::expect(Value::from_bits(object as u64)).state(), visitor) }
}

pub(crate) fn regexp_value_encoding(regexp: Value) -> *mut c_void {
    regexp_encoding(&RegexpRef::expect(regexp).view())
}

// The encoding flags the compiler emits for Regexp literals.
const EUC_JP_LITERAL: c_int = 1;
const BINARY_LITERAL: c_int = 2;

/// A frozen Regexp literal. EUC-JP literals (`/.../e`) compile in EUC-JP;
/// binary ones (`/.../n`) keep their source bytes as ASCII-8BIT.
pub(crate) fn literal_regexp(env: crate::env::EnvRef, bytes: &[u8], options: c_int, encoding_flag: c_int) -> RubyResult<Value> {
    let source_encoding =
        if encoding_flag == BINARY_LITERAL { crate::encoding::nat_rust_binary_encoding() } else { crate::string_object::utf8_encoding() };
    let pattern = crate::string_object::string_from_slice(bytes, source_encoding)?;
    let encoding = if encoding_flag == EUC_JP_LITERAL { crate::encoding::encoding_named(b"EUC-JP") } else { core::ptr::null_mut() };
    frozen_regexp(env, pattern, options, encoding)
}

/// A frozen Regexp from an interpolated pattern. The flag (1 for EUC-JP, 2
/// for UTF-8) only chooses the encoding when the pattern is ASCII-only.
pub(crate) fn interpolated_regexp(env: crate::env::EnvRef, pattern: Value, options: c_int, encoding_flag: c_int) -> RubyResult<Value> {
    const UTF8_INTERPOLATION: c_int = 2;
    let mut encoding = core::ptr::null_mut();
    if crate::string_object::nat_rust_string_ascii_only(pattern.to_bits() as *mut c_void) {
        if encoding_flag == EUC_JP_LITERAL {
            encoding = crate::encoding::encoding_named(b"EUC-JP");
        } else if encoding_flag == UTF8_INTERPOLATION {
            encoding = crate::string_object::utf8_encoding();
        }
    }
    frozen_regexp(env, pattern, options, encoding)
}

fn frozen_regexp(env: crate::env::EnvRef, pattern: Value, options: c_int, encoding: *mut c_void) -> RubyResult<Value> {
    let regexp = new_regexp_with(env, pattern.to_bits() as *mut c_void, options, encoding)?;
    crate::object::nat_rust_freeze_value(regexp);
    Ok(regexp)
}
