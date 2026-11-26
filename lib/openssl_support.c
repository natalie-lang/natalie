// Wrappers for the OpenSSL calls lib/openssl.rs makes that are macros, take
// structs, or use callbacks.

#include <openssl/asn1.h>
#include <openssl/bio.h>
#include <openssl/core_names.h>
#include <openssl/crypto.h>
#include <openssl/err.h>
#include <openssl/evp.h>
#include <openssl/kdf.h>
#include <openssl/objects.h>
#include <openssl/opensslv.h>
#include <openssl/ssl.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

const char *nat_ossl_error_reason(void) {
    return ERR_reason_error_string(ERR_get_error());
}

void nat_ossl_clear_error(void) {
    ERR_get_error();
}

const char *nat_ossl_version_text(void) {
    return OPENSSL_VERSION_TEXT;
}

unsigned long nat_ossl_version_number(void) {
    return OPENSSL_VERSION_NUMBER;
}

void nat_ossl_free(void *pointer) {
    OPENSSL_free(pointer);
}

int nat_ossl_cipher_block_size(EVP_CIPHER_CTX *ctx) {
    return EVP_CIPHER_CTX_block_size(ctx);
}

int nat_ossl_cipher_iv_length(EVP_CIPHER_CTX *ctx) {
    return EVP_CIPHER_iv_length(EVP_CIPHER_CTX_cipher(ctx));
}

int nat_ossl_cipher_key_length(EVP_CIPHER_CTX *ctx) {
    return EVP_CIPHER_key_length(EVP_CIPHER_CTX_cipher(ctx));
}

static void add_cipher_name(const OBJ_NAME *name, void *arg) {
    BIO *bio = arg;
    BIO_puts(bio, name->name);
    BIO_puts(bio, "\n");
}

// Writes the cipher names, one per line, to a memory BIO the caller frees.
BIO *nat_ossl_cipher_names(void) {
    BIO *bio = BIO_new(BIO_s_mem());
    if (bio)
        OBJ_NAME_do_all_sorted(OBJ_NAME_TYPE_CIPHER_METH, add_cipher_name, bio);
    return bio;
}

int nat_ossl_md_size(EVP_MD_CTX *ctx) {
    return EVP_MD_CTX_size(ctx);
}

int nat_ossl_md_block_size(EVP_MD_CTX *ctx) {
    return EVP_MD_CTX_block_size(ctx);
}

int nat_ossl_max_md_size(void) {
    return EVP_MAX_MD_SIZE;
}

long nat_ossl_bio_contents(BIO *bio, char **data) {
    return BIO_get_mem_data(bio, data);
}

SSL_CTX *nat_ossl_ssl_ctx_new(void) {
    SSL_CTX *ctx = SSL_CTX_new(TLS_method());
    if (ctx)
        SSL_CTX_set_options(ctx, SSL_OP_NO_COMPRESSION | SSL_OP_ENABLE_MIDDLEBOX_COMPAT);
    return ctx;
}

int nat_ossl_ssl_ctx_set_proto_version(SSL_CTX *ctx, int max, int version) {
    return max ? SSL_CTX_set_max_proto_version(ctx, version) : SSL_CTX_set_min_proto_version(ctx, version);
}

long nat_ossl_ssl_ctx_session_cache_mode(SSL_CTX *ctx) {
    return SSL_CTX_get_session_cache_mode(ctx);
}

void nat_ossl_ssl_ctx_set_session_cache_mode(SSL_CTX *ctx, long mode) {
    SSL_CTX_set_session_cache_mode(ctx, mode);
}

unsigned long long nat_ossl_ssl_op_all(void) {
    return SSL_OP_ALL;
}

int nat_ossl_ssl_verify_none(void) {
    return SSL_VERIFY_NONE;
}

int nat_ossl_ssl_set_hostname(SSL *ssl, const char *hostname) {
    return SSL_set_tlsext_host_name(ssl, hostname);
}

EVP_PKEY *nat_ossl_rsa_generate(unsigned int bits) {
    return EVP_RSA_gen(bits);
}

int nat_ossl_pkey_is_rsa(EVP_PKEY *pkey) {
    return EVP_PKEY_is_a(pkey, "RSA");
}

int nat_ossl_pkey_is_private(EVP_PKEY *pkey) {
    BIGNUM *d = NULL;
    if (!EVP_PKEY_get_bn_param(pkey, OSSL_PKEY_PARAM_RSA_D, &d))
        return 0;
    BN_clear_free(d);
    return 1;
}

// Seconds since the epoch for an ASN1_TIME, read as local time like
// mktime(). Returns 0 when the time can't be converted.
int nat_ossl_asn1_time_epoch(const ASN1_TIME *time, long long *seconds) {
    struct tm tm;
    if (!ASN1_TIME_to_tm(time, &tm))
        return 0;
    *seconds = (long long)mktime(&tm);
    return 1;
}

// Derives a scrypt key. Returns NULL, or the name of the step that failed.
const char *nat_ossl_scrypt(const char *pass, size_t pass_length, const unsigned char *salt, size_t salt_length,
    unsigned long long n, unsigned long long r, unsigned long long p, unsigned char *out, size_t *out_length) {
    EVP_PKEY_CTX *ctx = EVP_PKEY_CTX_new_id(EVP_PKEY_SCRYPT, NULL);
    const char *failed = NULL;
    if (!ctx || EVP_PKEY_derive_init(ctx) <= 0)
        failed = "EVP_PKEY_derive_init";
    else if (EVP_PKEY_CTX_set1_pbe_pass(ctx, pass, (int)pass_length) <= 0
        || EVP_PKEY_CTX_set1_scrypt_salt(ctx, salt, (int)salt_length) <= 0
        || EVP_PKEY_CTX_set_scrypt_N(ctx, n) <= 0
        || EVP_PKEY_CTX_set_scrypt_r(ctx, r) <= 0
        || EVP_PKEY_CTX_set_scrypt_p(ctx, p) <= 0
        || EVP_PKEY_derive(ctx, out, out_length) <= 0)
        failed = "EVP_PBE_scrypt";
    EVP_PKEY_CTX_free(ctx);
    return failed;
}
