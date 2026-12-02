#![no_std]

// OpenSSL bindings for lib/openssl.rb. The objects that wrap an OpenSSL
// handle (BN, Cipher, Digest, PKey, X509 certificates, names, and stores,
// SSL contexts and sockets) are native data objects holding a `Slot`; each
// function here takes such an object as its receiver or an argument. Calls
// that are macros in the OpenSSL headers go through `openssl_support.c`.

use core::ffi::{c_int, c_long, c_uint, c_ulong, c_void, CStr};
use core::sync::atomic::{AtomicUsize, Ordering};
use natalie_runtime::ext::{
    binary_string, format_start, integer_argument, integer_error, native_data, native_data_class, new_array, raise_message,
    send_with_arguments, set_native_data, string_argument, string_from_c_str, top_level_constant, utf8_string, with_string_bytes,
    with_string_copy, CallArgs, Env, RubyExit, RubyResult, Value,
};

// The OpenSSL and libc calls, each wrapped so its arguments come from Rust
// references and slices. Every OpenSSL object is owned by a type here that
// frees it on drop; methods that change the object take `&mut self`.
mod sys {
    use core::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CStr};
    use core::ptr::{null, null_mut};

    type Handle = *mut c_void;

    unsafe extern "C" {
        fn nat_ossl_error_reason() -> *const c_char;
        pub(super) safe fn nat_ossl_clear_error();
        fn nat_ossl_version_text() -> *const c_char;
        pub(super) safe fn nat_ossl_version_number() -> c_ulong;
        fn nat_ossl_free(pointer: *mut c_void);
        fn nat_ossl_cipher_block_size(ctx: Handle) -> c_int;
        fn nat_ossl_cipher_iv_length(ctx: Handle) -> c_int;
        fn nat_ossl_cipher_key_length(ctx: Handle) -> c_int;
        fn nat_ossl_cipher_names() -> Handle;
        fn nat_ossl_md_size(ctx: Handle) -> c_int;
        fn nat_ossl_md_block_size(ctx: Handle) -> c_int;
        safe fn nat_ossl_max_md_size() -> c_int;
        fn nat_ossl_bio_contents(bio: Handle, data: *mut *mut c_char) -> c_long;
        safe fn nat_ossl_ssl_ctx_new() -> Handle;
        fn nat_ossl_ssl_ctx_set_proto_version(ctx: Handle, max: c_int, version: c_int) -> c_int;
        fn nat_ossl_ssl_ctx_session_cache_mode(ctx: Handle) -> c_long;
        fn nat_ossl_ssl_ctx_set_session_cache_mode(ctx: Handle, mode: c_long);
        pub(super) safe fn nat_ossl_ssl_op_all() -> u64;
        pub(super) safe fn nat_ossl_ssl_verify_none() -> c_int;
        fn nat_ossl_ssl_set_hostname(ssl: Handle, hostname: *const c_char) -> c_int;
        safe fn nat_ossl_rsa_generate(bits: c_uint) -> Handle;
        fn nat_ossl_pkey_is_rsa(pkey: Handle) -> c_int;
        fn nat_ossl_pkey_is_private(pkey: Handle) -> c_int;
        fn nat_ossl_asn1_time_epoch(time: Handle, seconds: *mut i64) -> c_int;
        fn nat_ossl_scrypt(
            pass: *const u8,
            pass_length: usize,
            salt: *const u8,
            salt_length: usize,
            n: u64,
            r: u64,
            p: u64,
            out: *mut u8,
            out_length: *mut usize,
        ) -> *const c_char;

        fn CRYPTO_memcmp(a: *const c_void, b: *const c_void, length: usize) -> c_int;
        fn RAND_bytes(buffer: *mut u8, length: c_int) -> c_int;
        fn EVP_get_cipherbyname(name: *const c_char) -> Handle;
        safe fn EVP_CIPHER_CTX_new() -> Handle;
        fn EVP_CIPHER_CTX_free(ctx: Handle);
        fn EVP_EncryptInit_ex(ctx: Handle, cipher: Handle, engine: Handle, key: *const u8, iv: *const u8) -> c_int;
        fn EVP_CipherInit_ex(ctx: Handle, cipher: Handle, engine: Handle, key: *const u8, iv: *const u8, encrypt: c_int) -> c_int;
        fn EVP_CipherUpdate(ctx: Handle, out: *mut u8, out_length: *mut c_int, input: *const u8, length: c_int) -> c_int;
        fn EVP_CipherFinal_ex(ctx: Handle, out: *mut u8, out_length: *mut c_int) -> c_int;
        fn EVP_get_digestbyname(name: *const c_char) -> Handle;
        safe fn EVP_MD_CTX_new() -> Handle;
        fn EVP_MD_CTX_free(ctx: Handle);
        fn EVP_MD_CTX_reset(ctx: Handle) -> c_int;
        fn EVP_MD_CTX_copy_ex(out: Handle, input: Handle) -> c_int;
        fn EVP_DigestInit_ex(ctx: Handle, md: Handle, engine: Handle) -> c_int;
        fn EVP_DigestUpdate(ctx: Handle, data: *const c_void, length: usize) -> c_int;
        fn EVP_DigestFinal_ex(ctx: Handle, out: *mut u8, length: *mut c_uint) -> c_int;
        fn HMAC(
            md: Handle,
            key: *const c_void,
            key_length: c_int,
            data: *const u8,
            length: usize,
            out: *mut u8,
            out_length: *mut c_uint,
        ) -> *mut u8;
        fn PKCS5_PBKDF2_HMAC(
            pass: *const c_char,
            pass_length: c_int,
            salt: *const u8,
            salt_length: c_int,
            iterations: c_int,
            md: Handle,
            length: c_int,
            out: *mut u8,
        ) -> c_int;
        safe fn BN_secure_new() -> Handle;
        fn BN_clear_free(bn: Handle);
        fn BN_copy(to: Handle, from: Handle) -> Handle;
        fn BN_dec2bn(bn: *mut Handle, text: *const c_char) -> c_int;
        fn BN_bn2dec(bn: Handle) -> *mut c_char;
        fn BN_cmp(a: Handle, b: Handle) -> c_int;
        safe fn ASN1_INTEGER_new() -> Handle;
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
        safe fn BIO_s_mem() -> Handle;
        fn BIO_new_mem_buf(data: *const c_void, length: c_int) -> Handle;
        fn BIO_free(bio: Handle) -> c_int;
        fn PEM_read_bio_PUBKEY(bio: Handle, pkey: *mut Handle, callback: Handle, user: Handle) -> Handle;
        fn PEM_write_bio_PUBKEY(bio: Handle, pkey: Handle) -> c_int;
        fn PEM_write_bio_PrivateKey(
            bio: Handle,
            pkey: Handle,
            cipher: Handle,
            key: *const u8,
            key_length: c_int,
            callback: Handle,
            user: Handle,
        ) -> c_int;
        fn EVP_PKEY_free(pkey: Handle);
        fn EVP_PKEY_dup(pkey: Handle) -> Handle;
        safe fn X509_new() -> Handle;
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
        safe fn X509_NAME_new() -> Handle;
        fn X509_NAME_free(name: Handle);
        fn X509_NAME_dup(name: Handle) -> Handle;
        fn X509_NAME_add_entry_by_txt(
            name: Handle,
            field: *const c_char,
            kind: c_int,
            bytes: *const u8,
            length: c_int,
            loc: c_int,
            set: c_int,
        ) -> c_int;
        fn X509_NAME_entry_count(name: Handle) -> c_int;
        fn X509_NAME_get_entry(name: Handle, index: c_int) -> Handle;
        fn X509_NAME_ENTRY_get_object(entry: Handle) -> Handle;
        fn X509_NAME_ENTRY_get_data(entry: Handle) -> Handle;
        fn X509_NAME_oneline(name: Handle, buffer: *mut c_char, size: c_int) -> *mut c_char;
        fn X509_NAME_print_ex(bio: Handle, name: Handle, indent: c_int, flags: c_ulong) -> c_int;
        fn X509_NAME_cmp(a: Handle, b: Handle) -> c_int;
        safe fn X509_STORE_new() -> Handle;
        fn X509_STORE_free(store: Handle);
        fn X509_STORE_add_cert(store: Handle, x509: Handle) -> c_int;
        fn X509_STORE_set_default_paths(store: Handle) -> c_int;
        safe fn X509_STORE_CTX_new() -> Handle;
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
        fn SSL_get_error(ssl: Handle, result: c_int) -> c_int;
        fn SSL_get_fd(ssl: Handle) -> c_int;
        fn poll(fds: *mut PollFd, count: PollCount, timeout: c_int) -> c_int;
        safe fn calloc(count: usize, size: usize) -> *mut c_void;
        pub(super) fn free(pointer: *mut c_void);
    }

    // EVP_MAX_MD_SIZE and EVP_MAX_BLOCK_LENGTH, which every OpenSSL 3 build
    // uses; the wrappers check the runtime sizes against them.
    pub(super) const MAX_MD_SIZE: usize = 64;
    pub(super) const MAX_BLOCK_LENGTH: usize = 32;

    fn c_length(bytes: &[u8]) -> Option<c_int> {
        c_int::try_from(bytes.len()).ok()
    }

    fn handle(pointer: Handle) -> Option<Handle> {
        if pointer.is_null() {
            None
        } else {
            Some(pointer)
        }
    }

    /// The reason for OpenSSL's most recent error, removing it from the queue.
    pub(super) fn error_reason() -> Option<&'static CStr> {
        let reason = unsafe { nat_ossl_error_reason() };
        if reason.is_null() {
            return None;
        }
        // SAFETY: ERR_reason_error_string returns null or a static string.
        Some(unsafe { CStr::from_ptr(reason) })
    }

    pub(super) fn version_text() -> &'static CStr {
        // SAFETY: OPENSSL_VERSION_TEXT is a static string.
        unsafe { CStr::from_ptr(nat_ossl_version_text()) }
    }

    /// Compares equal-length slices in constant time; false when the lengths differ.
    pub(super) fn secure_compare(a: &[u8], b: &[u8]) -> bool {
        // SAFETY: both slices hold `a.len()` bytes.
        a.len() == b.len() && unsafe { CRYPTO_memcmp(a.as_ptr().cast(), b.as_ptr().cast(), a.len()) } == 0
    }

    pub(super) fn random_bytes(output: &mut [u8]) -> bool {
        let Some(length) = c_length(output) else { return false };
        // SAFETY: OpenSSL writes `length` bytes into `output`.
        unsafe { RAND_bytes(output.as_mut_ptr(), length) == 1 }
    }

    /// Fills `output` with an HMAC of `data`, returning its length.
    pub(super) fn hmac(md: Md, key: &[u8], data: &[u8], output: &mut [u8; MAX_MD_SIZE]) -> Option<usize> {
        let key_length = c_length(key)?;
        if nat_ossl_max_md_size() as usize > MAX_MD_SIZE {
            return None;
        }
        let mut size: c_uint = 0;
        // SAFETY: OpenSSL reads the given lengths and writes at most EVP_MAX_MD_SIZE bytes.
        let result = unsafe { HMAC(md.0, key.as_ptr().cast(), key_length, data.as_ptr(), data.len(), output.as_mut_ptr(), &mut size) };
        if result.is_null() {
            None
        } else {
            Some(size as usize)
        }
    }

    /// Fills `output` with a PBKDF2-HMAC key.
    pub(super) fn pbkdf2_hmac(pass: &[u8], salt: &[u8], iterations: c_int, md: Md, output: &mut [u8]) -> bool {
        let (Some(pass_length), Some(salt_length), Some(length)) = (c_length(pass), c_length(salt), c_length(output)) else {
            return false;
        };
        // SAFETY: OpenSSL reads and writes exactly the given lengths.
        unsafe {
            PKCS5_PBKDF2_HMAC(pass.as_ptr().cast(), pass_length, salt.as_ptr(), salt_length, iterations, md.0, length, output.as_mut_ptr())
                != 0
        }
    }

    /// Fills `output` with a scrypt key, returning its length or the name of
    /// the step that failed.
    pub(super) fn scrypt(pass: &[u8], salt: &[u8], n: u64, r: u64, p: u64, output: &mut [u8]) -> Result<usize, &'static CStr> {
        let mut length = output.len();
        // SAFETY: OpenSSL reads the given lengths and writes at most `length` bytes.
        let failed =
            unsafe { nat_ossl_scrypt(pass.as_ptr(), pass.len(), salt.as_ptr(), salt.len(), n, r, p, output.as_mut_ptr(), &mut length) };
        if failed.is_null() {
            return Ok(length.min(output.len()));
        }
        // SAFETY: nat_ossl_scrypt returns a static string.
        Err(unsafe { CStr::from_ptr(failed) })
    }

    // Zeroed bytes on the C heap.
    pub(super) struct Buffer {
        bytes: *mut u8,
        length: usize,
    }

    impl Buffer {
        pub(super) fn zeroed(length: usize) -> Option<Self> {
            let bytes = calloc(length.max(1), 1).cast::<u8>();
            if bytes.is_null() {
                None
            } else {
                Some(Self { bytes, length })
            }
        }

        pub(super) fn as_slice(&self) -> &[u8] {
            // SAFETY: `bytes` holds `length` initialized bytes.
            unsafe { core::slice::from_raw_parts(self.bytes, self.length) }
        }

        pub(super) fn as_mut_slice(&mut self) -> &mut [u8] {
            // SAFETY: as in `as_slice`, and `&mut self` makes this the only borrow.
            unsafe { core::slice::from_raw_parts_mut(self.bytes, self.length) }
        }
    }

    impl Drop for Buffer {
        fn drop(&mut self) {
            // SAFETY: `bytes` is this buffer's own allocation.
            unsafe { free(self.bytes.cast()) };
        }
    }

    /// A NUL-terminated copy of some bytes.
    pub(super) struct CText(Buffer);

    impl CText {
        pub(super) fn copy(bytes: &[u8]) -> Option<Self> {
            let mut buffer = Buffer::zeroed(bytes.len().checked_add(1)?)?;
            buffer.as_mut_slice().get_mut(..bytes.len())?.copy_from_slice(bytes);
            Some(Self(buffer))
        }

        /// The text up to its first NUL, as C sees it.
        pub(super) fn as_c_str(&self) -> &CStr {
            CStr::from_bytes_until_nul(self.0.as_slice()).unwrap_or(c"")
        }
    }

    /// A NUL-terminated string that OpenSSL allocated.
    pub(super) struct OsslText(*mut c_char);

    impl OsslText {
        fn new(text: *mut c_char) -> Option<Self> {
            if text.is_null() {
                None
            } else {
                Some(Self(text))
            }
        }

        pub(super) fn as_c_str(&self) -> &CStr {
            // SAFETY: `new` checked that OpenSSL returned a string.
            unsafe { CStr::from_ptr(self.0) }
        }
    }

    impl Drop for OsslText {
        fn drop(&mut self) {
            // SAFETY: OpenSSL allocated the string with OPENSSL_malloc.
            unsafe { nat_ossl_free(self.0.cast()) };
        }
    }

    /// A static digest algorithm.
    #[derive(Clone, Copy)]
    pub(super) struct Md(Handle);

    impl Md {
        pub(super) fn by_name(name: &CStr) -> Option<Self> {
            // SAFETY: `name` is NUL-terminated; the algorithm needs no freeing.
            handle(unsafe { EVP_get_digestbyname(name.as_ptr()) }).map(Self)
        }
    }

    /// A static cipher algorithm.
    #[derive(Clone, Copy)]
    pub(super) struct Cipher(Handle);

    impl Cipher {
        pub(super) fn by_name(name: &CStr) -> Option<Self> {
            // SAFETY: as in `Md::by_name`.
            handle(unsafe { EVP_get_cipherbyname(name.as_ptr()) }).map(Self)
        }
    }

    pub(super) struct CipherCtx(Handle);

    impl CipherCtx {
        /// A context set up to encrypt with `cipher`, or the name of the call that failed.
        pub(super) fn new(cipher: Cipher) -> Result<Self, &'static CStr> {
            let ctx = Self(handle(EVP_CIPHER_CTX_new()).ok_or(c"EVP_CIPHER_CTX")?);
            // SAFETY: with no key or IV, OpenSSL only records the cipher.
            if unsafe { EVP_EncryptInit_ex(ctx.0, cipher.0, null_mut(), null(), null()) } == 0 {
                return Err(c"EVP_EncryptInit_ex");
            }
            Ok(ctx)
        }

        pub(super) fn block_size(&self) -> c_int {
            // SAFETY: `self.0` is a live context.
            unsafe { nat_ossl_cipher_block_size(self.0) }
        }

        /// The key length, or the IV length when `key` is false.
        pub(super) fn secret_length(&self, key: bool) -> c_int {
            // SAFETY: `self.0` is a live context with a cipher.
            unsafe {
                if key {
                    nat_ossl_cipher_key_length(self.0)
                } else {
                    nat_ossl_cipher_iv_length(self.0)
                }
            }
        }

        pub(super) fn set_encrypt(&mut self, encrypt: bool) {
            // SAFETY: with no key or IV, OpenSSL only records the direction.
            unsafe { EVP_CipherInit_ex(self.0, null_mut(), null_mut(), null(), null(), encrypt as c_int) };
        }

        /// Sets the key (or the IV), which must be exactly `secret_length` bytes.
        pub(super) fn set_secret(&mut self, bytes: &[u8], key: bool) -> bool {
            if c_length(bytes) != Some(self.secret_length(key)) {
                return false;
            }
            let (key_bytes, iv_bytes) = if key { (bytes.as_ptr(), null()) } else { (null(), bytes.as_ptr()) };
            // SAFETY: OpenSSL reads `secret_length` bytes, which is `bytes.len()`.
            unsafe { EVP_CipherInit_ex(self.0, null_mut(), null_mut(), key_bytes, iv_bytes, -1) != 0 }
        }

        /// Encrypts or decrypts `input` into `output`, which needs room for
        /// `input` plus a block, returning how many bytes it wrote.
        pub(super) fn update(&mut self, input: &[u8], output: &mut [u8]) -> Option<usize> {
            let length = c_length(input)?;
            if output.len() < input.len().checked_add(self.block_size().max(0) as usize)? {
                return None;
            }
            let mut size = c_int::try_from(output.len()).unwrap_or(c_int::MAX);
            // SAFETY: OpenSSL reads `input` and writes at most `input.len()` plus a block.
            let ok = unsafe { EVP_CipherUpdate(self.0, output.as_mut_ptr(), &mut size, input.as_ptr(), length) };
            if ok == 0 {
                None
            } else {
                Some((size.max(0) as usize).min(output.len()))
            }
        }

        /// Writes the final block into `output`, returning how many bytes it wrote.
        pub(super) fn finish(&mut self, output: &mut [u8; MAX_BLOCK_LENGTH]) -> Option<usize> {
            if self.block_size().max(0) as usize > MAX_BLOCK_LENGTH {
                return None;
            }
            let mut size = 0;
            // SAFETY: OpenSSL writes at most a block.
            let ok = unsafe { EVP_CipherFinal_ex(self.0, output.as_mut_ptr(), &mut size) };
            if ok == 0 {
                None
            } else {
                Some((size.max(0) as usize).min(MAX_BLOCK_LENGTH))
            }
        }
    }

    impl Drop for CipherCtx {
        fn drop(&mut self) {
            // SAFETY: this owns the context.
            unsafe { EVP_CIPHER_CTX_free(self.0) };
        }
    }

    pub(super) struct MdCtx(Handle);

    impl MdCtx {
        pub(super) fn new() -> Option<Self> {
            handle(EVP_MD_CTX_new()).map(Self)
        }

        pub(super) fn init(&mut self, md: Md) -> bool {
            // SAFETY: `self.0` is a live context and `md` a static algorithm.
            unsafe { EVP_DigestInit_ex(self.0, md.0, null_mut()) != 0 }
        }

        pub(super) fn reset(&mut self) -> bool {
            // SAFETY: `self.0` is a live context.
            unsafe { EVP_MD_CTX_reset(self.0) != 0 }
        }

        pub(super) fn update(&mut self, data: &[u8]) -> bool {
            // SAFETY: OpenSSL reads `data.len()` bytes.
            unsafe { EVP_DigestUpdate(self.0, data.as_ptr().cast(), data.len()) != 0 }
        }

        pub(super) fn copy_from(&mut self, other: &MdCtx) -> bool {
            // SAFETY: both are live contexts, and `&mut self` keeps them distinct.
            unsafe { EVP_MD_CTX_copy_ex(self.0, other.0) != 0 }
        }

        /// Writes the digest into `output`, returning its length.
        pub(super) fn finish(&mut self, output: &mut [u8; MAX_MD_SIZE]) -> Option<usize> {
            if nat_ossl_max_md_size() as usize > MAX_MD_SIZE {
                return None;
            }
            let mut length: c_uint = 0;
            // SAFETY: OpenSSL writes at most EVP_MAX_MD_SIZE bytes.
            let ok = unsafe { EVP_DigestFinal_ex(self.0, output.as_mut_ptr(), &mut length) };
            if ok == 0 {
                None
            } else {
                Some((length as usize).min(MAX_MD_SIZE))
            }
        }

        pub(super) fn size(&self) -> c_int {
            // SAFETY: `self.0` is a live context.
            unsafe { nat_ossl_md_size(self.0) }
        }

        pub(super) fn block_size(&self) -> c_int {
            // SAFETY: `self.0` is a live context.
            unsafe { nat_ossl_md_block_size(self.0) }
        }
    }

    impl Drop for MdCtx {
        fn drop(&mut self) {
            // SAFETY: this owns the context.
            unsafe { EVP_MD_CTX_free(self.0) };
        }
    }

    pub(super) struct Bio(Handle);

    impl Bio {
        pub(super) fn memory() -> Option<Self> {
            // SAFETY: BIO_s_mem returns a static method table.
            handle(unsafe { BIO_new(BIO_s_mem()) }).map(Self)
        }

        /// A memory BIO holding the cipher names, one per line.
        pub(super) fn cipher_names() -> Option<Self> {
            // SAFETY: nat_ossl_cipher_names returns a new BIO or null.
            handle(unsafe { nat_ossl_cipher_names() }).map(Self)
        }

        /// What has been written to a memory BIO.
        pub(super) fn contents(&self) -> Option<&[u8]> {
            let mut data = null_mut();
            // SAFETY: `self.0` is a live memory BIO.
            let size = unsafe { nat_ossl_bio_contents(self.0, &mut data) };
            if size < 0 {
                return None;
            }
            if size == 0 || data.is_null() {
                return Some(&[]);
            }
            // SAFETY: the BIO holds `size` bytes at `data`, unchanged until it
            // is written to, which needs `&mut self`.
            Some(unsafe { core::slice::from_raw_parts(data.cast::<u8>(), size as usize) })
        }
    }

    impl Drop for Bio {
        fn drop(&mut self) {
            // SAFETY: this owns the BIO.
            unsafe { BIO_free(self.0) };
        }
    }

    pub(super) struct Bn(Handle);

    impl Bn {
        pub(super) fn new() -> Option<Self> {
            handle(BN_secure_new()).map(Self)
        }

        pub(super) fn copy_from(&mut self, other: &Bn) -> bool {
            // SAFETY: both are live BIGNUMs.
            !unsafe { BN_copy(self.0, other.0) }.is_null()
        }

        pub(super) fn set_decimal(&mut self, text: &CStr) -> bool {
            let mut bn = self.0;
            // SAFETY: given a BIGNUM, BN_dec2bn sets it in place and never frees it.
            unsafe { BN_dec2bn(&mut bn, text.as_ptr()) != 0 }
        }

        pub(super) fn cmp(&self, other: &Bn) -> c_int {
            // SAFETY: both are live BIGNUMs.
            unsafe { BN_cmp(self.0, other.0) }
        }

        pub(super) fn to_decimal(&self) -> Option<OsslText> {
            // SAFETY: `self.0` is a live BIGNUM; the text is ours to free.
            OsslText::new(unsafe { BN_bn2dec(self.0) })
        }
    }

    impl Drop for Bn {
        fn drop(&mut self) {
            // SAFETY: this owns the BIGNUM.
            unsafe { BN_clear_free(self.0) };
        }
    }

    pub(super) struct PKey(Handle);

    impl PKey {
        pub(super) fn generate_rsa(bits: c_uint) -> Option<Self> {
            handle(nat_ossl_rsa_generate(bits)).map(Self)
        }

        /// Reads a PEM public key, or names the call that failed.
        pub(super) fn from_public_pem(pem: &[u8]) -> Result<Self, &'static CStr> {
            let length = c_length(pem).ok_or(c"BIO_new_mem_buf")?;
            // SAFETY: the BIO reads `pem` in place and is freed before this returns.
            let bio = Bio(handle(unsafe { BIO_new_mem_buf(pem.as_ptr().cast(), length) }).ok_or(c"BIO_new_mem_buf")?);
            let mut pkey = null_mut();
            // SAFETY: `bio` is live; a public key needs no password callback.
            if unsafe { PEM_read_bio_PUBKEY(bio.0, &mut pkey, null_mut(), null_mut()) }.is_null() {
                return Err(c"PEM_read_bio_PUBKEY");
            }
            Ok(Self(pkey))
        }

        pub(super) fn is_rsa(&self) -> bool {
            // SAFETY: `self.0` is a live key.
            unsafe { nat_ossl_pkey_is_rsa(self.0) != 0 }
        }

        pub(super) fn is_private(&self) -> bool {
            // SAFETY: `self.0` is a live key.
            unsafe { nat_ossl_pkey_is_private(self.0) != 0 }
        }

        pub(super) fn dup(&self) -> Option<Self> {
            // SAFETY: `self.0` is a live key.
            handle(unsafe { EVP_PKEY_dup(self.0) }).map(Self)
        }

        /// Writes the key as PEM: the private key when `private`, else the public key.
        pub(super) fn write_pem(&self, bio: &mut Bio, private: bool) {
            // SAFETY: both are live; with no cipher, OpenSSL needs no passphrase.
            unsafe {
                if private {
                    PEM_write_bio_PrivateKey(bio.0, self.0, null_mut(), null(), 0, null_mut(), null_mut());
                } else {
                    PEM_write_bio_PUBKEY(bio.0, self.0);
                }
            }
        }
    }

    impl Drop for PKey {
        fn drop(&mut self) {
            // SAFETY: this owns a reference to the key.
            unsafe { EVP_PKEY_free(self.0) };
        }
    }

    pub(super) enum TimeError {
        Missing,
        Unconvertible,
    }

    pub(super) struct X509(Handle);

    impl X509 {
        pub(super) fn new() -> Option<Self> {
            handle(X509_new()).map(Self)
        }

        /// A copy of the subject (or issuer) name, or the name of the call that failed.
        pub(super) fn name(&self, subject: bool) -> Result<Name, &'static CStr> {
            // SAFETY: `self.0` is a live certificate; the name it returns is borrowed.
            let name = unsafe {
                if subject {
                    X509_get_subject_name(self.0)
                } else {
                    X509_get_issuer_name(self.0)
                }
            };
            if name.is_null() {
                return Err(if subject { c"X509_get_subject_name" } else { c"X509_get_issuer_name" });
            }
            // SAFETY: `name` is live while the certificate is.
            handle(unsafe { X509_NAME_dup(name) }).map(Name).ok_or(c"X509_NAME_dup")
        }

        pub(super) fn set_name(&mut self, name: &Name, subject: bool) -> bool {
            // SAFETY: both are live; OpenSSL copies the name.
            unsafe { (if subject { X509_set_subject_name(self.0, name.0) } else { X509_set_issuer_name(self.0, name.0) }) != 0 }
        }

        /// Seconds since the epoch for notAfter (or notBefore).
        pub(super) fn time(&self, after: bool) -> Result<i64, TimeError> {
            // SAFETY: `self.0` is a live certificate; the time it returns is borrowed.
            let time = unsafe {
                if after {
                    X509_get0_notAfter(self.0)
                } else {
                    X509_get0_notBefore(self.0)
                }
            };
            if time.is_null() {
                return Err(TimeError::Missing);
            }
            let mut seconds = 0;
            // SAFETY: `time` is live while the certificate is.
            if unsafe { nat_ossl_asn1_time_epoch(time, &mut seconds) } == 0 {
                return Err(TimeError::Unconvertible);
            }
            Ok(seconds)
        }

        /// Sets notAfter (or notBefore), or names the call that failed.
        pub(super) fn set_time(&mut self, seconds: i64, after: bool) -> Result<(), &'static CStr> {
            // SAFETY: with no time to reuse, OpenSSL allocates one.
            let time = unsafe { ASN1_UTCTIME_set(null_mut(), seconds) };
            if time.is_null() {
                return Err(c"ASN1_TIME_set");
            }
            // SAFETY: both are live; OpenSSL copies the time, which is freed here.
            let ok = unsafe {
                let ok = if after { X509_set1_notAfter(self.0, time) } else { X509_set1_notBefore(self.0, time) };
                ASN1_TIME_free(time);
                ok
            };
            if ok == 0 {
                return Err(if after { c"X509_set1_notAfter" } else { c"X509_set1_notBefore" });
            }
            Ok(())
        }

        pub(super) fn public_key(&self) -> Option<PKey> {
            // SAFETY: `self.0` is a live certificate; the key reference is ours.
            handle(unsafe { X509_get_pubkey(self.0) }).map(PKey)
        }

        pub(super) fn set_public_key(&mut self, pkey: &PKey) -> bool {
            // SAFETY: both are live; OpenSSL takes its own reference.
            unsafe { X509_set_pubkey(self.0, pkey.0) != 0 }
        }

        pub(super) fn serial_into(&self, bn: &mut Bn) -> bool {
            // SAFETY: both are live; the serial number is borrowed for the call.
            !unsafe { ASN1_INTEGER_to_BN(X509_get0_serialNumber(self.0), bn.0) }.is_null()
        }

        /// Sets the serial number, or names the call that failed.
        pub(super) fn set_serial(&mut self, bn: &Bn) -> Result<(), &'static CStr> {
            let serial = handle(ASN1_INTEGER_new()).ok_or(c"ASN1_INTEGER_new")?;
            // SAFETY: all three are live; OpenSSL copies the serial, which is freed here.
            unsafe {
                let result = if BN_to_ASN1_INTEGER(bn.0, serial).is_null() {
                    Err(c"BN_to_ASN1_INTEGER")
                } else if X509_set_serialNumber(self.0, serial) == 0 {
                    Err(c"X509_set_serialNumber")
                } else {
                    Ok(())
                };
                ASN1_INTEGER_free(serial);
                result
            }
        }

        pub(super) fn sign(&mut self, pkey: &PKey, md: Md) -> bool {
            // SAFETY: all are live.
            unsafe { X509_sign(self.0, pkey.0, md.0) != 0 }
        }

        pub(super) fn version(&self) -> c_long {
            // SAFETY: `self.0` is a live certificate.
            unsafe { X509_get_version(self.0) }
        }

        pub(super) fn set_version(&mut self, version: c_long) -> bool {
            // SAFETY: `self.0` is a live certificate.
            unsafe { X509_set_version(self.0, version) != 0 }
        }
    }

    impl Drop for X509 {
        fn drop(&mut self) {
            // SAFETY: this owns a reference to the certificate.
            unsafe { X509_free(self.0) };
        }
    }

    pub(super) struct Entry<'a> {
        pub(super) short_name: &'static CStr,
        pub(super) data: &'a [u8],
        pub(super) kind: c_int,
    }

    pub(super) struct Name(Handle);

    impl Name {
        pub(super) fn new() -> Option<Self> {
            handle(X509_NAME_new()).map(Self)
        }

        pub(super) fn add_entry(&mut self, field: &CStr, kind: c_int, value: &[u8], loc: c_int, set: c_int) -> bool {
            let Some(length) = c_length(value) else { return false };
            // SAFETY: OpenSSL reads `field` to its NUL and copies `length` bytes of `value`.
            unsafe { X509_NAME_add_entry_by_txt(self.0, field.as_ptr(), kind, value.as_ptr(), length, loc, set) != 0 }
        }

        pub(super) fn entry_count(&self) -> c_int {
            // SAFETY: `self.0` is a live name.
            unsafe { X509_NAME_entry_count(self.0) }
        }

        /// The entry at `index`, or the name of the call that failed.
        pub(super) fn entry(&self, index: c_int) -> Result<Entry<'_>, &'static CStr> {
            // SAFETY: `self.0` is a live name; the entry and its parts are
            // borrowed from it and stay unchanged while `&self` is held.
            unsafe {
                let entry = X509_NAME_get_entry(self.0, index);
                if entry.is_null() {
                    return Err(c"X509_NAME_get_entry");
                }
                let object = X509_NAME_ENTRY_get_object(entry);
                if object.is_null() {
                    return Err(c"X509_NAME_ENTRY_get_object");
                }
                let nid = OBJ_obj2nid(object);
                if nid == 0 {
                    return Err(c"OBJ_obj2nid");
                }
                let short_name = OBJ_nid2sn(nid);
                if short_name.is_null() {
                    return Err(c"OBJ_nid2sn");
                }
                let data = X509_NAME_ENTRY_get_data(entry);
                if data.is_null() {
                    return Err(c"X509_NAME_ENTRY_get_data");
                }
                let bytes = ASN1_STRING_get0_data(data);
                let length = ASN1_STRING_length(data).max(0) as usize;
                let data_bytes = if bytes.is_null() || length == 0 { &[][..] } else { core::slice::from_raw_parts(bytes, length) };
                Ok(Entry { short_name: CStr::from_ptr(short_name), data: data_bytes, kind: ASN1_STRING_type(data) })
            }
        }

        pub(super) fn oneline(&self) -> Option<OsslText> {
            // SAFETY: with no buffer, OpenSSL allocates the text for us to free.
            OsslText::new(unsafe { X509_NAME_oneline(self.0, null_mut(), 0) })
        }

        pub(super) fn print(&self, bio: &mut Bio, flags: c_ulong) -> bool {
            // SAFETY: both are live.
            unsafe { X509_NAME_print_ex(bio.0, self.0, 0, flags) != 0 }
        }

        pub(super) fn cmp(&self, other: &Name) -> c_int {
            // SAFETY: both are live.
            unsafe { X509_NAME_cmp(self.0, other.0) }
        }
    }

    impl Drop for Name {
        fn drop(&mut self) {
            // SAFETY: this owns the name.
            unsafe { X509_NAME_free(self.0) };
        }
    }

    pub(super) struct Store(Handle);

    impl Store {
        pub(super) fn new() -> Option<Self> {
            handle(X509_STORE_new()).map(Self)
        }

        pub(super) fn add_cert(&mut self, x509: &X509) -> bool {
            // SAFETY: both are live; the store takes its own reference.
            unsafe { X509_STORE_add_cert(self.0, x509.0) != 0 }
        }

        pub(super) fn set_default_paths(&mut self) -> bool {
            // SAFETY: `self.0` is a live store.
            unsafe { X509_STORE_set_default_paths(self.0) != 0 }
        }

        /// Verifies `x509` against the store, returning whether it passed and
        /// the error code, or None when there's no memory for the check.
        pub(super) fn verify(&self, x509: &X509) -> Option<(bool, c_int)> {
            let ctx = handle(X509_STORE_CTX_new())?;
            // SAFETY: the context borrows the store and certificate, and is freed
            // before they can be.
            unsafe {
                X509_STORE_CTX_init(ctx, self.0, x509.0, null_mut());
                let verified = X509_verify_cert(ctx) != 0;
                let error = X509_STORE_CTX_get_error(ctx);
                X509_STORE_CTX_free(ctx);
                Some((verified, error))
            }
        }
    }

    impl Drop for Store {
        fn drop(&mut self) {
            // SAFETY: this owns a reference to the store.
            unsafe { X509_STORE_free(self.0) };
        }
    }

    pub(super) fn verify_error_string(error: c_int) -> &'static CStr {
        // SAFETY: OpenSSL returns a static string for any code.
        unsafe { CStr::from_ptr(X509_verify_cert_error_string(error as c_long)) }
    }

    pub(super) struct SslCtx(Handle);

    impl SslCtx {
        pub(super) fn new() -> Option<Self> {
            handle(nat_ossl_ssl_ctx_new()).map(Self)
        }

        pub(super) fn set_proto_version(&mut self, max: bool, version: c_int) -> bool {
            // SAFETY: `self.0` is a live context.
            unsafe { nat_ossl_ssl_ctx_set_proto_version(self.0, max as c_int, version) != 0 }
        }

        pub(super) fn options(&self) -> u64 {
            // SAFETY: `self.0` is a live context.
            unsafe { SSL_CTX_get_options(self.0) }
        }

        pub(super) fn set_options(&mut self, options: u64) -> u64 {
            // SAFETY: `self.0` is a live context.
            unsafe { SSL_CTX_set_options(self.0, options) }
        }

        pub(super) fn clear_options(&mut self, options: u64) {
            // SAFETY: `self.0` is a live context.
            unsafe { SSL_CTX_clear_options(self.0, options) };
        }

        pub(super) fn security_level(&self) -> c_int {
            // SAFETY: `self.0` is a live context.
            unsafe { SSL_CTX_get_security_level(self.0) }
        }

        pub(super) fn set_security_level(&mut self, level: c_int) {
            // SAFETY: `self.0` is a live context.
            unsafe { SSL_CTX_set_security_level(self.0, level) };
        }

        pub(super) fn session_cache_mode(&self) -> c_long {
            // SAFETY: `self.0` is a live context.
            unsafe { nat_ossl_ssl_ctx_session_cache_mode(self.0) }
        }

        pub(super) fn set_session_cache_mode(&mut self, mode: c_long) {
            // SAFETY: `self.0` is a live context.
            unsafe { nat_ossl_ssl_ctx_set_session_cache_mode(self.0, mode) };
        }

        pub(super) fn set_verify(&mut self, mode: c_int) {
            // SAFETY: `self.0` is a live context; no callback is installed.
            unsafe { SSL_CTX_set_verify(self.0, mode, null_mut()) };
        }

        pub(super) fn set_cert_store(&mut self, store: &Store) {
            // SAFETY: both are live; the context takes its own reference.
            unsafe { SSL_CTX_set1_cert_store(self.0, store.0) };
        }
    }

    impl Drop for SslCtx {
        fn drop(&mut self) {
            // SAFETY: this owns a reference to the context.
            unsafe { SSL_CTX_free(self.0) };
        }
    }

    pub(super) struct Ssl(Handle);

    impl Ssl {
        pub(super) fn new(ctx: &SslCtx) -> Option<Self> {
            // SAFETY: `ctx.0` is live; the connection takes its own reference.
            handle(unsafe { SSL_new(ctx.0) }).map(Self)
        }

        pub(super) fn shutdown(&mut self) {
            // SAFETY: `self.0` is a live connection.
            unsafe { SSL_shutdown(self.0) };
        }

        pub(super) fn set_host(&mut self, hostname: &CStr) -> bool {
            // SAFETY: OpenSSL copies the NUL-terminated hostname.
            unsafe { SSL_set1_host(self.0, hostname.as_ptr()) != 0 }
        }

        pub(super) fn set_hostname(&mut self, hostname: Option<&CStr>) -> bool {
            // SAFETY: OpenSSL copies the NUL-terminated hostname, or clears it for null.
            unsafe { nat_ossl_ssl_set_hostname(self.0, hostname.map_or(null(), CStr::as_ptr)) != 0 }
        }

        pub(super) fn set_fd(&mut self, fd: c_int) -> bool {
            // SAFETY: OpenSSL only does I/O on the descriptor and doesn't close it.
            unsafe { SSL_set_fd(self.0, fd) != 0 }
        }

        pub(super) fn fd(&self) -> c_int {
            // SAFETY: `self.0` is a live connection.
            unsafe { SSL_get_fd(self.0) }
        }

        // What an I/O call that returned `result` did. Must run right after
        // the call, before anything else touches OpenSSL's error queue.
        fn outcome(&self, result: c_int) -> Io {
            if result > 0 {
                return Io::Done(result as usize);
            }
            // SAFETY: `self.0` is a live connection and `result` came from its last call.
            match unsafe { SSL_get_error(self.0, result) } {
                SSL_ERROR_WANT_READ => Io::Want(POLLIN),
                SSL_ERROR_WANT_WRITE => Io::Want(POLLOUT),
                _ if result == 0 => Io::Closed,
                _ => Io::Failed,
            }
        }

        pub(super) fn connect(&mut self) -> Io {
            // SAFETY: `self.0` is a live connection.
            let result = unsafe { SSL_connect(self.0) };
            self.outcome(result)
        }

        pub(super) fn read(&mut self, buffer: &mut [u8]) -> Io {
            let length = c_int::try_from(buffer.len()).unwrap_or(c_int::MAX);
            // SAFETY: OpenSSL writes at most `length` bytes into `buffer`.
            let result = unsafe { SSL_read(self.0, buffer.as_mut_ptr().cast(), length) };
            self.outcome(result)
        }

        /// Retrying after Io::Want must pass the same bytes.
        pub(super) fn write(&mut self, bytes: &[u8]) -> Io {
            let length = c_int::try_from(bytes.len()).unwrap_or(c_int::MAX);
            // SAFETY: OpenSSL reads at most `length` bytes of `bytes`.
            let result = unsafe { SSL_write(self.0, bytes.as_ptr().cast(), length) };
            self.outcome(result)
        }
    }

    impl Drop for Ssl {
        fn drop(&mut self) {
            // SAFETY: this owns the connection.
            unsafe { SSL_free(self.0) };
        }
    }

    /// What a connection's I/O call did. On a non-blocking descriptor,
    /// `Want` says which poll events to wait for before retrying.
    pub(super) enum Io {
        Done(usize),
        Want(i16),
        Closed,
        Failed,
    }

    const SSL_ERROR_WANT_READ: c_int = 2;
    const SSL_ERROR_WANT_WRITE: c_int = 3;
    const POLLIN: i16 = 1;
    const POLLOUT: i16 = 4;

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    #[cfg(target_os = "linux")]
    type PollCount = core::ffi::c_ulong;
    #[cfg(not(target_os = "linux"))]
    type PollCount = core::ffi::c_uint;

    /// Waits until `fd` is ready for `events`, or a signal interrupts.
    pub(super) fn wait(fd: c_int, events: i16) {
        let mut entry = PollFd { fd, events, revents: 0 };
        // SAFETY: poll reads and writes the one entry.
        unsafe { poll(&mut entry, 1, -1) };
    }

    /// Zeroed memory for `size` bytes, or null.
    pub(super) fn alloc_zeroed(size: usize) -> *mut c_void {
        calloc(1, size)
    }
}

