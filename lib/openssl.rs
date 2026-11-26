#![no_std]

// OpenSSL bindings for lib/openssl.rb. The objects that wrap an OpenSSL
// handle (BN, Cipher, Digest, PKey, X509 certificates, names, and stores,
// SSL contexts and sockets) are native data objects; each function here
// takes such an object as its receiver or an argument. Calls that are
// macros in the OpenSSL headers go through `openssl_support.c`.

use core::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use natalie_runtime::ext::{
    binary_string, format_start, integer_argument, native_data, native_data_class, new_array, raise_message,
    send_with_arguments, set_native_data, string_argument, string_bytes, string_from_c_str, top_level_constant,
    utf8_string, CallArgs, RubyResult, Value,
};

type Handle = *mut c_void;

extern "C" {
    fn nat_ossl_error_reason() -> *const c_char;
    fn nat_ossl_clear_error();
    fn nat_ossl_version_text() -> *const c_char;
    fn nat_ossl_version_number() -> c_ulong;
    fn nat_ossl_free(pointer: *mut c_void);
    fn nat_ossl_cipher_block_size(ctx: Handle) -> c_int;
    fn nat_ossl_cipher_iv_length(ctx: Handle) -> c_int;
    fn nat_ossl_cipher_key_length(ctx: Handle) -> c_int;
    fn nat_ossl_cipher_names() -> Handle;
    fn nat_ossl_md_size(ctx: Handle) -> c_int;
    fn nat_ossl_md_block_size(ctx: Handle) -> c_int;
    fn nat_ossl_max_md_size() -> c_int;
    fn nat_ossl_bio_contents(bio: Handle, data: *mut *mut c_char) -> c_long;
    fn nat_ossl_ssl_ctx_new() -> Handle;
    fn nat_ossl_ssl_ctx_set_proto_version(ctx: Handle, max: c_int, version: c_int) -> c_int;
    fn nat_ossl_ssl_ctx_session_cache_mode(ctx: Handle) -> c_long;
    fn nat_ossl_ssl_ctx_set_session_cache_mode(ctx: Handle, mode: c_long);
    fn nat_ossl_ssl_op_all() -> u64;
    fn nat_ossl_ssl_verify_none() -> c_int;
    fn nat_ossl_ssl_set_hostname(ssl: Handle, hostname: *const c_char) -> c_int;
    fn nat_ossl_rsa_generate(bits: c_uint) -> Handle;
    fn nat_ossl_pkey_is_rsa(pkey: Handle) -> c_int;
    fn nat_ossl_pkey_is_private(pkey: Handle) -> c_int;
    fn nat_ossl_asn1_time_epoch(time: Handle, seconds: *mut i64) -> c_int;
    fn nat_ossl_scrypt(
        pass: *const u8, pass_length: usize, salt: *const u8, salt_length: usize, n: u64, r: u64, p: u64, out: *mut u8,
        out_length: *mut usize,
    ) -> *const c_char;

    fn CRYPTO_memcmp(a: *const c_void, b: *const c_void, length: usize) -> c_int;
    fn RAND_bytes(buffer: *mut u8, length: c_int) -> c_int;
    fn EVP_get_cipherbyname(name: *const c_char) -> Handle;
    fn EVP_CIPHER_CTX_new() -> Handle;
    fn EVP_CIPHER_CTX_free(ctx: Handle);
    fn EVP_EncryptInit_ex(ctx: Handle, cipher: Handle, engine: Handle, key: *const u8, iv: *const u8) -> c_int;
    fn EVP_CipherInit_ex(ctx: Handle, cipher: Handle, engine: Handle, key: *const u8, iv: *const u8, encrypt: c_int) -> c_int;
    fn EVP_CipherUpdate(ctx: Handle, out: *mut u8, out_length: *mut c_int, input: *const u8, length: c_int) -> c_int;
    fn EVP_CipherFinal_ex(ctx: Handle, out: *mut u8, out_length: *mut c_int) -> c_int;
    fn EVP_get_digestbyname(name: *const c_char) -> Handle;
    fn EVP_MD_CTX_new() -> Handle;
    fn EVP_MD_CTX_free(ctx: Handle);
    fn EVP_MD_CTX_reset(ctx: Handle) -> c_int;
    fn EVP_MD_CTX_copy_ex(out: Handle, input: Handle) -> c_int;
    fn EVP_DigestInit_ex(ctx: Handle, md: Handle, engine: Handle) -> c_int;
    fn EVP_DigestUpdate(ctx: Handle, data: *const c_void, length: usize) -> c_int;
    fn EVP_DigestFinal_ex(ctx: Handle, out: *mut u8, length: *mut c_uint) -> c_int;
    fn HMAC(md: Handle, key: *const c_void, key_length: c_int, data: *const u8, length: usize, out: *mut u8, out_length: *mut c_uint) -> *mut u8;
    fn PKCS5_PBKDF2_HMAC(
        pass: *const c_char, pass_length: c_int, salt: *const u8, salt_length: c_int, iterations: c_int, md: Handle,
        length: c_int, out: *mut u8,
    ) -> c_int;
    fn BN_secure_new() -> Handle;
    fn BN_clear_free(bn: Handle);
    fn BN_copy(to: Handle, from: Handle) -> Handle;
    fn BN_dec2bn(bn: *mut Handle, text: *const c_char) -> c_int;
    fn BN_bn2dec(bn: Handle) -> *mut c_char;
    fn BN_cmp(a: Handle, b: Handle) -> c_int;
    fn ASN1_INTEGER_new() -> Handle;
    fn ASN1_INTEGER_free(value: Handle);
    fn ASN1_INTEGER_to_BN(value: Handle, bn: Handle) -> Handle;
    fn BN_to_ASN1_INTEGER(bn: Handle, value: Handle) -> Handle;
    fn ASN1_UTCTIME_set(time: Handle, seconds: i64) -> Handle;
    fn ASN1_TIME_free(time: Handle);
    fn ASN1_STRING_get0_data(value: Handle) -> *const u8;
    fn ASN1_STRING_length(value: Handle) -> c_int;
    fn ASN1_STRING_type(value: Handle) -> c_int;
    fn OBJ_obj2nid(object: Handle) -> c_int;
    fn OBJ_nid2sn(nid: c_int) -> *const c_char;
    fn BIO_new(method: Handle) -> Handle;
    fn BIO_s_mem() -> Handle;
    fn BIO_new_mem_buf(data: *const c_void, length: c_int) -> Handle;
    fn BIO_free(bio: Handle) -> c_int;
    fn PEM_read_bio_PUBKEY(bio: Handle, pkey: *mut Handle, callback: Handle, user: Handle) -> Handle;
    fn PEM_write_bio_PUBKEY(bio: Handle, pkey: Handle) -> c_int;
    fn PEM_write_bio_PrivateKey(
        bio: Handle, pkey: Handle, cipher: Handle, key: *const u8, key_length: c_int, callback: Handle, user: Handle,
    ) -> c_int;
    fn EVP_PKEY_free(pkey: Handle);
    fn EVP_PKEY_dup(pkey: Handle) -> Handle;
    fn X509_new() -> Handle;
    fn X509_free(x509: Handle);
    fn X509_get_issuer_name(x509: Handle) -> Handle;
    fn X509_get_subject_name(x509: Handle) -> Handle;
    fn X509_set_issuer_name(x509: Handle, name: Handle) -> c_int;
    fn X509_set_subject_name(x509: Handle, name: Handle) -> c_int;
    fn X509_get0_notAfter(x509: Handle) -> Handle;
    fn X509_get0_notBefore(x509: Handle) -> Handle;
    fn X509_set1_notAfter(x509: Handle, time: Handle) -> c_int;
    fn X509_set1_notBefore(x509: Handle, time: Handle) -> c_int;
    fn X509_get_pubkey(x509: Handle) -> Handle;
    fn X509_set_pubkey(x509: Handle, pkey: Handle) -> c_int;
    fn X509_get0_serialNumber(x509: Handle) -> Handle;
    fn X509_set_serialNumber(x509: Handle, serial: Handle) -> c_int;
    fn X509_sign(x509: Handle, pkey: Handle, md: Handle) -> c_int;
    fn X509_get_version(x509: Handle) -> c_long;
    fn X509_set_version(x509: Handle, version: c_long) -> c_int;
    fn X509_NAME_new() -> Handle;
    fn X509_NAME_free(name: Handle);
    fn X509_NAME_dup(name: Handle) -> Handle;
    fn X509_NAME_add_entry_by_txt(
        name: Handle, field: *const c_char, kind: c_int, bytes: *const u8, length: c_int, loc: c_int, set: c_int,
    ) -> c_int;
    fn X509_NAME_entry_count(name: Handle) -> c_int;
    fn X509_NAME_get_entry(name: Handle, index: c_int) -> Handle;
    fn X509_NAME_ENTRY_get_object(entry: Handle) -> Handle;
    fn X509_NAME_ENTRY_get_data(entry: Handle) -> Handle;
    fn X509_NAME_oneline(name: Handle, buffer: *mut c_char, size: c_int) -> *mut c_char;
    fn X509_NAME_print_ex(bio: Handle, name: Handle, indent: c_int, flags: c_ulong) -> c_int;
    fn X509_NAME_cmp(a: Handle, b: Handle) -> c_int;
    fn X509_STORE_new() -> Handle;
    fn X509_STORE_free(store: Handle);
    fn X509_STORE_add_cert(store: Handle, x509: Handle) -> c_int;
    fn X509_STORE_set_default_paths(store: Handle) -> c_int;
    fn X509_STORE_CTX_new() -> Handle;
    fn X509_STORE_CTX_free(ctx: Handle);
    fn X509_STORE_CTX_init(ctx: Handle, store: Handle, x509: Handle, chain: Handle) -> c_int;
    fn X509_STORE_CTX_get_error(ctx: Handle) -> c_int;
    fn X509_verify_cert(ctx: Handle) -> c_int;
    fn X509_verify_cert_error_string(error: c_long) -> *const c_char;
    fn SSL_CTX_free(ctx: Handle);
    fn SSL_CTX_get_options(ctx: Handle) -> u64;
    fn SSL_CTX_set_options(ctx: Handle, options: u64) -> u64;
    fn SSL_CTX_clear_options(ctx: Handle, options: u64) -> u64;
    fn SSL_CTX_get_security_level(ctx: Handle) -> c_int;
    fn SSL_CTX_set_security_level(ctx: Handle, level: c_int);
    fn SSL_CTX_set_verify(ctx: Handle, mode: c_int, callback: Handle);
    fn SSL_CTX_set1_cert_store(ctx: Handle, store: Handle);
    fn SSL_new(ctx: Handle) -> Handle;
    fn SSL_free(ssl: Handle);
    fn SSL_shutdown(ssl: Handle) -> c_int;
    fn SSL_set1_host(ssl: Handle, hostname: *const c_char) -> c_int;
    fn SSL_set_fd(ssl: Handle, fd: c_int) -> c_int;
    fn SSL_connect(ssl: Handle) -> c_int;
    fn SSL_read(ssl: Handle, buffer: *mut c_void, length: c_int) -> c_int;
    fn SSL_write(ssl: Handle, buffer: *const c_void, length: c_int) -> c_int;
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
    fn strlen(text: *const c_char) -> usize;
}

