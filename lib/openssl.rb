require 'natalie/inline'
require 'openssl_support.c'
require 'openssl.rs'

__c_include__ '<openssl/asn1.h>'
__c_include__ '<openssl/bn.h>'
__c_include__ '<openssl/core_names.h>'
__c_include__ '<openssl/crypto.h>'
__c_include__ '<openssl/err.h>'
__c_include__ '<openssl/evp.h>'
__c_include__ '<openssl/hmac.h>'
__c_include__ '<openssl/kdf.h>'
__c_include__ '<openssl/rand.h>'
__c_include__ '<openssl/ssl.h>'
__c_include__ '<openssl/x509.h>'

__ld_flags__ '-lcrypto'
__ld_flags__ '-lssl'

# We have some circular dependencies here: our digest implementations are simply aliases to OpenSSL::Digest classes,
# but OpenSSL::Digest depends on ::Digest::Instance. So define this one in openssl.rb instead of digest.rb.
module Digest
  module Instance
    def update(_)
      raise "#{self} does not implement update()"
    end
    alias << update

    def new
      OpenSSL::Digest.new(name)
    end

    def ==(other)
      other = other.to_str if !other.is_a?(String) && other.respond_to?(:to_str)
      other = other.hexdigest if other.is_a?(self.class)
      hexdigest == other
    end

    def length
      digest_length
    end

    def size
      digest_length
    end

    def digest!(...)
      digest(...).tap { reset }
    end

    def hexdigest!(...)
      hexdigest(...).tap { reset }
    end

    def inspect
      return super if method(:update).owner == ::Digest::Instance
      "#<#{self.class}: #{hexdigest}>"
    end

    def to_s
      return super if method(:update).owner == ::Digest::Instance
      hexdigest
    end

    def self.included(klass)
      klass.define_singleton_method(:file) do |file, *args|
        file = file.to_str if !file.is_a?(String) && file.respond_to?(:to_str)
        raise TypeError, 'TODO' unless file.is_a?(String)
        new(*args, File.read(file))
      end
    end
  end
end