use sys::{Bio, Bn, Cipher, CipherCtx, Io, Md, MdCtx, Name, PKey, Ssl, SslCtx, Store, X509};

trait Kind: Sized {
    fn into_object(self) -> Object;
    fn get(object: &Object) -> Option<&Self>;
    fn get_mut(object: &mut Object) -> Option<&mut Self>;
}

macro_rules! objects {
    ($($variant:ident),* $(,)?) => {
        enum Object {
            $($variant($variant)),*
        }

        $(impl Kind for $variant {
            fn into_object(self) -> Object {
                Object::$variant(self)
            }

            fn get(object: &Object) -> Option<&Self> {
                match object {
                    Object::$variant(value) => Some(value),
                    _ => None,
                }
            }

            fn get_mut(object: &mut Object) -> Option<&mut Self> {
                match object {
                    Object::$variant(value) => Some(value),
                    _ => None,
                }
            }
        })*
    };
}

objects!(Bn, CipherCtx, MdCtx, PKey, X509, Name, Store, SslCtx, Ssl);

const WRITER: usize = usize::MAX;

// What a native data object points to: calloc'd memory holding the object
// and a lock that lets any number of threads read it, or one change it. A
// thread that can't take the lock raises instead of waiting.
struct Slot {
    lock: AtomicUsize,
    object: Object,
}