unsafe extern "C" fn free_bn(handle: *mut c_void) {
    unsafe { BN_clear_free(handle) };
}
unsafe extern "C" fn free_cipher(handle: *mut c_void) {
    unsafe { EVP_CIPHER_CTX_free(handle) };
}
unsafe extern "C" fn free_digest(handle: *mut c_void) {
    unsafe { EVP_MD_CTX_free(handle) };
}
unsafe extern "C" fn free_pkey(handle: *mut c_void) {
    unsafe { EVP_PKEY_free(handle) };
}
unsafe extern "C" fn free_x509(handle: *mut c_void) {
    unsafe { X509_free(handle) };
}
unsafe extern "C" fn free_name(handle: *mut c_void) {
    unsafe { X509_NAME_free(handle) };
}
unsafe extern "C" fn free_store(handle: *mut c_void) {
    unsafe { X509_STORE_free(handle) };
}
unsafe extern "C" fn free_ssl_ctx(handle: *mut c_void) {
    unsafe { SSL_CTX_free(handle) };
}
unsafe extern "C" fn free_ssl(handle: *mut c_void) {
    unsafe { SSL_free(handle) };
}

fn error_class(env: *mut c_void, path: &core::ffi::CStr, ne: *mut c_void) -> RubyResult<Value> {
    let openssl = top_level_constant(env, c"OpenSSL", ne)?;
    let path = string_from_c_str(path.as_ptr(), ne)?;
    send_with_arguments(env, openssl, c"const_get", &[path], ne)
}

fn raise<T>(env: *mut c_void, path: &core::ffi::CStr, message: Value, ne: *mut c_void) -> RubyResult<T> {
    let class = error_class(env, path, ne)?;
    raise_message(env, class, message, ne)
}

fn raise_text<T>(env: *mut c_void, path: &core::ffi::CStr, message: &core::ffi::CStr, ne: *mut c_void) -> RubyResult<T> {
    let message = format_start(message, ne)?;
    raise(env, path, message, ne)
}

// Raises `path` (a constant under OpenSSL) with "func: reason", using the
// reason for OpenSSL's most recent error when it has one.
fn fail<T>(env: *mut c_void, path: &core::ffi::CStr, func: &core::ffi::CStr, ne: *mut c_void) -> RubyResult<T> {
    let mut message = format_start(func, ne)?;
    let reason = unsafe { nat_ossl_error_reason() };
    if !reason.is_null() {
        message = send_with_arguments(env, message, c"+", &[format_start(c": ", ne)?], ne)?;
        message = send_with_arguments(env, message, c"+", &[string_from_c_str(reason, ne)?], ne)?;
    }
    raise(env, path, message, ne)
}

const OPENSSL_ERROR: &core::ffi::CStr = c"OpenSSLError";
const CIPHER_ERROR: &core::ffi::CStr = c"Cipher::CipherError";
const ASN1_ERROR: &core::ffi::CStr = c"ASN1::ASN1Error";
const CERTIFICATE_ERROR: &core::ffi::CStr = c"X509::CertificateError";
const NAME_ERROR: &core::ffi::CStr = c"X509::NameError";
const STORE_ERROR: &core::ffi::CStr = c"X509::StoreError";
const SSL_ERROR: &core::ffi::CStr = c"SSL::SSLError";
const KDF_ERROR: &core::ffi::CStr = c"KDF::KDFError";

