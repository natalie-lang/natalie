require_relative '../spec_helper'
require 'openssl'
require 'socket'
require 'timeout'

describe 'OpenSSL TLS' do
  it 'verifies a peer certificate and transfers data between threads' do
    key = OpenSSL::PKey::RSA.generate(2048)
    certificate = OpenSSL::X509::Certificate.new
    certificate.version = 2
    certificate.serial = 1
    certificate.subject = certificate.issuer = OpenSSL::X509::Name.parse('/CN=localhost')
    certificate.public_key = key.public_key
    certificate.not_before = Time.now - 60
    certificate.not_after = Time.now + 60
    certificate.sign(key, 'SHA256')

    server_context = OpenSSL::SSL::SSLContext.new
    server_context.cert = certificate
    server_context.key = key

    store = OpenSSL::X509::Store.new
    store.add_cert(certificate)
    client_context = OpenSSL::SSL::SSLContext.new
    client_context.cert_store = store
    client_context.verify_mode = OpenSSL::SSL::VERIFY_PEER
    client_context.verify_hostname = true

    server_io, client_io = Socket.pair(:UNIX, :STREAM)
    server = OpenSSL::SSL::SSLSocket.new(server_io, server_context)
    client = OpenSSL::SSL::SSLSocket.new(client_io, client_context)
    client.hostname = 'localhost'

    server_thread = nil
    Timeout.timeout(15) do
      server_thread =
        Thread.new do
          server.accept
          server.syswrite(server.sysread(4))
        end
      client.connect
      client.syswrite(+'ping')
      client.sysread(4).should == 'ping'
      server_thread.value.should == 4
    end
  ensure
    server_thread&.kill
    client_io&.close
    server_io&.close
  end
end