// One thread's hold on a Slot's lock.
struct Guard {
    slot: *mut Slot,
    write: bool,
}

impl Guard {
    fn try_lock(slot: *mut Slot, write: bool) -> Option<Self> {
        let guard = Guard { slot, write };
        let lock = guard.lock();
        let taken = if write {
            lock.compare_exchange(0, WRITER, Ordering::Acquire, Ordering::Relaxed).is_ok()
        } else {
            lock.try_update(Ordering::Acquire, Ordering::Relaxed, |readers| (readers < WRITER - 1).then(|| readers.wrapping_add(1))).is_ok()
        };
        if taken {
            Some(guard)
        } else {
            core::mem::forget(guard);
            None
        }
    }

    fn acquire(object: Value, write: bool) -> Result<Self, Fail> {
        let slot = native_data(object).cast::<Slot>();
        if slot.is_null() {
            return Err(Fail::Uninitialized);
        }
        Self::try_lock(slot, write).ok_or(Fail::InUse)
    }

    fn lock(&self) -> &AtomicUsize {
        // SAFETY: `slot` is a live Slot from `store`. Only the shared lock is
        // referenced until this guard holds it.
        unsafe { &*core::ptr::addr_of!((*self.slot).lock) }
    }

    fn get<T: Kind>(&self) -> Result<&T, Fail> {
        // SAFETY: this guard holds the lock, so no thread changes the object.
        T::get(unsafe { &*core::ptr::addr_of!((*self.slot).object) }).ok_or(Fail::WrongType)
    }