fn int(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<i64> {
    integer_argument(env, value, ne)
}

fn handle(env: *mut c_void, object: Value, ne: *mut c_void) -> RubyResult<Handle> {
    let pointer = native_data(object);
    if pointer.is_null() {
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"uninitialized OpenSSL object", ne);
    }
    Ok(pointer)
}

fn store_handle(env: *mut c_void, object: Value, pointer: Handle, cleanup: unsafe extern "C" fn(*mut c_void), ne: *mut c_void) -> RubyResult<Value> {
    let previous = native_data(object);
    if !set_native_data(object, pointer, Some(cleanup)) {
        unsafe { cleanup(pointer) };
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"not an OpenSSL object", ne);
    }
    if !previous.is_null() {
        unsafe { cleanup(previous) };
    }
    Ok(object)
}

// A NUL-terminated malloc'd copy of a String argument.
struct CText(*mut c_char);

impl CText {
    fn new(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Self> {
        let (bytes, length) = string_bytes(string_argument(env, value, ne)?);
        let copy = unsafe { malloc(length.wrapping_add(1)) }.cast::<u8>();
        if copy.is_null() {
            return natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory", ne);
        }
        unsafe {
            memcpy(copy.cast(), bytes.cast(), length);
            *copy.add(length) = 0;
        }
        Ok(CText(copy.cast()))
    }
}

impl Drop for CText {
    fn drop(&mut self) {
        unsafe { free(self.0.cast()) };
    }
}

struct Buffer(*mut u8);

impl Buffer {
    fn new(env: *mut c_void, size: usize, ne: *mut c_void) -> RubyResult<Self> {
        let pointer = unsafe { malloc(core::cmp::max(size, 1)) }.cast::<u8>();
        if pointer.is_null() {
            return natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory", ne);
        }
        Ok(Buffer(pointer))
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe { free(self.0.cast()) };
    }
}

struct Bio(Handle);

impl Drop for Bio {
    fn drop(&mut self) {
        unsafe { BIO_free(self.0) };
    }
}

fn memory_bio(env: *mut c_void, ne: *mut c_void) -> RubyResult<Bio> {
    let bio = unsafe { BIO_new(BIO_s_mem()) };
    if bio.is_null() {
        return fail(env, OPENSSL_ERROR, c"BIO_new_mem_buf", ne);
    }
    Ok(Bio(bio))
}

fn bio_string(env: *mut c_void, bio: &Bio, path: &core::ffi::CStr, allow_empty: bool, ne: *mut c_void) -> RubyResult<Value> {
    let mut data = core::ptr::null_mut();
    let size = unsafe { nat_ossl_bio_contents(bio.0, &mut data) };
    if size < 0 || (size == 0 && !allow_empty) {
        return fail(env, path, c"BIO_get_mem_data", ne);
    }
    utf8_string(data.cast(), size as usize, ne)
}

fn native_class(env: *mut c_void, klass: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    native_data_class(env, klass, ne)
}

fn version_text(_: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    string_from_c_str(unsafe { nat_ossl_version_text() }, ne)
}

fn version_number(_: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    natalie_runtime::ext::box_integer_magnitude(unsafe { nat_ossl_version_number() } as u64, false, ne)
}

fn fixed_length_secure_compare(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (a, a_length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let (b, b_length) = string_bytes(string_argument(env, args.get(1), ne)?);
    if a_length != b_length {
        return natalie_runtime::ext::integer_error(env, c"ArgumentError", c"inputs must be of equal length", ne);
    }
    Ok(Value::from_bool(unsafe { CRYPTO_memcmp(a.cast(), b.cast(), a_length) } == 0))
}

fn random_bytes(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let length = int(env, args.get(0), ne)? as c_int;
    if length < 0 {
        return natalie_runtime::ext::integer_error(env, c"ArgumentError", c"negative string size (or size too big)", ne);
    }
    let buffer = Buffer::new(env, length as usize, ne)?;
    if unsafe { RAND_bytes(buffer.0, length) } != 1 {
        return fail(env, OPENSSL_ERROR, c"RAND_bytes", ne);
    }
    binary_string(buffer.0, length as usize, ne)
}

// Cipher

fn cipher_initialize(env: *mut c_void, cipher_object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let name = CText::new(env, args.get(0), ne)?;
    let cipher = unsafe { EVP_get_cipherbyname(name.0) };
    if cipher.is_null() {
        let message = format_start(c"unsupported cipher algorithm: ", ne)?;
        let message = send_with_arguments(env, message, c"+", &[string_argument(env, args.get(0), ne)?], ne)?;
        let message = send_with_arguments(env, message, c"+", &[format_start(c": unsupported", ne)?], ne)?;
        return raise(env, CIPHER_ERROR, message, ne);
    }
    let ctx = unsafe { EVP_CIPHER_CTX_new() };
    if ctx.is_null() {
        return fail(env, CIPHER_ERROR, c"EVP_CIPHER_CTX", ne);
    }
    let null = core::ptr::null();
    if unsafe { EVP_EncryptInit_ex(ctx, cipher, core::ptr::null_mut(), null, null) } == 0 {
        unsafe { EVP_CIPHER_CTX_free(ctx) };
        return fail(env, CIPHER_ERROR, c"EVP_EncryptInit_ex", ne);
    }
    store_handle(env, cipher_object, ctx, free_cipher, ne)
}

fn cipher_block_size(env: *mut c_void, cipher: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_fixnum(unsafe { nat_ossl_cipher_block_size(handle(env, cipher, ne)?) } as i64))
}

fn cipher_mode(env: *mut c_void, cipher: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, cipher, ne)?;
    let encrypt = args.get(0).is_truthy() as c_int;
    let null = core::ptr::null();
    unsafe { EVP_CipherInit_ex(ctx, core::ptr::null_mut(), core::ptr::null_mut(), null, null, encrypt) };
    Ok(cipher)
}

fn cipher_final(env: *mut c_void, cipher: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, cipher, ne)?;
    let mut size = unsafe { nat_ossl_cipher_block_size(ctx) };
    let buffer = Buffer::new(env, size.max(0) as usize, ne)?;
    if unsafe { EVP_CipherFinal_ex(ctx, buffer.0, &mut size) } == 0 {
        return fail(env, CIPHER_ERROR, c"EVP_CipherFinal_ex", ne);
    }
    binary_string(buffer.0, size.max(0) as usize, ne)
}

// [value, key] sets the IV (or the key, when `key` is true) after checking
// its length.
fn cipher_set_secret(env: *mut c_void, cipher: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, cipher, ne)?;
    let value = string_argument(env, args.get(0), ne)?;
    let key = args.get(1).is_truthy();
    let (bytes, length) = string_bytes(value);
    let expected = unsafe { if key { nat_ossl_cipher_key_length(ctx) } else { nat_ossl_cipher_iv_length(ctx) } };
    if length != expected as usize {
        let message = format_start(if key { c"key must be " } else { c"iv must be " }, ne)?;
        let count = send_with_arguments(env, Value::from_fixnum(expected as i64), c"to_s", &[], ne)?;
        let message = send_with_arguments(env, message, c"+", &[count], ne)?;
        let message = send_with_arguments(env, message, c"+", &[format_start(c" bytes", ne)?], ne)?;
        let error = top_level_constant(env, c"ArgumentError", ne)?;
        return raise_message(env, error, message, ne);
    }
    let (key_bytes, iv_bytes) = if key { (bytes, core::ptr::null()) } else { (core::ptr::null(), bytes) };
    if unsafe { EVP_CipherInit_ex(ctx, core::ptr::null_mut(), core::ptr::null_mut(), key_bytes, iv_bytes, -1) } == 0 {
        return fail(env, CIPHER_ERROR, c"EVP_CipherInit_ex", ne);
    }
    Ok(value)
}