module OpenSSL
  class OpenSSLError < StandardError
  end

  OPENSSL_VERSION = __rust_call__('nat_rust_openssl_version_text')
  OPENSSL_VERSION_NUMBER = __rust_call__('nat_rust_openssl_version_number')
  VERSION = [28, 20, 12].map { |shift| (OPENSSL_VERSION_NUMBER >> shift) & 0xff }.join('.')

  def self.fixed_length_secure_compare(a, b)
    __rust_call__('nat_rust_openssl_fixed_length_secure_compare', a, b)
  end

  def self.secure_compare(a, b)
    sha1_a = Digest.digest('SHA1', a)
    sha1_b = Digest.digest('SHA1', b)
    fixed_length_secure_compare(sha1_a, sha1_b) && a == b
  end

  module ASN1
    class ASN1Error < OpenSSLError
    end

    __constant__('EOC', 'int', 'V_ASN1_EOC')
    __constant__('BOOLEAN', 'int', 'V_ASN1_BOOLEAN')
    __constant__('INTEGER', 'int', 'V_ASN1_INTEGER')
    __constant__('BIT_STRING', 'int', 'V_ASN1_BIT_STRING')
    __constant__('OCTET_STRING', 'int', 'V_ASN1_OCTET_STRING')
    __constant__('NULL', 'int', 'V_ASN1_NULL')
    __constant__('OBJECT', 'int', 'V_ASN1_OBJECT')
    __constant__('OBJECT_DESCRIPTOR', 'int', 'V_ASN1_OBJECT_DESCRIPTOR')
    __constant__('EXTERNAL', 'int', 'V_ASN1_EXTERNAL')
    __constant__('REAL', 'int', 'V_ASN1_REAL')
    __constant__('ENUMERATED', 'int', 'V_ASN1_ENUMERATED')
    __constant__('UTF8STRING', 'int', 'V_ASN1_UTF8STRING')
    __constant__('SEQUENCE', 'int', 'V_ASN1_SEQUENCE')
    __constant__('SET', 'int', 'V_ASN1_SET')
    __constant__('NUMERICSTRING', 'int', 'V_ASN1_NUMERICSTRING')
    __constant__('PRINTABLESTRING', 'int', 'V_ASN1_PRINTABLESTRING')
    __constant__('T61STRING', 'int', 'V_ASN1_T61STRING')
    __constant__('VIDEOTEXSTRING', 'int', 'V_ASN1_VIDEOTEXSTRING')
    __constant__('IA5STRING', 'int', 'V_ASN1_IA5STRING')
    __constant__('UTCTIME', 'int', 'V_ASN1_UTCTIME')
    __constant__('GENERALIZEDTIME', 'int', 'V_ASN1_GENERALIZEDTIME')
    __constant__('GRAPHICSTRING', 'int', 'V_ASN1_GRAPHICSTRING')
    __constant__('ISO64STRING', 'int', 'V_ASN1_ISO64STRING')
    __constant__('GENERALSTRING', 'int', 'V_ASN1_GENERALSTRING')
    __constant__('UNIVERSALSTRING', 'int', 'V_ASN1_UNIVERSALSTRING')
    __constant__('BMPSTRING', 'int', 'V_ASN1_BMPSTRING')
  end

  class BN
    include Comparable

    __rust_call__('nat_rust_openssl_native_class')

    def initialize(value, base = nil)
      unless value.is_a?(BN)
        if value.is_a?(Integer)
          raise ArgumentError, 'wrong number of arguments (given 2, expected 1)' unless base.nil?

          value = value.to_s
        elsif value.is_a?(String)
          value = Integer(value, base).to_s unless base.nil?
        else
          raise ArgumentError, 'wrong number of arguments (given 2, expected 1)' unless base.nil?

          raise TypeError, 'Cannot convert into OpenSSL::BN'
        end
      end
      __rust_call__('nat_rust_openssl_bn_initialize', value)
    end

    def <=>(other)
      other = self.class.new(other) unless other.is_a?(self.class)
      __rust_call__('nat_rust_openssl_bn_cmp', other)
    end

    def to_i = Integer(__rust_call__('nat_rust_openssl_bn_to_s'))

    alias to_int to_i
  end

  module Random
    def self.random_bytes(length)
      __rust_call__('nat_rust_openssl_random_bytes', length)
    end
  end

  class Cipher
    class CipherError < OpenSSLError
    end

    __rust_call__('nat_rust_openssl_native_class')

    def self.ciphers = __rust_call__('nat_rust_openssl_cipher_names')

    def initialize(name)
      __rust_call__('nat_rust_openssl_cipher_initialize', name)
    end

    def block_size = __rust_call__('nat_rust_openssl_cipher_block_size')
    def decrypt = __rust_call__('nat_rust_openssl_cipher_mode', false)
    def encrypt = __rust_call__('nat_rust_openssl_cipher_mode', true)
    def final = __rust_call__('nat_rust_openssl_cipher_final')
    def iv_len = __rust_call__('nat_rust_openssl_cipher_lengths')[1]
    def key_len = __rust_call__('nat_rust_openssl_cipher_lengths')[0]
    def update(data) = __rust_call__('nat_rust_openssl_cipher_update', data)

    def iv=(iv)
      __rust_call__('nat_rust_openssl_cipher_set_secret', iv, false)
    end

    def key=(key)
      __rust_call__('nat_rust_openssl_cipher_set_secret', key, true)
    end

    def random_iv
      self.iv = Random.random_bytes(iv_len)
    end

    def random_key
      self.key = Random.random_bytes(key_len)
    end
  end

  class Digest
    include ::Digest::Instance
    attr_reader :name

    __rust_call__('nat_rust_openssl_native_class')

    def initialize(name, data = nil)
      name = name.name if name.is_a?(OpenSSL::Digest)
      @name = __rust_call__('nat_rust_openssl_digest_initialize', name).upcase
      update(data) unless data.nil?
    end

    def update(data) = __rust_call__('nat_rust_openssl_digest_update', data)
    alias << update

    def reset = __rust_call__('nat_rust_openssl_digest_reset', name)

    def digest(data = nil)
      return __rust_call__('nat_rust_openssl_digest_value') if data.nil?

      reset
      update(data)
      __rust_call__('nat_rust_openssl_digest_value').tap { reset }
    end

    def digest_length = __rust_call__('nat_rust_openssl_digest_lengths')[0]
    def block_length = __rust_call__('nat_rust_openssl_digest_lengths')[1]

    def self.digest(name, data)
      new(name).digest(data)
    end

    def self.base64digest(name, data)
      new(name).base64digest(data)
    end

    def self.hexdigest(name, data)
      new(name).hexdigest(data)
    end

    def base64digest(...)
      [digest(...)].pack('m0')
    end

    def hexdigest(...)
      digest(...).unpack1('H*')
    end

    def self.const_missing(name)
      normalized_name = new(name.to_s).name
      raise if name.to_s != normalized_name
      klass =
        Class.new(self) do
          define_method(:initialize) { |*args| super(normalized_name, *args) }
          define_singleton_method(:digest) { |*args| Digest.digest(normalized_name, *args) }
          define_singleton_method(:base64digest) { |*args| Digest.base64digest(normalized_name, *args) }
          define_singleton_method(:hexdigest) { |*args| Digest.hexdigest(normalized_name, *args) }
        end
      const_set(name, klass)
      klass
    rescue StandardError
      super
    end
  end

  class HMAC
    def self.digest(digest, key, data)
      __rust_call__('nat_rust_openssl_hmac', OpenSSL::Digest.new(digest).name, key, data)
    end

    def self.hexdigest(digest, key, data)
      digest(digest, key, data).unpack1('H*')
    end
  end

  module X509
    class CertificateError < OpenSSLError
    end
    class NameError < OpenSSLError
    end
    class StoreError < OpenSSLError
    end

    class Certificate
      __rust_call__('nat_rust_openssl_native_class')

      def initialize
        __rust_call__('nat_rust_openssl_certificate_initialize')
        self.serial = 0
      end

      def issuer = __rust_call__('nat_rust_openssl_certificate_name', Name.allocate, false)
      def subject = __rust_call__('nat_rust_openssl_certificate_name', Name.allocate, true)

      def issuer=(name)
        raise TypeError, "wrong argument type #{name.class} (expected OpenSSL/X509/NAME)" unless name.is_a?(Name)

        __rust_call__('nat_rust_openssl_certificate_set_name', name, false)
      end

      def subject=(name)
        raise TypeError, "wrong argument type #{name.class} (expected OpenSSL/X509/NAME)" unless name.is_a?(Name)

        __rust_call__('nat_rust_openssl_certificate_set_name', name, true)
      end

      def not_after = Time.at(__rust_call__('nat_rust_openssl_certificate_time', true), in: 0)
      def not_before = Time.at(__rust_call__('nat_rust_openssl_certificate_time', false), in: 0)

      def not_after=(time)
        time = Time.at(Integer(time)) unless time.is_a?(Time)
        __rust_call__('nat_rust_openssl_certificate_set_time', time.to_i, true)
      end

      def not_before=(time)
        time = Time.at(Integer(time)) unless time.is_a?(Time)
        __rust_call__('nat_rust_openssl_certificate_set_time', time.to_i, false)
      end

      def public_key = __rust_call__('nat_rust_openssl_certificate_public_key', PKey::RSA.allocate)

      def public_key=(key)
        raise TypeError, "wrong argument type #{key.class} (expected OpenSSL/EVP_PKEY)" unless key.is_a?(PKey::PKey)

        __rust_call__('nat_rust_openssl_certificate_set_public_key', key)
      end

      def serial = __rust_call__('nat_rust_openssl_certificate_serial', BN.allocate)

      def serial=(serial)
        serial = BN.new(serial) unless serial.is_a?(BN)
        __rust_call__('nat_rust_openssl_certificate_set_serial', serial)
      end

      def sign(key, digest)
        raise TypeError, "wrong argument type #{key.class} (expected OpenSSL/EVP_PKEY)" unless key.is_a?(PKey::PKey)
        raise ArgumentError, 'private key is needed' unless key.private?

        digest = OpenSSL::Digest.new(digest) unless digest.is_a?(OpenSSL::Digest)
        __rust_call__('nat_rust_openssl_certificate_sign', key, digest.name)
      end

      def version = __rust_call__('nat_rust_openssl_certificate_version')

      def version=(version)
        __rust_call__('nat_rust_openssl_certificate_set_version', version)
      end
    end

    class Name
      include Comparable

      OBJECT_TYPE_TEMPLATE =
        {
          'C' => ASN1::PRINTABLESTRING,
          'countryName' => ASN1::PRINTABLESTRING,
          'serialNumber' => ASN1::PRINTABLESTRING,
          'dnQualifier' => ASN1::PRINTABLESTRING,
          'DC' => ASN1::IA5STRING,
          'domainComponent' => ASN1::IA5STRING,
          'emailAddress' => ASN1::IA5STRING,
        }.tap { |hash| hash.default = ASN1::UTF8STRING }.freeze

      __constant__('COMPAT', 'int', 'XN_FLAG_COMPAT')
      __constant__('RFC2253', 'int', 'XN_FLAG_RFC2253')
      __constant__('ONELINE', 'int', 'XN_FLAG_ONELINE')
      __constant__('MULTILINE', 'int', 'XN_FLAG_MULTILINE')

      __rust_call__('nat_rust_openssl_native_class')

      def initialize(entries = nil, template = nil)
        __rust_call__('nat_rust_openssl_name_initialize')
        return if entries.nil?

        lookup = template.nil? ? OBJECT_TYPE_TEMPLATE : template.to_hash
        entries.to_ary.each do |entry|
          entry = entry.to_ary
          entry = [*entry, lookup[entry[0]]] if !template.nil? && entry.size == 2
          add_entry(*entry)
        end
      end

      def add_entry(oid, value, type = nil, loc: nil, set: nil)
        oid = oid.to_str
        type = type.nil? ? self.class::OBJECT_TYPE_TEMPLATE[oid] : type.to_int
        __rust_call__(
          'nat_rust_openssl_name_add_entry',
          oid,
          value.to_str,
          type,
          loc.nil? ? -1 : loc,
          set.nil? ? 0 : set,
        )
      end

      def to_a = __rust_call__('nat_rust_openssl_name_to_a')
      def to_s(format = nil) = __rust_call__('nat_rust_openssl_name_to_s', format)

      def <=>(other)
        return nil unless other.is_a?(self.class)

        __rust_call__('nat_rust_openssl_name_cmp', other)
      end

      class << self
        def parse_openssl(str, template = OBJECT_TYPE_TEMPLATE)
          ary =
            if str.start_with?('/')
              str.split('/')[1..]
            else
              str.split(/,\s*/)
            end
          ary = ary.map { |e| e.split('=') }
          raise TypeError, 'invalid OpenSSL::X509::Name input' unless ary.all? { |e| e.size == 2 }
          new(ary, template)
        end

        alias parse parse_openssl
      end
    end

    class Store
      __rust_call__('nat_rust_openssl_native_class')

      def initialize
        __rust_call__('nat_rust_openssl_store_initialize')
      end

      def add_cert(cert)
        raise TypeError, "wrong argument type #{cert.class} (expected OpenSSL/X509)" unless cert.is_a?(Certificate)

        __rust_call__('nat_rust_openssl_store_add_cert', cert)
      end

      def set_default_paths = __rust_call__('nat_rust_openssl_store_set_default_paths')

      def verify(cert, chain = nil)
        raise NotImplementedError, 'NATFIXME: Add support for certificate chain argument' unless chain.nil?
        raise TypeError, "wrong argument type #{cert.class} (expected OpenSSL/X509)" unless cert.is_a?(Certificate)

        verified, @error, @error_string = __rust_call__('nat_rust_openssl_store_verify', cert)
        verified
      end

      attr_reader :error, :error_string
    end
  end

  module SSL
    __constant__ 'SSL2_VERSION', 'int'
    __constant__ 'SSL3_VERSION', 'int'
    __constant__ 'TLS1_VERSION', 'int'
    __constant__ 'TLS1_1_VERSION', 'int'
    __constant__ 'TLS1_2_VERSION', 'int'
    __constant__ 'TLS1_3_VERSION', 'int'

    __constant__ 'OP_ALL', 'int', 'SSL_OP_ALL'
    __constant__ 'OP_ALLOW_CLIENT_RENEGOTIATION', 'int', 'SSL_OP_ALLOW_CLIENT_RENEGOTIATION'
    __constant__ 'OP_ALLOW_NO_DHE_KEX', 'int', 'SSL_OP_ALLOW_NO_DHE_KEX'
    __constant__ 'OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION', 'int', 'SSL_OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION'
    __constant__ 'OP_CIPHER_SERVER_PREFERENCE', 'int', 'SSL_OP_CIPHER_SERVER_PREFERENCE'
    __constant__ 'OP_CLEANSE_PLAINTEXT', 'int', 'SSL_OP_CLEANSE_PLAINTEXT'
    __constant__ 'OP_CRYPTOPRO_TLSEXT_BUG', 'int', 'SSL_OP_CRYPTOPRO_TLSEXT_BUG'
    __constant__ 'OP_DISABLE_TLSEXT_CA_NAMES', 'int', 'SSL_OP_DISABLE_TLSEXT_CA_NAMES'
    __constant__ 'OP_DONT_INSERT_EMPTY_FRAGMENTS', 'int', 'SSL_OP_DONT_INSERT_EMPTY_FRAGMENTS'
    __constant__ 'OP_ENABLE_KTLS', 'int', 'SSL_OP_ENABLE_KTLS'
    __constant__ 'OP_ENABLE_MIDDLEBOX_COMPAT', 'int', 'SSL_OP_ENABLE_MIDDLEBOX_COMPAT'
    __constant__ 'OP_IGNORE_UNEXPECTED_EOF', 'int', 'SSL_OP_IGNORE_UNEXPECTED_EOF'
    __constant__ 'OP_LEGACY_SERVER_CONNECT', 'int', 'SSL_OP_LEGACY_SERVER_CONNECT'
    __constant__ 'OP_NO_ANTI_REPLAY', 'int', 'SSL_OP_NO_ANTI_REPLAY'
    __constant__ 'OP_NO_COMPRESSION', 'int', 'SSL_OP_NO_COMPRESSION'
    __constant__ 'OP_NO_ENCRYPT_THEN_MAC', 'int', 'SSL_OP_NO_ENCRYPT_THEN_MAC'
    __constant__ 'OP_NO_RENEGOTIATION', 'int', 'SSL_OP_NO_RENEGOTIATION'
    __constant__ 'OP_NO_SESSION_RESUMPTION_ON_RENEGOTIATION', 'int', 'SSL_OP_NO_SESSION_RESUMPTION_ON_RENEGOTIATION'
    __constant__ 'OP_NO_SSLv3', 'int', 'SSL_OP_NO_SSLv3'
    __constant__ 'OP_NO_TICKET', 'int', 'SSL_OP_NO_TICKET'
    __constant__ 'OP_NO_TLSv1', 'int', 'SSL_OP_NO_TLSv1'
    __constant__ 'OP_NO_TLSv1_1', 'int', 'SSL_OP_NO_TLSv1_1'
    __constant__ 'OP_NO_TLSv1_2', 'int', 'SSL_OP_NO_TLSv1_2'
    __constant__ 'OP_NO_TLSv1_3', 'int', 'SSL_OP_NO_TLSv1_3'
    __constant__ 'OP_PRIORITIZE_CHACHA', 'int', 'SSL_OP_PRIORITIZE_CHACHA'
    __constant__ 'OP_SAFARI_ECDHE_ECDSA_BUG', 'int', 'SSL_OP_SAFARI_ECDHE_ECDSA_BUG'
    __constant__ 'OP_TLSEXT_PADDING', 'int', 'SSL_OP_TLSEXT_PADDING'
    __constant__ 'OP_TLS_ROLLBACK_BUG', 'int', 'SSL_OP_TLS_ROLLBACK_BUG'

    __constant__ 'VERIFY_NONE', 'int', 'SSL_VERIFY_NONE'
    __constant__ 'VERIFY_PEER', 'int', 'SSL_VERIFY_PEER'
    __constant__ 'VERIFY_FAIL_IF_NO_PEER_CERT', 'int', 'SSL_VERIFY_FAIL_IF_NO_PEER_CERT'
    __constant__ 'VERIFY_CLIENT_ONCE', 'int', 'SSL_VERIFY_CLIENT_ONCE'
    __constant__ 'VERIFY_POST_HANDSHAKE', 'int', 'SSL_VERIFY_POST_HANDSHAKE'

    class SSLError < OpenSSLError
    end

    class SSLContext
      __constant__ 'SESSION_CACHE_OFF', 'int', 'SSL_SESS_CACHE_OFF'
      __constant__ 'SESSION_CACHE_CLIENT', 'int', 'SSL_SESS_CACHE_CLIENT'
      __constant__ 'SESSION_CACHE_SERVER', 'int', 'SSL_SESS_CACHE_SERVER'
      __constant__ 'SESSION_CACHE_BOTH', 'int', 'SSL_SESS_CACHE_BOTH'
      __constant__ 'SESSION_CACHE_NO_AUTO_CLEAR', 'int', 'SSL_SESS_CACHE_NO_AUTO_CLEAR'
      __constant__ 'SESSION_CACHE_NO_INTERNAL_LOOKUP', 'int', 'SSL_SESS_CACHE_NO_INTERNAL_LOOKUP'
      __constant__ 'SESSION_CACHE_NO_INTERNAL_STORE', 'int', 'SSL_SESS_CACHE_NO_INTERNAL_STORE'
      __constant__ 'SESSION_CACHE_NO_INTERNAL', 'int', 'SSL_SESS_CACHE_NO_INTERNAL'

      DEFAULT_CERT_STORE = OpenSSL::X509::Store.new
      DEFAULT_CERT_STORE.set_default_paths

      DEFAULT_PARAMS = {
        verify_mode: OpenSSL::SSL::VERIFY_PEER,
        verify_hostname: true,
        options:
          (OpenSSL::SSL::OP_ALL & ~OpenSSL::SSL::OP_DONT_INSERT_EMPTY_FRAGMENTS) | OpenSSL::SSL::OP_NO_COMPRESSION,
      }.freeze

      __rust_call__('nat_rust_openssl_native_class')

      # MRI creates the SSL_CTX at allocation, so an allocated but
      # uninitialized context is usable.
      def self.allocate
        context = super
        __rust_call__('nat_rust_openssl_context_initialize', context)
        context.instance_variable_set(:@verify_hostname, false)
        context.instance_variable_set(:@verify_mode, 0)
        context
      end

      def initialize
        __rust_call__('nat_rust_openssl_context_initialize', self)
        @verify_hostname = false if @verify_hostname.nil?
        @verify_mode = 0 if @verify_mode.nil?
      end

      def max_version=(version)
        raise FrozenError, "can't modify frozen object: #{self}" if frozen?

        number = version
        if version.is_a?(String) || version.is_a?(Symbol)
          name = :"#{version}_VERSION"
          raise ArgumentError, "unrecognized version \"#{version}\"" unless OpenSSL::SSL.const_defined?(name)

          number = OpenSSL::SSL.const_get(name)
        end
        __rust_call__('nat_rust_openssl_context_set_version', number, true)
        version
      end

      def min_version=(version)
        raise FrozenError, "can't modify frozen object: #{self}" if frozen?

        number = version
        if version.is_a?(String) || version.is_a?(Symbol)
          name = :"#{version}_VERSION"
          raise ArgumentError, "unrecognized version \"#{version}\"" unless OpenSSL::SSL.const_defined?(name)

          number = OpenSSL::SSL.const_get(name)
        end
        __rust_call__('nat_rust_openssl_context_set_version', number, false)
        version
      end

      def options = __rust_call__('nat_rust_openssl_context_options')

      def options=(options)
        if options.nil?
          __rust_call__('nat_rust_openssl_context_set_options', nil, nil)
        else
          unless options.is_a?(Integer) || options.respond_to?(:to_int)
            raise TypeError, "no implicit conversion of #{options.class} into Integer"
          end

          options = options.to_int
          __rust_call__('nat_rust_openssl_context_set_options', options >> 32, options & 0xffffffff)
        end
        options
      end

      def security_level = __rust_call__('nat_rust_openssl_context_security_level')

      def security_level=(level)
        level = level.to_int
        raise FrozenError, "can't modify frozen object: #{self}" if frozen?

        __rust_call__('nat_rust_openssl_context_set_security_level', level)
        level
      end

      def session_cache_mode = __rust_call__('nat_rust_openssl_context_session_cache_mode')

      def session_cache_mode=(mode)
        raise FrozenError, "can't modify frozen object: #{self}" if frozen?

        __rust_call__('nat_rust_openssl_context_set_session_cache_mode', mode)
        mode
      end

      def setup
        return nil if frozen?

        store = @cert_store
        unless store.nil? || store.is_a?(OpenSSL::X509::Store)
          raise TypeError, "wrong argument type #{store.class} (expected OpenSSL/X509/STORE)"
        end

        Object.instance_method(:freeze).bind_call(self)
        __rust_call__('nat_rust_openssl_context_setup', @verify_mode, store)
        true
      end

      attr_accessor :cert_store, :session_new_cb, :verify_hostname, :verify_mode

      alias freeze setup

      def set_params(params = {})
        params = DEFAULT_PARAMS.merge(params)
        self.cert_store ||= DEFAULT_CERT_STORE
        self.options |= params.delete(:options)
        params.each { |key, value| send("#{key}=", value) }
      end
    end

    class SSLSocket
      attr_reader :context, :hostname, :io

      __rust_call__('nat_rust_openssl_native_class')

      def initialize(io, context = nil)
        raise TypeError, "wrong argument type #{io.class} (expected File)" unless io.is_a?(IO)

        if context.nil?
          context = SSLContext.new
        elsif !context.is_a?(SSLContext)
          raise TypeError, "wrong argument type #{context.class} (expected OpenSSL/SSL/CTX)"
        end
        context.setup
        __rust_call__('nat_rust_openssl_socket_initialize', context)
        @context = context
        @io = io
      end

      def close = __rust_call__('nat_rust_openssl_socket_close')

      def connect
        hostname = @context.verify_hostname && !@hostname.nil? ? @hostname.to_str : nil
        @io.nonblock = false if @io.respond_to?(:nonblock=)
        __rust_call__('nat_rust_openssl_socket_connect', @io.fileno, hostname)
      end

      def hostname=(hostname)
        @hostname = __rust_call__('nat_rust_openssl_socket_set_hostname', hostname)
      end

      def read(length = nil, buffer = nil)
        data = __rust_call__('nat_rust_openssl_socket_read', length)
        return data if buffer.nil?

        buffer = buffer.to_str
        encoding = buffer.encoding
        buffer.replace(data).force_encoding(encoding)
      end

      def write(data) = __rust_call__('nat_rust_openssl_socket_write', data.to_s)
    end
  end

  module KDF
    class KDFError < OpenSSLError
    end

    def self.pbkdf2_hmac(pass, salt:, iterations:, length:, hash:)
      hash = OpenSSL::Digest.new(hash) unless hash.is_a?(OpenSSL::Digest)
      __rust_call__('nat_rust_openssl_pbkdf2_hmac', pass, salt, iterations, length, hash.name)
    end

    def self.scrypt(pass, **options)
      required = %i[salt N r p length]
      missing = required - options.keys
      unless missing.empty?
        raise ArgumentError, "missing keyword#{missing.size > 1 ? 's' : ''}: #{missing.map(&:inspect).join(', ')}"
      end
      unknown = options.keys - required
      unless unknown.empty?
        raise ArgumentError, "unknown keyword#{unknown.size > 1 ? 's' : ''}: #{unknown.map(&:inspect).join(', ')}"
      end

      __rust_call__(
        'nat_rust_openssl_scrypt',
        pass,
        options[:salt],
        options[:N],
        options[:r],
        options[:p],
        options[:length],
      )
    end
  end

  module PKey
    class PKeyError < OpenSSLError
    end
    class RSAError < PKeyError
    end

    class PKey
      __rust_call__('nat_rust_openssl_native_class')
    end

    class RSA < PKey
      def initialize(key)
        if key.is_a?(String)
          if key.include?('PUBLIC KEY')
            __rust_call__('nat_rust_openssl_rsa_from_pem', key)
          elsif key.include?('PRIVATE KEY')
            raise NotImplementedError, 'TODO: RSA private key constructor from string'
          else
            raise ArgumentError, 'Invalid key type'
          end
        else
          raise TypeError, "no implicit conversion of #{key.class} into Integer" unless key.is_a?(Integer)

          __rust_call__('nat_rust_openssl_rsa_generate', key)
        end
      end

      def export = __rust_call__('nat_rust_openssl_pkey_pem', private?)
      def private? = __rust_call__('nat_rust_openssl_pkey_private')
      def public_key = self.class.new(__rust_call__('nat_rust_openssl_pkey_pem', false))

      alias to_pem export
      alias to_s export

      def public?
        true
      end
    end
  end
end