    fn get_mut<T: Kind>(&mut self) -> Result<&mut T, Fail> {
        if !self.write {
            return Err(Fail::InUse);
        }
        // SAFETY: this guard holds the lock for writing, so it is the object's only user.
        T::get_mut(unsafe { &mut *core::ptr::addr_of_mut!((*self.slot).object) }).ok_or(Fail::WrongType)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.write {
            self.lock().store(0, Ordering::Release);
        } else {
            self.lock().fetch_sub(1, Ordering::Release);
        }
    }
}

unsafe extern "C" fn release_slot(pointer: *mut c_void) {
    // SAFETY: `pointer` is a Slot that `store` allocated, and its object is
    // gone, so nothing refers to it.
    unsafe {
        core::ptr::drop_in_place(pointer.cast::<Slot>());
        sys::free(pointer);
    }
}

// Why a method failed. The error is raised once no lock is held, since
// raising runs Ruby code.
enum Fail {
    // An OpenSSL call failed: the error class under OpenSSL, and the call.
    OpenSsl(&'static CStr, &'static CStr),
    // An error class under OpenSSL, and its message.
    Text(&'static CStr, &'static CStr),
    // A top-level error class, and its message.
    Ruby(&'static CStr, &'static CStr),
    Uninitialized,
    WrongType,
    InUse,
    Exit(RubyExit),
}