fn cipher_lengths(env: *mut c_void, cipher: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, cipher, ne)?;
    let (key, iv) = unsafe { (nat_ossl_cipher_key_length(ctx), nat_ossl_cipher_iv_length(ctx)) };
    new_array(&[Value::from_fixnum(key as i64), Value::from_fixnum(iv as i64)], ne)
}

fn cipher_update(env: *mut c_void, cipher: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, cipher, ne)?;
    let (data, length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let block_size = unsafe { nat_ossl_cipher_block_size(ctx) }.max(0) as usize;
    let capacity = length.wrapping_add(block_size);
    let buffer = Buffer::new(env, capacity, ne)?;
    let mut size = capacity as c_int;
    if unsafe { EVP_CipherUpdate(ctx, buffer.0, &mut size, data, length as c_int) } == 0 {
        return fail(env, CIPHER_ERROR, c"EVP_CipherUpdate", ne);
    }
    binary_string(buffer.0, size.max(0) as usize, ne)
}

fn cipher_names(env: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let bio = unsafe { nat_ossl_cipher_names() };
    if bio.is_null() {
        return fail(env, OPENSSL_ERROR, c"BIO_new", ne);
    }
    let bio = Bio(bio);
    let text = bio_string(env, &bio, OPENSSL_ERROR, true, ne)?;
    send_with_arguments(env, text, c"split", &[format_start(c"\n", ne)?], ne)
}

// Digest

fn digest_by_name(env: *mut c_void, name: Value, ne: *mut c_void) -> RubyResult<Handle> {
    let text = CText::new(env, name, ne)?;
    let md = unsafe { EVP_get_digestbyname(text.0) };
    if md.is_null() {
        let message = format_start(c"Unsupported digest algorithm (", ne)?;
        let message = send_with_arguments(env, message, c"+", &[string_argument(env, name, ne)?], ne)?;
        let message = send_with_arguments(env, message, c"+", &[format_start(c").: unknown object name", ne)?], ne)?;
        let error = top_level_constant(env, c"RuntimeError", ne)?;
        return raise_message(env, error, message, ne);
    }
    Ok(md)
}

// [name] => the name, converted to a String.
fn digest_initialize(env: *mut c_void, digest: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let name = string_argument(env, args.get(0), ne)?;
    let md = digest_by_name(env, name, ne)?;
    let ctx = unsafe { EVP_MD_CTX_new() };
    if ctx.is_null() || unsafe { EVP_DigestInit_ex(ctx, md, core::ptr::null_mut()) } == 0 {
        unsafe { EVP_MD_CTX_free(ctx) };
        return fail(env, OPENSSL_ERROR, c"EVP_DigestInit_ex", ne);
    }
    store_handle(env, digest, ctx, free_digest, ne)?;
    Ok(name)
}

fn digest_update(env: *mut c_void, digest: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, digest, ne)?;
    let (data, length) = string_bytes(string_argument(env, args.get(0), ne)?);
    if unsafe { EVP_DigestUpdate(ctx, data.cast(), length) } == 0 {
        return fail(env, OPENSSL_ERROR, c"EVP_DigestUpdate", ne);
    }
    Ok(digest)
}

fn digest_reset(env: *mut c_void, digest: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let md = digest_by_name(env, args.get(0), ne)?;
    let ctx = handle(env, digest, ne)?;
    if unsafe { EVP_MD_CTX_reset(ctx) } == 0 {
        return fail(env, OPENSSL_ERROR, c"EVP_MD_CTX_reset", ne);
    }
    if unsafe { EVP_DigestInit_ex(ctx, md, core::ptr::null_mut()) } == 0 {
        return fail(env, OPENSSL_ERROR, c"EVP_DigestInit_ex", ne);
    }
    Ok(digest)
}

// The digest of what has been added so far, leaving the context as it is.
fn digest_value(env: *mut c_void, digest: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, digest, ne)?;
    let buffer = Buffer::new(env, unsafe { nat_ossl_max_md_size() }.max(0) as usize, ne)?;
    let copy = unsafe { EVP_MD_CTX_new() };
    if copy.is_null() {
        return fail(env, OPENSSL_ERROR, c"EVP_MD_CTX_new", ne);
    }
    let mut length: c_uint = 0;
    let failed = if unsafe { EVP_MD_CTX_copy_ex(copy, ctx) } == 0 {
        Some(c"EVP_MD_CTX_copy_ex")
    } else if unsafe { EVP_DigestFinal_ex(copy, buffer.0, &mut length) } == 0 {
        Some(c"EVP_DigestFinal_ex")
    } else {
        None
    };
    unsafe { EVP_MD_CTX_free(copy) };
    if let Some(func) = failed {
        return fail(env, OPENSSL_ERROR, func, ne);
    }
    binary_string(buffer.0, length as usize, ne)
}

fn digest_lengths(env: *mut c_void, digest: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, digest, ne)?;
    let (size, block) = unsafe { (nat_ossl_md_size(ctx), nat_ossl_md_block_size(ctx)) };
    new_array(&[Value::from_fixnum(size as i64), Value::from_fixnum(block as i64)], ne)
}

fn hmac(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let md = digest_by_name(env, args.get(0), ne)?;
    let (key, key_length) = string_bytes(string_argument(env, args.get(1), ne)?);
    let (data, length) = string_bytes(string_argument(env, args.get(2), ne)?);
    let buffer = Buffer::new(env, unsafe { nat_ossl_max_md_size() }.max(0) as usize, ne)?;
    let mut size: c_uint = 0;
    if unsafe { HMAC(md, key.cast(), key_length as c_int, data, length, buffer.0, &mut size) }.is_null() {
        return fail(env, OPENSSL_ERROR, c"HMAC", ne);
    }
    binary_string(buffer.0, size as usize, ne)
}