impl From<RubyExit> for Fail {
    fn from(exit: RubyExit) -> Self {
        Fail::Exit(exit)
    }
}

const NO_MEMORY: Fail = Fail::Ruby(c"NoMemoryError", c"failed to allocate memory");

fn raise_failure<R>(env: Env, result: Result<R, Fail>) -> RubyResult<R> {
    match result {
        Ok(value) => Ok(value),
        Err(Fail::OpenSsl(path, func)) => fail(env, path, func),
        Err(Fail::Text(path, message)) => raise_text(env, path, message),
        Err(Fail::Ruby(class, message)) => integer_error(env, class, message),
        Err(Fail::Uninitialized) => integer_error(env, c"TypeError", c"uninitialized OpenSSL object"),
        Err(Fail::WrongType) => integer_error(env, c"TypeError", c"wrong OpenSSL object type"),
        Err(Fail::InUse) => raise_text(env, OPENSSL_ERROR, c"OpenSSL object is in use by another thread"),
        Err(Fail::Exit(exit)) => Err(exit),
    }
}

/// Runs `read` with the object's `T`, then raises any failure.
fn with<T: Kind, R>(env: Env, object: Value, read: impl FnOnce(&T) -> Result<R, Fail>) -> RubyResult<R> {
    let result = Guard::acquire(object, false).and_then(|guard| read(guard.get()?));
    raise_failure(env, result)
}

/// Runs `change` with the object's `T`, which no other thread may use meanwhile.
fn with_mut<T: Kind, R>(env: Env, object: Value, change: impl FnOnce(&mut T) -> Result<R, Fail>) -> RubyResult<R> {
    let result = Guard::acquire(object, true).and_then(|mut guard| change(guard.get_mut()?));
    raise_failure(env, result)
}

/// Runs `read` with two objects' values; they may be the same object.
fn with_both<T: Kind, U: Kind, R>(env: Env, a: Value, b: Value, read: impl FnOnce(&T, &U) -> Result<R, Fail>) -> RubyResult<R> {
    let result = Guard::acquire(a, false).and_then(|first| {
        let second = Guard::acquire(b, false)?;
        read(first.get()?, second.get()?)
    });
    raise_failure(env, result)
}

/// Runs `change` with the object's `T` and another object's `U`.
fn with_mut_and<T: Kind, U: Kind, R>(
    env: Env,
    object: Value,
    other: Value,
    change: impl FnOnce(&mut T, &U) -> Result<R, Fail>,
) -> RubyResult<R> {
    let result = Guard::acquire(object, true).and_then(|mut first| {
        let second = Guard::acquire(other, false)?;
        change(first.get_mut()?, second.get()?)
    });
    raise_failure(env, result)
}

// Gives `object` a Slot holding `value`, releasing any previous one.
fn store<T: Kind>(env: Env, object: Value, value: T) -> RubyResult<Value> {
    let pointer = sys::alloc_zeroed(core::mem::size_of::<Slot>()).cast::<Slot>();
    if pointer.is_null() {
        return raise_failure(env, Err(NO_MEMORY));
    }
    // SAFETY: `pointer` is a fresh allocation sized and aligned for a Slot.
    unsafe { pointer.write(Slot { lock: AtomicUsize::new(0), object: value.into_object() }) };
    let previous = native_data(object).cast::<Slot>();
    if !set_native_data(object, pointer.cast(), Some(release_slot)) {
        // SAFETY: `pointer` was never handed out.
        unsafe { release_slot(pointer.cast()) };
        return integer_error(env, c"TypeError", c"not an OpenSSL object");
    }
    if !previous.is_null() {
        // A Slot that another thread still holds is leaked, since freeing it
        // would pull it out from under that thread.
        if let Some(guard) = Guard::try_lock(previous, true) {
            core::mem::forget(guard);
            // SAFETY: `previous` was this object's Slot, and holding its lock
            // for writing means no thread is using it.
            unsafe { release_slot(previous.cast()) };
        }
    }
    Ok(object)
}

fn error_class(env: Env, path: &CStr) -> RubyResult<Value> {
    let openssl = top_level_constant(env, c"OpenSSL")?;
    let path = string_from_c_str(path)?;
    send_with_arguments(env, openssl, c"const_get", &[path])
}

fn raise<T>(env: Env, path: &CStr, message: Value) -> RubyResult<T> {
    let class = error_class(env, path)?;
    raise_message(env, class, message)
}

fn raise_text<T>(env: Env, path: &CStr, message: &CStr) -> RubyResult<T> {
    let message = format_start(message)?;
    raise(env, path, message)
}

// Appends ": reason" for OpenSSL's most recent error, when it has one.
fn with_reason(env: Env, message: Value) -> RubyResult<Value> {
    let Some(reason) = sys::error_reason() else { return Ok(message) };
    let message = send_with_arguments(env, message, c"+", &[format_start(c": ")?])?;
    send_with_arguments(env, message, c"+", &[string_from_c_str(reason)?])
}

// Raises `path` (a constant under OpenSSL) with "func: reason", using the
// reason for OpenSSL's most recent error when it has one.
fn fail<T>(env: Env, path: &CStr, func: &CStr) -> RubyResult<T> {
    let message = with_reason(env, format_start(func)?)?;
    raise(env, path, message)
}

const OPENSSL_ERROR: &CStr = c"OpenSSLError";
const CIPHER_ERROR: &CStr = c"Cipher::CipherError";
const ASN1_ERROR: &CStr = c"ASN1::ASN1Error";
const CERTIFICATE_ERROR: &CStr = c"X509::CertificateError";
const NAME_ERROR: &CStr = c"X509::NameError";
const STORE_ERROR: &CStr = c"X509::StoreError";
const SSL_ERROR: &CStr = c"SSL::SSLError";
const KDF_ERROR: &CStr = c"KDF::KDFError";

fn int(env: Env, value: Value) -> RubyResult<i64> {
    integer_argument(env, value)
}

fn check(ok: bool, path: &'static CStr, func: &'static CStr) -> Result<(), Fail> {
    if ok {
        Ok(())
    } else {
        Err(Fail::OpenSsl(path, func))
    }
}

// A NUL-terminated copy of a String argument.
fn c_text(env: Env, value: Value) -> RubyResult<sys::CText> {
    let text = with_string_bytes(string_argument(env, value)?, sys::CText::copy);
    raise_failure(env, text.ok_or(NO_MEMORY))
}

fn bio_string(bio: &Bio, path: &'static CStr, allow_empty: bool) -> Result<Value, Fail> {
    match bio.contents() {
        Some(bytes) if allow_empty || !bytes.is_empty() => Ok(utf8_string(bytes)?),
        _ => Err(Fail::OpenSsl(path, c"BIO_get_mem_data")),
    }
}

fn memory_bio() -> Result<Bio, Fail> {
    Bio::memory().ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"BIO_new_mem_buf"))
}

fn native_class(env: Env, klass: Value, _: CallArgs) -> RubyResult<Value> {
    native_data_class(env, klass)
}

fn version_text(_: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    string_from_c_str(sys::version_text())
}

fn version_number(_: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    natalie_runtime::ext::box_integer_magnitude(sys::nat_ossl_version_number() as u64, false)
}

fn fixed_length_secure_compare(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let a = string_argument(env, args.get(0))?;
    let b = string_argument(env, args.get(1))?;
    let equal = with_string_bytes(a, |a| with_string_bytes(b, |b| (a.len() == b.len()).then(|| sys::secure_compare(a, b))));
    match equal {
        Some(equal) => Ok(Value::from_bool(equal)),
        None => integer_error(env, c"ArgumentError", c"inputs must be of equal length"),
    }
}

fn random_bytes(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let length = int(env, args.get(0))? as c_int;
    if length < 0 {
        return integer_error(env, c"ArgumentError", c"negative string size (or size too big)");
    }
    let result = sys::Buffer::zeroed(length as usize).ok_or(NO_MEMORY).and_then(|mut buffer| {
        check(sys::random_bytes(buffer.as_mut_slice()), OPENSSL_ERROR, c"RAND_bytes")?;
        Ok(binary_string(buffer.as_slice())?)
    });
    raise_failure(env, result)
}

// Cipher

fn cipher_initialize(env: Env, cipher_object: Value, args: CallArgs) -> RubyResult<Value> {
    let name = c_text(env, args.get(0))?;
    let Some(cipher) = Cipher::by_name(name.as_c_str()) else {
        let message = format_start(c"unsupported cipher algorithm: ")?;
        let message = send_with_arguments(env, message, c"+", &[string_argument(env, args.get(0))?])?;
        let message = send_with_arguments(env, message, c"+", &[format_start(c": unsupported")?])?;
        return raise(env, CIPHER_ERROR, message);
    };
    let ctx = raise_failure(env, CipherCtx::new(cipher).map_err(|func| Fail::OpenSsl(CIPHER_ERROR, func)))?;
    store(env, cipher_object, ctx)
}

fn cipher_block_size(env: Env, cipher: Value, _: CallArgs) -> RubyResult<Value> {
    with(env, cipher, |ctx: &CipherCtx| Ok(Value::from_fixnum(ctx.block_size() as i64)))
}

fn cipher_mode(env: Env, cipher: Value, args: CallArgs) -> RubyResult<Value> {
    let encrypt = args.get(0).is_truthy();
    with_mut(env, cipher, |ctx: &mut CipherCtx| {
        ctx.set_encrypt(encrypt);
        Ok(cipher)
    })
}

fn cipher_final(env: Env, cipher: Value, _: CallArgs) -> RubyResult<Value> {
    with_mut(env, cipher, |ctx: &mut CipherCtx| {
        let mut buffer = [0u8; sys::MAX_BLOCK_LENGTH];
        let size = ctx.finish(&mut buffer).ok_or(Fail::OpenSsl(CIPHER_ERROR, c"EVP_CipherFinal_ex"))?;
        Ok(binary_string(buffer.get(..size).unwrap_or(&[]))?)
    })
}

// [value, key] sets the IV (or the key, when `key` is true) after checking
// its length.
fn cipher_set_secret(env: Env, cipher: Value, args: CallArgs) -> RubyResult<Value> {
    let value = string_argument(env, args.get(0))?;
    let key = args.get(1).is_truthy();
    let expected = with(env, cipher, |ctx: &CipherCtx| Ok(ctx.secret_length(key)))?;
    if with_string_bytes(value, <[u8]>::len) != expected as usize {
        let message = format_start(if key { c"key must be " } else { c"iv must be " })?;
        let count = send_with_arguments(env, Value::from_fixnum(expected as i64), c"to_s", &[])?;
        let message = send_with_arguments(env, message, c"+", &[count])?;
        let message = send_with_arguments(env, message, c"+", &[format_start(c" bytes")?])?;
        let error = top_level_constant(env, c"ArgumentError")?;
        return raise_message(env, error, message);
    }
    with_mut(env, cipher, |ctx: &mut CipherCtx| {
        let ok = with_string_bytes(value, |bytes| ctx.set_secret(bytes, key));
        check(ok, CIPHER_ERROR, c"EVP_CipherInit_ex")
    })?;
    Ok(value)
}

fn cipher_lengths(env: Env, cipher: Value, _: CallArgs) -> RubyResult<Value> {
    let (key, iv) = with(env, cipher, |ctx: &CipherCtx| Ok((ctx.secret_length(true), ctx.secret_length(false))))?;
    new_array(&[Value::from_fixnum(key as i64), Value::from_fixnum(iv as i64)])
}

fn cipher_update(env: Env, cipher: Value, args: CallArgs) -> RubyResult<Value> {
    let data = string_argument(env, args.get(0))?;
    with_mut(env, cipher, |ctx: &mut CipherCtx| {
        let block_size = ctx.block_size().max(0) as usize;
        let (buffer, size) = with_string_bytes(data, |bytes| {
            let mut buffer = sys::Buffer::zeroed(bytes.len().wrapping_add(block_size)).ok_or(NO_MEMORY)?;
            let size = ctx.update(bytes, buffer.as_mut_slice()).ok_or(Fail::OpenSsl(CIPHER_ERROR, c"EVP_CipherUpdate"))?;
            Ok::<_, Fail>((buffer, size))
        })?;
        Ok(binary_string(buffer.as_slice().get(..size).unwrap_or(&[]))?)
    })
}

fn cipher_names(env: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    let text = Bio::cipher_names().ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"BIO_new")).and_then(|bio| bio_string(&bio, OPENSSL_ERROR, true));
    let text = raise_failure(env, text)?;
    send_with_arguments(env, text, c"split", &[format_start(c"\n")?])
}

// Digest

fn digest_by_name(env: Env, name: Value) -> RubyResult<Md> {
    let text = c_text(env, name)?;
    match Md::by_name(text.as_c_str()) {
        Some(md) => Ok(md),
        None => {
            let message = format_start(c"Unsupported digest algorithm (")?;
            let message = send_with_arguments(env, message, c"+", &[string_argument(env, name)?])?;
            let message = send_with_arguments(env, message, c"+", &[format_start(c").: unknown object name")?])?;
            let error = top_level_constant(env, c"RuntimeError")?;
            raise_message(env, error, message)
        }
    }
}

// [name] => the name, converted to a String.
fn digest_initialize(env: Env, digest: Value, args: CallArgs) -> RubyResult<Value> {
    let name = string_argument(env, args.get(0))?;
    let md = digest_by_name(env, name)?;
    let ctx = MdCtx::new().and_then(|mut ctx| ctx.init(md).then_some(ctx));
    let ctx = raise_failure(env, ctx.ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"EVP_DigestInit_ex")))?;
    store(env, digest, ctx)?;
    Ok(name)
}

fn digest_update(env: Env, digest: Value, args: CallArgs) -> RubyResult<Value> {
    let data = string_argument(env, args.get(0))?;
    with_mut(env, digest, |ctx: &mut MdCtx| check(with_string_bytes(data, |bytes| ctx.update(bytes)), OPENSSL_ERROR, c"EVP_DigestUpdate"))?;
    Ok(digest)
}

fn digest_reset(env: Env, digest: Value, args: CallArgs) -> RubyResult<Value> {
    let md = digest_by_name(env, args.get(0))?;
    with_mut(env, digest, |ctx: &mut MdCtx| {
        check(ctx.reset(), OPENSSL_ERROR, c"EVP_MD_CTX_reset")?;
        check(ctx.init(md), OPENSSL_ERROR, c"EVP_DigestInit_ex")
    })?;
    Ok(digest)
}

// The digest of what has been added so far, leaving the context as it is.
fn digest_value(env: Env, digest: Value, _: CallArgs) -> RubyResult<Value> {
    with(env, digest, |ctx: &MdCtx| {
        let mut copy = MdCtx::new().ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"EVP_MD_CTX_new"))?;
        check(copy.copy_from(ctx), OPENSSL_ERROR, c"EVP_MD_CTX_copy_ex")?;
        let mut buffer = [0u8; sys::MAX_MD_SIZE];
        let length = copy.finish(&mut buffer).ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"EVP_DigestFinal_ex"))?;
        drop(copy);
        Ok(binary_string(buffer.get(..length).unwrap_or(&[]))?)
    })
}

fn digest_lengths(env: Env, digest: Value, _: CallArgs) -> RubyResult<Value> {
    let (size, block) = with(env, digest, |ctx: &MdCtx| Ok((ctx.size(), ctx.block_size())))?;
    new_array(&[Value::from_fixnum(size as i64), Value::from_fixnum(block as i64)])
}

fn hmac(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let md = digest_by_name(env, args.get(0))?;
    let key = string_argument(env, args.get(1))?;
    let data = string_argument(env, args.get(2))?;
    let mut buffer = [0u8; sys::MAX_MD_SIZE];
    let size = with_string_bytes(key, |key| with_string_bytes(data, |data| sys::hmac(md, key, data, &mut buffer)));
    let size = raise_failure(env, size.ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"HMAC")))?;
    binary_string(buffer.get(..size).unwrap_or(&[]))
}