// [pass, salt, iterations, length, digest name]
fn pbkdf2_hmac(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (pass, pass_length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let (salt, salt_length) = string_bytes(string_argument(env, args.get(1), ne)?);
    let iterations = int(env, args.get(2), ne)? as c_int;
    let length = int(env, args.get(3), ne)?.max(0) as usize;
    let md = digest_by_name(env, args.get(4), ne)?;
    let buffer = Buffer::new(env, length, ne)?;
    let ok = unsafe {
        PKCS5_PBKDF2_HMAC(pass.cast(), pass_length as c_int, salt, salt_length as c_int, iterations, md, length as c_int, buffer.0)
    };
    if ok == 0 {
        return fail(env, KDF_ERROR, c"PKCS5_PBKDF2_HMAC", ne);
    }
    binary_string(buffer.0, length, ne)
}

// [pass, salt, N, r, p, length]
fn scrypt(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (pass, pass_length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let (salt, salt_length) = string_bytes(string_argument(env, args.get(1), ne)?);
    let (n, r, p) = (int(env, args.get(2), ne)? as u64, int(env, args.get(3), ne)? as u64, int(env, args.get(4), ne)? as u64);
    let length = int(env, args.get(5), ne)?;
    if !(0..1 << 62).contains(&length) {
        return natalie_runtime::ext::integer_error(env, c"ArgumentError", c"negative string size (or size too big)", ne);
    }
    let mut length = length as usize;
    let buffer = Buffer::new(env, length, ne)?;
    let failed = unsafe { nat_ossl_scrypt(pass, pass_length, salt, salt_length, n, r, p, buffer.0, &mut length) };
    if !failed.is_null() {
        let mut message = string_from_c_str(failed, ne)?;
        let reason = unsafe { nat_ossl_error_reason() };
        if !reason.is_null() {
            message = send_with_arguments(env, message, c"+", &[format_start(c": ", ne)?], ne)?;
            message = send_with_arguments(env, message, c"+", &[string_from_c_str(reason, ne)?], ne)?;
        }
        return raise(env, KDF_ERROR, message, ne);
    }
    binary_string(buffer.0, length, ne)
}

// BN

fn new_bn(env: *mut c_void, ne: *mut c_void) -> RubyResult<Handle> {
    let bn = unsafe { BN_secure_new() };
    if bn.is_null() {
        return fail(env, OPENSSL_ERROR, c"BN_secure_new", ne);
    }
    Ok(bn)
}

// [decimal String or BN] sets the receiver's value.
fn bn_initialize(env: *mut c_void, bn_object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let mut bn = new_bn(env, ne)?;
    let source = native_data(args.get(0));
    if !source.is_null() {
        if unsafe { BN_copy(bn, source) }.is_null() {
            unsafe { BN_clear_free(bn) };
            return fail(env, OPENSSL_ERROR, c"BN_copy", ne);
        }
    } else {
        let text = CText::new(env, args.get(0), ne)?;
        if unsafe { BN_dec2bn(&mut bn, text.0) } == 0 {
            unsafe { BN_clear_free(bn) };
            return fail(env, OPENSSL_ERROR, c"BN_dec2bn", ne);
        }
    }
    store_handle(env, bn_object, bn, free_bn, ne)
}

fn bn_cmp(env: *mut c_void, bn: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (a, b) = (handle(env, bn, ne)?, handle(env, args.get(0), ne)?);
    Ok(Value::from_fixnum(unsafe { BN_cmp(a, b) } as i64))
}

fn bn_to_s(env: *mut c_void, bn: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let text = unsafe { BN_bn2dec(handle(env, bn, ne)?) };
    if text.is_null() {
        return fail(env, OPENSSL_ERROR, c"BN_bn2dec", ne);
    }
    let result = string_from_c_str(text, ne);
    unsafe { nat_ossl_free(text.cast()) };
    result
}

// PKey

fn rsa_from_pem(env: *mut c_void, pkey_object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (pem, length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let bio = unsafe { BIO_new_mem_buf(pem.cast(), length as c_int) };
    if bio.is_null() {
        return fail(env, OPENSSL_ERROR, c"BIO_new_mem_buf", ne);
    }
    let bio = Bio(bio);
    let mut pkey = core::ptr::null_mut();
    if unsafe { PEM_read_bio_PUBKEY(bio.0, &mut pkey, core::ptr::null_mut(), core::ptr::null_mut()) }.is_null() {
        return fail(env, OPENSSL_ERROR, c"PEM_read_bio_PUBKEY", ne);
    }
    store_handle(env, pkey_object, pkey, free_pkey, ne)
}

fn rsa_generate(env: *mut c_void, pkey_object: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let bits = int(env, args.get(0), ne)? as c_uint;
    let pkey = unsafe { nat_ossl_rsa_generate(bits) };
    if pkey.is_null() {
        return fail(env, OPENSSL_ERROR, c"EVP_PKEY_new", ne);
    }
    store_handle(env, pkey_object, pkey, free_pkey, ne)
}

fn pkey_private(env: *mut c_void, pkey: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_bool(unsafe { nat_ossl_pkey_is_private(handle(env, pkey, ne)?) } != 0))
}

// [private] => the key as PEM: the private key when `private` is true,
// otherwise the public key.
fn pkey_pem(env: *mut c_void, pkey: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let key = handle(env, pkey, ne)?;
    let bio = memory_bio(env, ne)?;
    let null = core::ptr::null_mut();
    unsafe {
        if args.get(0).is_truthy() {
            PEM_write_bio_PrivateKey(bio.0, key, null, core::ptr::null(), 0, null, null);
        } else {
            PEM_write_bio_PUBKEY(bio.0, key);
        }
    }
    bio_string(env, &bio, OPENSSL_ERROR, false, ne)
}

// X509::Certificate

fn certificate_initialize(env: *mut c_void, certificate: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = unsafe { X509_new() };
    if x509.is_null() {
        return fail(env, OPENSSL_ERROR, c"X509_new", ne);
    }
    store_handle(env, certificate, x509, free_x509, ne)
}

// [name object, subject] stores a copy of the certificate's subject (or
// issuer) in a newly allocated X509::Name.
fn certificate_name(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = handle(env, certificate, ne)?;
    let subject = args.get(1).is_truthy();
    let name = unsafe { if subject { X509_get_subject_name(x509) } else { X509_get_issuer_name(x509) } };
    if name.is_null() {
        return fail(env, OPENSSL_ERROR, if subject { c"X509_get_subject_name" } else { c"X509_get_issuer_name" }, ne);
    }
    let copy = unsafe { X509_NAME_dup(name) };
    if copy.is_null() {
        return fail(env, OPENSSL_ERROR, c"X509_NAME_dup", ne);
    }
    store_handle(env, args.get(0), copy, free_name, ne)
}

fn certificate_set_name(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = handle(env, certificate, ne)?;
    let name = handle(env, args.get(0), ne)?;
    let subject = args.get(1).is_truthy();
    let ok = unsafe { if subject { X509_set_subject_name(x509, name) } else { X509_set_issuer_name(x509, name) } };
    if ok == 0 {
        return fail(env, OPENSSL_ERROR, if subject { c"X509_set_subject_name" } else { c"X509_set_issuer_name" }, ne);
    }
    Ok(args.get(0))
}

// [after] => seconds since the epoch for notAfter (or notBefore).
fn certificate_time(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = handle(env, certificate, ne)?;
    let after = args.get(0).is_truthy();
    let time = unsafe { if after { X509_get0_notAfter(x509) } else { X509_get0_notBefore(x509) } };
    if time.is_null() {
        return fail(env, OPENSSL_ERROR, if after { c"X509_get0_notAfter" } else { c"X509_get0_notBefore" }, ne);
    }
    let mut seconds = 0;
    if unsafe { nat_ossl_asn1_time_epoch(time, &mut seconds) } == 0 {
        return fail(env, ASN1_ERROR, c"ASN1_TIME_to_tm", ne);
    }
    Ok(Value::from_fixnum(seconds))
}

fn certificate_set_time(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = handle(env, certificate, ne)?;
    let seconds = int(env, args.get(0), ne)?;
    let after = args.get(1).is_truthy();
    let time = unsafe { ASN1_UTCTIME_set(core::ptr::null_mut(), seconds) };
    if time.is_null() {
        return fail(env, OPENSSL_ERROR, c"ASN1_TIME_set", ne);
    }
    let ok = unsafe { if after { X509_set1_notAfter(x509, time) } else { X509_set1_notBefore(x509, time) } };
    unsafe { ASN1_TIME_free(time) };
    if ok == 0 {
        return fail(env, OPENSSL_ERROR, if after { c"X509_set1_notAfter" } else { c"X509_set1_notBefore" }, ne);
    }
    Ok(Value::NIL)
}

// [pkey object] stores the certificate's public key in a newly allocated
// PKey::RSA.
fn certificate_public_key(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = handle(env, certificate, ne)?;
    let pkey = unsafe { X509_get_pubkey(x509) };
    if pkey.is_null() {
        return fail(env, CERTIFICATE_ERROR, c"X509_get_pubkey", ne);
    }
    let is_rsa = unsafe { nat_ossl_pkey_is_rsa(pkey) } != 0;
    let copy = if is_rsa { unsafe { EVP_PKEY_dup(pkey) } } else { core::ptr::null_mut() };
    unsafe { EVP_PKEY_free(pkey) };
    if !is_rsa {
        return natalie_runtime::ext::integer_error(env, c"NotImplementedError", c"No support for used key type", ne);
    }
    if copy.is_null() {
        return fail(env, OPENSSL_ERROR, c"X509_PKEY_dup", ne);
    }
    store_handle(env, args.get(0), copy, free_pkey, ne)
}

fn certificate_set_public_key(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = handle(env, certificate, ne)?;
    if unsafe { X509_set_pubkey(x509, handle(env, args.get(0), ne)?) } == 0 {
        return fail(env, OPENSSL_ERROR, c"X509_set_pubkey", ne);
    }
    Ok(args.get(0))
}

// [bn object] stores the serial number in a newly allocated BN.
fn certificate_serial(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = handle(env, certificate, ne)?;
    let bn = new_bn(env, ne)?;
    if unsafe { ASN1_INTEGER_to_BN(X509_get0_serialNumber(x509), bn) }.is_null() {
        unsafe { BN_clear_free(bn) };
        return fail(env, OPENSSL_ERROR, c"ASN1_INTEGER_to_BN", ne);
    }
    store_handle(env, args.get(0), bn, free_bn, ne)
}

fn certificate_set_serial(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = handle(env, certificate, ne)?;
    let bn = handle(env, args.get(0), ne)?;
    let serial = unsafe { ASN1_INTEGER_new() };
    if serial.is_null() {
        return fail(env, OPENSSL_ERROR, c"ASN1_INTEGER_new", ne);
    }
    let result = if unsafe { BN_to_ASN1_INTEGER(bn, serial) }.is_null() {
        fail(env, OPENSSL_ERROR, c"BN_to_ASN1_INTEGER", ne)
    } else if unsafe { X509_set_serialNumber(x509, serial) } == 0 {
        fail(env, OPENSSL_ERROR, c"X509_set_serialNumber", ne)
    } else {
        Ok(args.get(0))
    };
    unsafe { ASN1_INTEGER_free(serial) };
    result
}

// [pkey, digest name]
fn certificate_sign(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let x509 = handle(env, certificate, ne)?;
    let pkey = handle(env, args.get(0), ne)?;
    let md = digest_by_name(env, args.get(1), ne)?;
    if unsafe { X509_sign(x509, pkey, md) } == 0 {
        unsafe { nat_ossl_clear_error() };
        return raise_text(env, CERTIFICATE_ERROR, c"X509_sign: internal error", ne);
    }
    Ok(certificate)
}

fn certificate_version(env: *mut c_void, certificate: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_fixnum(unsafe { X509_get_version(handle(env, certificate, ne)?) } as i64))
}

fn certificate_set_version(env: *mut c_void, certificate: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let version = int(env, args.get(0), ne)?;
    if version < 0 {
        return raise_text(env, CERTIFICATE_ERROR, c"version must be >= 0!", ne);
    }
    if unsafe { X509_set_version(handle(env, certificate, ne)?, version as c_long) } == 0 {
        return fail(env, OPENSSL_ERROR, c"X509_set_version", ne);
    }
    Ok(args.get(0))
}

// X509::Name

fn name_initialize(env: *mut c_void, name: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let handle = unsafe { X509_NAME_new() };
    if handle.is_null() {
        return fail(env, NAME_ERROR, c"X509_NAME_new", ne);
    }
    store_handle(env, name, handle, free_name, ne)
}

// [oid, value, type, loc, set]
fn name_add_entry(env: *mut c_void, name: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let handle = handle(env, name, ne)?;
    let oid = CText::new(env, args.get(0), ne)?;
    let (value, length) = string_bytes(string_argument(env, args.get(1), ne)?);
    let kind = int(env, args.get(2), ne)? as c_int;
    let loc = int(env, args.get(3), ne)? as c_int;
    let set = int(env, args.get(4), ne)? as c_int;
    if unsafe { X509_NAME_add_entry_by_txt(handle, oid.0, kind, value, length as c_int, loc, set) } == 0 {
        return fail(env, NAME_ERROR, c"X509_NAME_add_entry_by_txt", ne);
    }
    Ok(name)
}

fn name_to_a(env: *mut c_void, name: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let handle = handle(env, name, ne)?;
    let count = unsafe { X509_NAME_entry_count(handle) };
    let result = new_array(&[], ne)?;
    let mut index = 0;
    while index < count {
        let entry = unsafe { X509_NAME_get_entry(handle, index) };
        let object = unsafe { X509_NAME_ENTRY_get_object(entry) };
        if object.is_null() {
            return fail(env, NAME_ERROR, c"X509_NAME_ENTRY_get_object", ne);
        }
        let nid = unsafe { OBJ_obj2nid(object) };
        if nid == 0 {
            return fail(env, NAME_ERROR, c"OBJ_obj2nid", ne);
        }
        let short_name = unsafe { OBJ_nid2sn(nid) };
        if short_name.is_null() {
            return fail(env, NAME_ERROR, c"OBJ_nid2sn", ne);
        }
        let data = unsafe { X509_NAME_ENTRY_get_data(entry) };
        if data.is_null() {
            return fail(env, NAME_ERROR, c"X509_NAME_ENTRY_get_data", ne);
        }
        let bytes = unsafe { ASN1_STRING_get0_data(data) };
        let length = unsafe { ASN1_STRING_length(data) }.max(0) as usize;
        let item = new_array(
            &[
                string_from_c_str(short_name, ne)?,
                utf8_string(bytes, length, ne)?,
                Value::from_fixnum(unsafe { ASN1_STRING_type(data) } as i64),
            ],
            ne,
        )?;
        send_with_arguments(env, result, c"<<", &[item], ne)?;
        index = index.wrapping_add(1);
    }
    Ok(result)
}

fn name_to_s(env: *mut c_void, name: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let handle = handle(env, name, ne)?;
    if args.get(0).is_nil() {
        let text = unsafe { X509_NAME_oneline(handle, core::ptr::null_mut(), 0) };
        if text.is_null() {
            return fail(env, NAME_ERROR, c"X509_NAME_oneline", ne);
        }
        let result = utf8_string(text.cast(), unsafe { strlen(text) }, ne);
        unsafe { nat_ossl_free(text.cast()) };
        return result;
    }
    let flags = int(env, args.get(0), ne)? as c_ulong;
    let bio = memory_bio(env, ne)?;
    if unsafe { X509_NAME_print_ex(bio.0, handle, 0, flags) } == 0 {
        return fail(env, NAME_ERROR, c"X509_NAME_print_ex", ne);
    }
    bio_string(env, &bio, NAME_ERROR, true, ne)
}

fn name_cmp(env: *mut c_void, name: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (a, b) = (handle(env, name, ne)?, handle(env, args.get(0), ne)?);
    Ok(Value::from_fixnum(unsafe { X509_NAME_cmp(a, b) } as i64))
}

// X509::Store

fn store_initialize(env: *mut c_void, store: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let handle = unsafe { X509_STORE_new() };
    if handle.is_null() {
        return fail(env, STORE_ERROR, c"X509_STORE_new", ne);
    }
    store_handle(env, store, handle, free_store, ne)
}

fn store_add_cert(env: *mut c_void, store: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (handle, x509) = (handle(env, store, ne)?, handle(env, args.get(0), ne)?);
    if unsafe { X509_STORE_add_cert(handle, x509) } == 0 {
        return fail(env, STORE_ERROR, c"X509_STORE_add_cert", ne);
    }
    Ok(store)
}

fn store_set_default_paths(env: *mut c_void, store: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    if unsafe { X509_STORE_set_default_paths(handle(env, store, ne)?) } == 0 {
        return fail(env, STORE_ERROR, c"X509_STORE_set_default_paths", ne);
    }
    Ok(Value::NIL)
}

// [certificate] => [verified, error code, error string]
fn store_verify(env: *mut c_void, store: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (handle, x509) = (handle(env, store, ne)?, handle(env, args.get(0), ne)?);
    let ctx = unsafe { X509_STORE_CTX_new() };
    if ctx.is_null() {
        return fail(env, STORE_ERROR, c"X509_STORE_CTX_new", ne);
    }
    unsafe { X509_STORE_CTX_init(ctx, handle, x509, core::ptr::null_mut()) };
    let verified = unsafe { X509_verify_cert(ctx) } != 0;
    let error = unsafe { X509_STORE_CTX_get_error(ctx) };
    unsafe { X509_STORE_CTX_free(ctx) };
    let text = unsafe { X509_verify_cert_error_string(error as c_long) };
    let text = binary_string(text.cast(), unsafe { strlen(text) }, ne)?;
    new_array(&[Value::from_bool(verified), Value::from_fixnum(error as i64), text], ne)
}

// SSL::SSLContext

// [context] gives an SSLContext its SSL_CTX, unless it already has one.
fn context_initialize(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let context = args.get(0);
    if !native_data(context).is_null() {
        return Ok(context);
    }
    let ctx = unsafe { nat_ossl_ssl_ctx_new() };
    if ctx.is_null() {
        return fail(env, SSL_ERROR, c"SSL_CTX_new", ne);
    }
    store_handle(env, context, ctx, free_ssl_ctx, ne)
}

// [version, max]
fn context_set_version(env: *mut c_void, context: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, context, ne)?;
    let version = int(env, args.get(0), ne)? as c_int;
    let max = args.get(1).is_truthy();
    if unsafe { nat_ossl_ssl_ctx_set_proto_version(ctx, max as c_int, version) } == 0 {
        let func = if max { c"SSL_CTX_set_max_proto_version" } else { c"SSL_CTX_set_min_proto_version" };
        return fail(env, SSL_ERROR, func, ne);
    }
    Ok(Value::NIL)
}