// [pass, salt, iterations, length, digest name]
fn pbkdf2_hmac(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let pass = string_argument(env, args.get(0))?;
    let salt = string_argument(env, args.get(1))?;
    let iterations = int(env, args.get(2))? as c_int;
    let length = int(env, args.get(3))?.max(0) as usize;
    let md = digest_by_name(env, args.get(4))?;
    let mut buffer = raise_failure(env, sys::Buffer::zeroed(length).ok_or(NO_MEMORY))?;
    let output = buffer.as_mut_slice();
    let ok = with_string_copy(pass, |pass| with_string_copy(salt, |salt| sys::pbkdf2_hmac(pass, salt, iterations, md, output)));
    if !ok {
        return fail(env, KDF_ERROR, c"PKCS5_PBKDF2_HMAC");
    }
    binary_string(buffer.as_slice())
}

// [pass, salt, N, r, p, length]
fn scrypt(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let pass = string_argument(env, args.get(0))?;
    let salt = string_argument(env, args.get(1))?;
    let (n, r, p) = (int(env, args.get(2))? as u64, int(env, args.get(3))? as u64, int(env, args.get(4))? as u64);
    let length = int(env, args.get(5))?;
    if !(0..1 << 62).contains(&length) {
        return integer_error(env, c"ArgumentError", c"negative string size (or size too big)");
    }
    let mut buffer = raise_failure(env, sys::Buffer::zeroed(length as usize).ok_or(NO_MEMORY))?;
    let result = with_string_copy(pass, |pass| with_string_copy(salt, |salt| sys::scrypt(pass, salt, n, r, p, buffer.as_mut_slice())));
    match result {
        Ok(length) => binary_string(buffer.as_slice().get(..length).unwrap_or(&[])),
        Err(failed) => {
            let message = with_reason(env, string_from_c_str(failed)?)?;
            raise(env, KDF_ERROR, message)
        }
    }
}

// BN

fn new_bn(env: Env) -> RubyResult<Bn> {
    raise_failure(env, Bn::new().ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"BN_secure_new")))
}

// [decimal String or BN] sets the receiver's value.
fn bn_initialize(env: Env, bn_object: Value, args: CallArgs) -> RubyResult<Value> {
    let mut bn = new_bn(env)?;
    let source = args.get(0);
    if !native_data(source).is_null() {
        with(env, source, |from: &Bn| check(bn.copy_from(from), OPENSSL_ERROR, c"BN_copy"))?;
    } else {
        let text = c_text(env, source)?;
        raise_failure(env, check(bn.set_decimal(text.as_c_str()), OPENSSL_ERROR, c"BN_dec2bn"))?;
    }
    store(env, bn_object, bn)
}

fn bn_cmp(env: Env, bn: Value, args: CallArgs) -> RubyResult<Value> {
    with_both(env, bn, args.get(0), |a: &Bn, b: &Bn| Ok(Value::from_fixnum(a.cmp(b) as i64)))
}

fn bn_to_s(env: Env, bn: Value, _: CallArgs) -> RubyResult<Value> {
    with(env, bn, |bn: &Bn| {
        let text = bn.to_decimal().ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"BN_bn2dec"))?;
        Ok(string_from_c_str(text.as_c_str())?)
    })
}

// PKey

fn rsa_from_pem(env: Env, pkey_object: Value, args: CallArgs) -> RubyResult<Value> {
    let pem = string_argument(env, args.get(0))?;
    let pkey = with_string_bytes(pem, PKey::from_public_pem);
    let pkey = raise_failure(env, pkey.map_err(|func| Fail::OpenSsl(OPENSSL_ERROR, func)))?;
    store(env, pkey_object, pkey)
}

fn rsa_generate(env: Env, pkey_object: Value, args: CallArgs) -> RubyResult<Value> {
    let bits = int(env, args.get(0))? as c_uint;
    let pkey = raise_failure(env, PKey::generate_rsa(bits).ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"EVP_PKEY_new")))?;
    store(env, pkey_object, pkey)
}

fn pkey_private(env: Env, pkey: Value, _: CallArgs) -> RubyResult<Value> {
    with(env, pkey, |pkey: &PKey| Ok(Value::from_bool(pkey.is_private())))
}

// [private] => the key as PEM: the private key when `private` is true,
// otherwise the public key.
fn pkey_pem(env: Env, pkey: Value, args: CallArgs) -> RubyResult<Value> {
    let private = args.get(0).is_truthy();
    with(env, pkey, |key: &PKey| {
        let mut bio = memory_bio()?;
        key.write_pem(&mut bio, private);
        bio_string(&bio, OPENSSL_ERROR, false)
    })
}

// X509::Certificate

fn certificate_initialize(env: Env, certificate: Value, _: CallArgs) -> RubyResult<Value> {
    let x509 = raise_failure(env, X509::new().ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"X509_new")))?;
    store(env, certificate, x509)
}

// [name object, subject] stores a copy of the certificate's subject (or
// issuer) in a newly allocated X509::Name.
fn certificate_name(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    let subject = args.get(1).is_truthy();
    let name = with(env, certificate, |x509: &X509| x509.name(subject).map_err(|func| Fail::OpenSsl(OPENSSL_ERROR, func)))?;
    store(env, args.get(0), name)
}

fn certificate_set_name(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    let subject = args.get(1).is_truthy();
    with_mut_and(env, certificate, args.get(0), |x509: &mut X509, name: &Name| {
        check(x509.set_name(name, subject), OPENSSL_ERROR, if subject { c"X509_set_subject_name" } else { c"X509_set_issuer_name" })
    })?;
    Ok(args.get(0))
}

// [after] => seconds since the epoch for notAfter (or notBefore).
fn certificate_time(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    let after = args.get(0).is_truthy();
    with(env, certificate, |x509: &X509| match x509.time(after) {
        Ok(seconds) => Ok(Value::from_fixnum(seconds)),
        Err(sys::TimeError::Missing) => {
            Err(Fail::OpenSsl(OPENSSL_ERROR, if after { c"X509_get0_notAfter" } else { c"X509_get0_notBefore" }))
        }
        Err(sys::TimeError::Unconvertible) => Err(Fail::OpenSsl(ASN1_ERROR, c"ASN1_TIME_to_tm")),
    })
}

fn certificate_set_time(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    let seconds = int(env, args.get(0))?;
    let after = args.get(1).is_truthy();
    with_mut(env, certificate, |x509: &mut X509| x509.set_time(seconds, after).map_err(|func| Fail::OpenSsl(OPENSSL_ERROR, func)))?;
    Ok(Value::NIL)
}

// [pkey object] stores the certificate's public key in a newly allocated
// PKey::RSA.
fn certificate_public_key(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    let copy = with(env, certificate, |x509: &X509| {
        let pkey = x509.public_key().ok_or(Fail::OpenSsl(CERTIFICATE_ERROR, c"X509_get_pubkey"))?;
        if !pkey.is_rsa() {
            return Err(Fail::Ruby(c"NotImplementedError", c"No support for used key type"));
        }
        pkey.dup().ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"X509_PKEY_dup"))
    })?;
    store(env, args.get(0), copy)
}

fn certificate_set_public_key(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    with_mut_and(env, certificate, args.get(0), |x509: &mut X509, pkey: &PKey| {
        check(x509.set_public_key(pkey), OPENSSL_ERROR, c"X509_set_pubkey")
    })?;
    Ok(args.get(0))
}

// [bn object] stores the serial number in a newly allocated BN.
fn certificate_serial(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    let bn = with(env, certificate, |x509: &X509| {
        let mut bn = Bn::new().ok_or(Fail::OpenSsl(OPENSSL_ERROR, c"BN_secure_new"))?;
        check(x509.serial_into(&mut bn), OPENSSL_ERROR, c"ASN1_INTEGER_to_BN")?;
        Ok(bn)
    })?;
    store(env, args.get(0), bn)
}

fn certificate_set_serial(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    with_mut_and(env, certificate, args.get(0), |x509: &mut X509, bn: &Bn| {
        x509.set_serial(bn).map_err(|func| Fail::OpenSsl(OPENSSL_ERROR, func))
    })?;
    Ok(args.get(0))
}

// [pkey, digest name]
fn certificate_sign(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    let md = digest_by_name(env, args.get(1))?;
    with_mut_and(env, certificate, args.get(0), |x509: &mut X509, pkey: &PKey| {
        if x509.sign(pkey, md) {
            return Ok(());
        }
        sys::nat_ossl_clear_error();
        Err(Fail::Text(CERTIFICATE_ERROR, c"X509_sign: internal error"))
    })?;
    Ok(certificate)
}

fn certificate_version(env: Env, certificate: Value, _: CallArgs) -> RubyResult<Value> {
    with(env, certificate, |x509: &X509| Ok(Value::from_fixnum(x509.version() as i64)))
}

fn certificate_set_version(env: Env, certificate: Value, args: CallArgs) -> RubyResult<Value> {
    let version = int(env, args.get(0))?;
    if version < 0 {
        return raise_text(env, CERTIFICATE_ERROR, c"version must be >= 0!");
    }
    with_mut(env, certificate, |x509: &mut X509| check(x509.set_version(version as c_long), OPENSSL_ERROR, c"X509_set_version"))?;
    Ok(args.get(0))
}

// X509::Name

fn name_initialize(env: Env, name: Value, _: CallArgs) -> RubyResult<Value> {
    let handle = raise_failure(env, Name::new().ok_or(Fail::OpenSsl(NAME_ERROR, c"X509_NAME_new")))?;
    store(env, name, handle)
}

// [oid, value, type, loc, set]
fn name_add_entry(env: Env, name: Value, args: CallArgs) -> RubyResult<Value> {
    let oid = c_text(env, args.get(0))?;
    let value = string_argument(env, args.get(1))?;
    let kind = int(env, args.get(2))? as c_int;
    let loc = int(env, args.get(3))? as c_int;
    let set = int(env, args.get(4))? as c_int;
    with_mut(env, name, |handle: &mut Name| {
        let ok = with_string_bytes(value, |bytes| handle.add_entry(oid.as_c_str(), kind, bytes, loc, set));
        check(ok, NAME_ERROR, c"X509_NAME_add_entry_by_txt")
    })?;
    Ok(name)
}