fn context_options(env: *mut c_void, context: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let options = unsafe { SSL_CTX_get_options(handle(env, context, ne)?) };
    natalie_runtime::ext::box_integer_magnitude(options, false, ne)
}

// [high, low] sets the options from two 32-bit halves, or SSL_OP_ALL when
// high is nil.
fn context_set_options(env: *mut c_void, context: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, context, ne)?;
    let options = if args.get(0).is_nil() {
        unsafe { nat_ossl_ssl_op_all() }
    } else {
        ((int(env, args.get(0), ne)? as u64) << 32) | (int(env, args.get(1), ne)? as u64 & 0xffff_ffff)
    };
    let result = unsafe { SSL_CTX_set_options(ctx, options) };
    if result != options {
        unsafe { SSL_CTX_clear_options(ctx, result & !options) };
    }
    Ok(Value::NIL)
}

fn context_security_level(env: *mut c_void, context: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_fixnum(unsafe { SSL_CTX_get_security_level(handle(env, context, ne)?) } as i64))
}

fn context_set_security_level(env: *mut c_void, context: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, context, ne)?;
    unsafe { SSL_CTX_set_security_level(ctx, int(env, args.get(0), ne)? as c_int) };
    Ok(Value::NIL)
}

fn context_session_cache_mode(env: *mut c_void, context: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_fixnum(unsafe { nat_ossl_ssl_ctx_session_cache_mode(handle(env, context, ne)?) } as i64))
}

fn context_set_session_cache_mode(env: *mut c_void, context: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, context, ne)?;
    unsafe { nat_ossl_ssl_ctx_set_session_cache_mode(ctx, int(env, args.get(0), ne)? as c_long) };
    Ok(Value::NIL)
}

// [verify mode or nil, store or nil]
fn context_setup(env: *mut c_void, context: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ctx = handle(env, context, ne)?;
    let mode = if args.get(0).is_nil() { unsafe { nat_ossl_ssl_verify_none() } } else { int(env, args.get(0), ne)? as c_int };
    unsafe { SSL_CTX_set_verify(ctx, mode, core::ptr::null_mut()) };
    if !args.get(1).is_nil() {
        unsafe { SSL_CTX_set1_cert_store(ctx, handle(env, args.get(1), ne)?) };
    }
    Ok(Value::NIL)
}

// SSL::SSLSocket

fn socket_initialize(env: *mut c_void, socket: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ssl = unsafe { SSL_new(handle(env, args.get(0), ne)?) };
    if ssl.is_null() {
        return fail(env, SSL_ERROR, c"SSL_new", ne);
    }
    store_handle(env, socket, ssl, free_ssl, ne)
}

fn socket_close(env: *mut c_void, socket: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    unsafe { SSL_shutdown(handle(env, socket, ne)?) };
    Ok(socket)
}

// [fd, hostname to verify or nil]
fn socket_connect(env: *mut c_void, socket: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ssl = handle(env, socket, ne)?;
    let fd = int(env, args.get(0), ne)? as c_int;
    if !args.get(1).is_nil() {
        let hostname = CText::new(env, args.get(1), ne)?;
        if unsafe { SSL_set1_host(ssl, hostname.0) } == 0 {
            return fail(env, SSL_ERROR, c"SSL_set1_host", ne);
        }
    }
    if unsafe { SSL_set_fd(ssl, fd) } == 0 {
        return fail(env, SSL_ERROR, c"SSL_set_fd", ne);
    }
    if unsafe { SSL_connect(ssl) } <= 0 {
        return fail(env, SSL_ERROR, c"SSL_connect", ne);
    }
    Ok(socket)
}