fn name_to_a(env: Env, name: Value, _: CallArgs) -> RubyResult<Value> {
    let result = new_array(&[])?;
    with(env, name, |handle: &Name| {
        let count = handle.entry_count();
        let mut index = 0;
        while index < count {
            let entry = handle.entry(index).map_err(|func| Fail::OpenSsl(NAME_ERROR, func))?;
            let item = new_array(&[string_from_c_str(entry.short_name)?, utf8_string(entry.data)?, Value::from_fixnum(entry.kind as i64)])?;
            send_with_arguments(env, result, c"<<", &[item])?;
            index = index.wrapping_add(1);
        }
        Ok(())
    })?;
    Ok(result)
}

fn name_to_s(env: Env, name: Value, args: CallArgs) -> RubyResult<Value> {
    if args.get(0).is_nil() {
        return with(env, name, |handle: &Name| {
            let text = handle.oneline().ok_or(Fail::OpenSsl(NAME_ERROR, c"X509_NAME_oneline"))?;
            Ok(utf8_string(text.as_c_str().to_bytes())?)
        });
    }
    let flags = int(env, args.get(0))? as c_ulong;
    with(env, name, |handle: &Name| {
        let mut bio = memory_bio()?;
        check(handle.print(&mut bio, flags), NAME_ERROR, c"X509_NAME_print_ex")?;
        bio_string(&bio, NAME_ERROR, true)
    })
}

fn name_cmp(env: Env, name: Value, args: CallArgs) -> RubyResult<Value> {
    with_both(env, name, args.get(0), |a: &Name, b: &Name| Ok(Value::from_fixnum(a.cmp(b) as i64)))
}

// X509::Store

fn store_initialize(env: Env, store_object: Value, _: CallArgs) -> RubyResult<Value> {
    let handle = raise_failure(env, Store::new().ok_or(Fail::OpenSsl(STORE_ERROR, c"X509_STORE_new")))?;
    store(env, store_object, handle)
}

fn store_add_cert(env: Env, store_object: Value, args: CallArgs) -> RubyResult<Value> {
    with_mut_and(env, store_object, args.get(0), |handle: &mut Store, x509: &X509| {
        check(handle.add_cert(x509), STORE_ERROR, c"X509_STORE_add_cert")
    })?;
    Ok(store_object)
}

fn store_set_default_paths(env: Env, store_object: Value, _: CallArgs) -> RubyResult<Value> {
    with_mut(env, store_object, |handle: &mut Store| check(handle.set_default_paths(), STORE_ERROR, c"X509_STORE_set_default_paths"))?;
    Ok(Value::NIL)
}

// [certificate] => [verified, error code, error string]
fn store_verify(env: Env, store_object: Value, args: CallArgs) -> RubyResult<Value> {
    let (verified, error) = with_both(env, store_object, args.get(0), |handle: &Store, x509: &X509| {
        handle.verify(x509).ok_or(Fail::OpenSsl(STORE_ERROR, c"X509_STORE_CTX_new"))
    })?;
    let text = binary_string(sys::verify_error_string(error).to_bytes())?;
    new_array(&[Value::from_bool(verified), Value::from_fixnum(error as i64), text])
}

// SSL::SSLContext

// [context] gives an SSLContext its SSL_CTX, unless it already has one.
fn context_initialize(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let context = args.get(0);
    if !native_data(context).is_null() {
        return Ok(context);
    }
    let ctx = raise_failure(env, SslCtx::new().ok_or(Fail::OpenSsl(SSL_ERROR, c"SSL_CTX_new")))?;
    store(env, context, ctx)
}

// [version, max]
fn context_set_version(env: Env, context: Value, args: CallArgs) -> RubyResult<Value> {
    let version = int(env, args.get(0))? as c_int;
    let max = args.get(1).is_truthy();
    with_mut(env, context, |ctx: &mut SslCtx| {
        let func = if max { c"SSL_CTX_set_max_proto_version" } else { c"SSL_CTX_set_min_proto_version" };
        check(ctx.set_proto_version(max, version), SSL_ERROR, func)
    })?;
    Ok(Value::NIL)
}

fn context_options(env: Env, context: Value, _: CallArgs) -> RubyResult<Value> {
    let options = with(env, context, |ctx: &SslCtx| Ok(ctx.options()))?;
    natalie_runtime::ext::box_integer_magnitude(options, false)
}

// [high, low] sets the options from two 32-bit halves, or SSL_OP_ALL when
// high is nil.
fn context_set_options(env: Env, context: Value, args: CallArgs) -> RubyResult<Value> {
    let options = if args.get(0).is_nil() {
        sys::nat_ossl_ssl_op_all()
    } else {
        ((int(env, args.get(0))? as u64) << 32) | (int(env, args.get(1))? as u64 & 0xffff_ffff)
    };
    with_mut(env, context, |ctx: &mut SslCtx| {
        let result = ctx.set_options(options);
        if result != options {
            ctx.clear_options(result & !options);
        }
        Ok(())
    })?;
    Ok(Value::NIL)
}

fn context_security_level(env: Env, context: Value, _: CallArgs) -> RubyResult<Value> {
    with(env, context, |ctx: &SslCtx| Ok(Value::from_fixnum(ctx.security_level() as i64)))
}

fn context_set_security_level(env: Env, context: Value, args: CallArgs) -> RubyResult<Value> {
    let level = int(env, args.get(0))? as c_int;
    with_mut(env, context, |ctx: &mut SslCtx| {
        ctx.set_security_level(level);
        Ok(())
    })?;
    Ok(Value::NIL)
}

fn context_session_cache_mode(env: Env, context: Value, _: CallArgs) -> RubyResult<Value> {
    with(env, context, |ctx: &SslCtx| Ok(Value::from_fixnum(ctx.session_cache_mode() as i64)))
}

fn context_set_session_cache_mode(env: Env, context: Value, args: CallArgs) -> RubyResult<Value> {
    let mode = int(env, args.get(0))? as c_long;
    with_mut(env, context, |ctx: &mut SslCtx| {
        ctx.set_session_cache_mode(mode);
        Ok(())
    })?;
    Ok(Value::NIL)
}

// [verify mode or nil, store or nil]
fn context_setup(env: Env, context: Value, args: CallArgs) -> RubyResult<Value> {
    let mode = if args.get(0).is_nil() { sys::nat_ossl_ssl_verify_none() } else { int(env, args.get(0))? as c_int };
    with_mut(env, context, |ctx: &mut SslCtx| {
        ctx.set_verify(mode);
        Ok(())
    })?;
    if !args.get(1).is_nil() {
        with_mut_and(env, context, args.get(1), |ctx: &mut SslCtx, store: &Store| {
            ctx.set_cert_store(store);
            Ok(())
        })?;
    }
    Ok(Value::NIL)
}

// SSL::SSLSocket

fn socket_initialize(env: Env, socket: Value, args: CallArgs) -> RubyResult<Value> {
    let ssl = with(env, args.get(0), |ctx: &SslCtx| Ssl::new(ctx).ok_or(Fail::OpenSsl(SSL_ERROR, c"SSL_new")))?;
    store(env, socket, ssl)
}

fn socket_close(env: Env, socket: Value, _: CallArgs) -> RubyResult<Value> {
    with_mut(env, socket, |ssl: &mut Ssl| {
        ssl.shutdown();
        Ok(())
    })?;
    Ok(socket)
}

// [fd, hostname to verify or nil]
fn socket_connect(env: Env, socket: Value, args: CallArgs) -> RubyResult<Value> {
    let fd = int(env, args.get(0))? as c_int;
    let hostname = if args.get(1).is_nil() { None } else { Some(c_text(env, args.get(1))?) };
    with_mut(env, socket, |ssl: &mut Ssl| {
        if let Some(hostname) = &hostname {
            check(ssl.set_host(hostname.as_c_str()), SSL_ERROR, c"SSL_set1_host")?;
        }
        check(ssl.set_fd(fd), SSL_ERROR, c"SSL_set_fd")
    })?;
    loop {
        match with_mut(env, socket, |ssl: &mut Ssl| Ok(ssl.connect()))? {
            Io::Done(_) => return Ok(socket),
            Io::Want(events) => sys::wait(fd, events),
            Io::Closed | Io::Failed => return fail(env, SSL_ERROR, c"SSL_connect"),
        }
    }
}

// [hostname or nil] => the hostname, converted to a String.
fn socket_set_hostname(env: Env, socket: Value, args: CallArgs) -> RubyResult<Value> {
    let hostname = if args.get(0).is_nil() { Value::NIL } else { string_argument(env, args.get(0))? };
    let text = if hostname.is_nil() { None } else { Some(c_text(env, hostname)?) };
    with_mut(env, socket, |ssl: &mut Ssl| {
        check(ssl.set_hostname(text.as_ref().map(sys::CText::as_c_str)), SSL_ERROR, c"SSL_set_tlsext_host_name")
    })?;
    Ok(hostname)
}

// [size or nil] => up to `size` bytes, or everything until the connection
// closes when no size is given.
fn socket_read(env: Env, socket: Value, args: CallArgs) -> RubyResult<Value> {
    let has_size = !args.get(0).is_nil();
    let size = if has_size { int(env, args.get(0))?.max(0) as usize } else { 1024 };
    let result = utf8_string(&[])?;
    let mut buffer = raise_failure(env, sys::Buffer::zeroed(size).ok_or(NO_MEMORY))?;
    // The lock is held for one read attempt at a time, so another thread can
    // write while this one waits for data.
    loop {
        let (io, fd) = with_mut(env, socket, |ssl: &mut Ssl| Ok((ssl.read(buffer.as_mut_slice()), ssl.fd())))?;
        match io {
            Io::Done(count) => {
                let chunk = binary_string(buffer.as_slice().get(..count).unwrap_or(&[]))?;
                send_with_arguments(env, result, c"<<", &[chunk])?;
                if has_size {
                    break;
                }
            }
            Io::Want(events) => sys::wait(fd, events),
            Io::Closed | Io::Failed => break,
        }
    }
    Ok(result)
}

fn socket_write(env: Env, socket: Value, args: CallArgs) -> RubyResult<Value> {
    let data = string_argument(env, args.get(0))?;
    with_string_copy(data, |bytes| loop {
        match with_mut(env, socket, |ssl: &mut Ssl| Ok((ssl.write(bytes), ssl.fd())))? {
            (Io::Done(count), _) => return Ok(Value::from_fixnum(count as i64)),
            (Io::Closed, _) => return Ok(Value::from_fixnum(0)),
            (Io::Want(events), fd) => sys::wait(fd, events),
            (Io::Failed, _) => return fail(env, SSL_ERROR, c"SSL_write"),
        }
    })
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