// [hostname or nil] => the hostname, converted to a String.
fn socket_set_hostname(env: *mut c_void, socket: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ssl = handle(env, socket, ne)?;
    let hostname = if args.get(0).is_nil() { Value::NIL } else { string_argument(env, args.get(0), ne)? };
    let text = if hostname.is_nil() { None } else { Some(CText::new(env, hostname, ne)?) };
    let pointer = text.as_ref().map_or(core::ptr::null(), |text| text.0.cast_const());
    if unsafe { nat_ossl_ssl_set_hostname(ssl, pointer) } == 0 {
        return fail(env, SSL_ERROR, c"SSL_set_tlsext_host_name", ne);
    }
    Ok(hostname)
}

// [size or nil] => up to `size` bytes, or everything until the connection
// closes when no size is given.
fn socket_read(env: *mut c_void, socket: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ssl = handle(env, socket, ne)?;
    let has_size = !args.get(0).is_nil();
    let size = if has_size { int(env, args.get(0), ne)?.max(0) as usize } else { 1024 };
    let buffer = Buffer::new(env, size, ne)?;
    let result = utf8_string(core::ptr::null(), 0, ne)?;
    loop {
        let count = unsafe { SSL_read(ssl, buffer.0.cast(), size as c_int) };
        if count <= 0 {
            break;
        }
        let chunk = binary_string(buffer.0, count as usize, ne)?;
        send_with_arguments(env, result, c"<<", &[chunk], ne)?;
        if has_size {
            break;
        }
    }
    Ok(result)
}

fn socket_write(env: *mut c_void, socket: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let ssl = handle(env, socket, ne)?;
    let (data, length) = string_bytes(string_argument(env, args.get(0), ne)?);
    let count = unsafe { SSL_write(ssl, data.cast(), length as c_int) };
    if count < 0 {
        return fail(env, SSL_ERROR, c"SSL_write", ne);
    }
    Ok(Value::from_fixnum(count as i64))
}

natalie_runtime::rust_call!(nat_rust_openssl_native_class, native_class);
natalie_runtime::rust_call!(nat_rust_openssl_version_text, version_text);
natalie_runtime::rust_call!(nat_rust_openssl_version_number, version_number);
natalie_runtime::rust_call!(nat_rust_openssl_fixed_length_secure_compare, fixed_length_secure_compare);
natalie_runtime::rust_call!(nat_rust_openssl_random_bytes, random_bytes);
natalie_runtime::rust_call!(nat_rust_openssl_cipher_initialize, cipher_initialize);
natalie_runtime::rust_call!(nat_rust_openssl_cipher_block_size, cipher_block_size);
natalie_runtime::rust_call!(nat_rust_openssl_cipher_mode, cipher_mode);
natalie_runtime::rust_call!(nat_rust_openssl_cipher_final, cipher_final);
natalie_runtime::rust_call!(nat_rust_openssl_cipher_set_secret, cipher_set_secret);
natalie_runtime::rust_call!(nat_rust_openssl_cipher_lengths, cipher_lengths);
natalie_runtime::rust_call!(nat_rust_openssl_cipher_update, cipher_update);
natalie_runtime::rust_call!(nat_rust_openssl_cipher_names, cipher_names);
natalie_runtime::rust_call!(nat_rust_openssl_digest_initialize, digest_initialize);
natalie_runtime::rust_call!(nat_rust_openssl_digest_update, digest_update);
natalie_runtime::rust_call!(nat_rust_openssl_digest_reset, digest_reset);
natalie_runtime::rust_call!(nat_rust_openssl_digest_value, digest_value);
natalie_runtime::rust_call!(nat_rust_openssl_digest_lengths, digest_lengths);
natalie_runtime::rust_call!(nat_rust_openssl_hmac, hmac);
natalie_runtime::rust_call!(nat_rust_openssl_pbkdf2_hmac, pbkdf2_hmac);
natalie_runtime::rust_call!(nat_rust_openssl_scrypt, scrypt);
natalie_runtime::rust_call!(nat_rust_openssl_bn_initialize, bn_initialize);
natalie_runtime::rust_call!(nat_rust_openssl_bn_cmp, bn_cmp);
natalie_runtime::rust_call!(nat_rust_openssl_bn_to_s, bn_to_s);
natalie_runtime::rust_call!(nat_rust_openssl_rsa_from_pem, rsa_from_pem);
natalie_runtime::rust_call!(nat_rust_openssl_rsa_generate, rsa_generate);
natalie_runtime::rust_call!(nat_rust_openssl_pkey_private, pkey_private);
natalie_runtime::rust_call!(nat_rust_openssl_pkey_pem, pkey_pem);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_initialize, certificate_initialize);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_name, certificate_name);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_set_name, certificate_set_name);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_time, certificate_time);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_set_time, certificate_set_time);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_public_key, certificate_public_key);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_set_public_key, certificate_set_public_key);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_serial, certificate_serial);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_set_serial, certificate_set_serial);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_sign, certificate_sign);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_version, certificate_version);
natalie_runtime::rust_call!(nat_rust_openssl_certificate_set_version, certificate_set_version);
natalie_runtime::rust_call!(nat_rust_openssl_name_initialize, name_initialize);
natalie_runtime::rust_call!(nat_rust_openssl_name_add_entry, name_add_entry);
natalie_runtime::rust_call!(nat_rust_openssl_name_to_a, name_to_a);
natalie_runtime::rust_call!(nat_rust_openssl_name_to_s, name_to_s);
natalie_runtime::rust_call!(nat_rust_openssl_name_cmp, name_cmp);
natalie_runtime::rust_call!(nat_rust_openssl_store_initialize, store_initialize);
natalie_runtime::rust_call!(nat_rust_openssl_store_add_cert, store_add_cert);
natalie_runtime::rust_call!(nat_rust_openssl_store_set_default_paths, store_set_default_paths);
natalie_runtime::rust_call!(nat_rust_openssl_store_verify, store_verify);
natalie_runtime::rust_call!(nat_rust_openssl_context_initialize, context_initialize);
natalie_runtime::rust_call!(nat_rust_openssl_context_set_version, context_set_version);
natalie_runtime::rust_call!(nat_rust_openssl_context_options, context_options);
natalie_runtime::rust_call!(nat_rust_openssl_context_set_options, context_set_options);
natalie_runtime::rust_call!(nat_rust_openssl_context_security_level, context_security_level);
natalie_runtime::rust_call!(nat_rust_openssl_context_set_security_level, context_set_security_level);
natalie_runtime::rust_call!(nat_rust_openssl_context_session_cache_mode, context_session_cache_mode);
natalie_runtime::rust_call!(nat_rust_openssl_context_set_session_cache_mode, context_set_session_cache_mode);
natalie_runtime::rust_call!(nat_rust_openssl_context_setup, context_setup);
natalie_runtime::rust_call!(nat_rust_openssl_socket_initialize, socket_initialize);
natalie_runtime::rust_call!(nat_rust_openssl_socket_close, socket_close);
natalie_runtime::rust_call!(nat_rust_openssl_socket_connect, socket_connect);
natalie_runtime::rust_call!(nat_rust_openssl_socket_set_hostname, socket_set_hostname);
natalie_runtime::rust_call!(nat_rust_openssl_socket_read, socket_read);
natalie_runtime::rust_call!(nat_rust_openssl_socket_write, socket_write);
