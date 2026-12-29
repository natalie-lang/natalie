require_relative '../spec_helper'

require 'socket'
require_relative '../../spec/library/socket/fixtures/classes'

describe 'Addrinfo' do
  describe '.new' do
    it 'round-trips an empty packed address' do
      address = Addrinfo.new(''.b)
      address.afamily.should == Socket::AF_UNSPEC
      address.pfamily.should == Socket::PF_UNSPEC
      address.inspect.should == '#<Addrinfo: empty-sockaddr>'
      address.to_sockaddr.should == ''.b
      address.to_sockaddr.encoding.should == Encoding::BINARY
    end

    it 'works with packed sockaddr strings' do
      addrinfo = Addrinfo.new(Socket.pack_sockaddr_in(80, '127.0.0.1'))
      addrinfo.afamily.should == Socket::AF_INET

      addrinfo = Addrinfo.new(Socket.pack_sockaddr_in('smtp', '2001:DB8::1'))
      addrinfo.afamily.should == Socket::AF_INET6

      addrinfo = Addrinfo.new(Socket.pack_sockaddr_un('socket'))
      addrinfo.afamily.should == Socket::AF_UNIX
    end

    # This test uses a binary dump of struct sockaddr, which may differ between platforms.
    platform_is :linux do
      it 'works with the result of BasicSocket#getsockname (which is often smaller than sizeof(struct sockaddr))' do
        addrinfo = Addrinfo.new("\x01\x00/tmp/sock\x00".b)
        addrinfo.afamily.should == Socket::AF_UNIX
      end
    end
  end
end

describe 'Socket::Option#unpack' do
  it 'unpacks the raw option bytes using the given template' do
    option = Socket::Option.new(Socket::AF_INET, Socket::SOL_SOCKET, Socket::SO_TYPE, "\x01\x02".b)
    option.unpack('C').should == [1]
    option.unpack('C*').should == [1, 2]
  end
end

describe 'BasicSocket' do
  describe 'BasicSocket#send' do
    before :each do
      @client = Socket.new(:INET, :DGRAM)
      @server = Socket.new(:INET, :DGRAM)

      @server.bind(Socket.sockaddr_in(0, '127.0.0.1'))
    end

    after :each do
      @client.close
      @server.close
    end

    it 'Using explicit nil argument as dest_sockaddr' do
      -> { @client.send('hello', 0, nil) }.should raise_error(SystemCallError, /Destination address required/)
    end

    it 'tries to dest_sockaddr into String using #to_str' do
      -> { @client.send('hello', 0, Object.new) }.should raise_error(
                   TypeError,
                   'no implicit conversion of Object into String',
                 )

      dest_sockaddr = mock('dest_sockaddr')
      dest_sockaddr.should_receive(:to_str).and_return(@server.getsockname.to_s)
      @client.send('hello', 0, dest_sockaddr).should == 5
    end

    it 'does not support an empty string as dest_sockaddr' do
      -> { @client.send('hello', 0, '') }.should raise_error(Errno::EINVAL)
    end
  end

  describe 'BasicSocket#recv_nonblock' do
    it 'allocates a fresh buffer when nil is passed as the third argument' do
      server = TCPServer.new('127.0.0.1', 0)
      port = server.addr[1]
      thread =
        Thread.new do
          client = server.accept
          client.write('data')
          client.close
        end
      socket = TCPSocket.new('127.0.0.1', port)
      IO.select([socket], nil, nil, 2)

      result = socket.recv_nonblock(5, 0, nil)
      result.should == 'data'
      result.encoding.should == Encoding::BINARY

      socket.close
      thread.join
      server.close
    end
  end
end

describe 'TCPSocket' do
  describe 'TCPSocket.new' do
    it 'iterates through resolved addresses until one connects' do
      # On hosts where "localhost" resolves to both ::1 and 127.0.0.1, we
      # must try each address in turn rather than failing on the first one
      # whose family does not match the server's bind address.
      server = TCPServer.new('127.0.0.1', 0)
      port = server.addr[1]
      thread =
        Thread.new do
          client = server.accept
          client.write('OK')
          client.close
        end
      socket = TCPSocket.new('localhost', port)
      socket.read.should == 'OK'
      socket.close
      thread.join
      server.close
    end
  end
end

describe 'TCPServer#wait_readable' do
  it 'signals a connection to a local interface on a wildcard listener' do
    host = ENV.fetch('NAT_TCP_TEST_ADDRESS', '127.0.0.1')
    TCPServer.open('0.0.0.0', 0) do |server|
      server.wait_readable(0).should == nil
      TCPSocket.open(host, server.local_address.ip_port) do |client|
        server.wait_readable(2).should == server
        peer = server.accept
        begin
          client.write('request')
          peer.wait_readable(2).should == peer
          peer.read(7).should == 'request'
        ensure
          peer.close
        end
      end
    end
  end
end

describe 'Socket.tcp_server_sockets' do
  it 'binds its listeners to the same ephemeral port and closes them after yielding' do
    listeners = nil
    result =
      Socket.tcp_server_sockets(0) do |sockets|
        listeners = sockets
        sockets.map { |socket| socket.local_address.ip_port }.uniq.size.should == 1
        sockets.each do |socket|
          address = socket.local_address
          host = address.ipv6? ? '::1' : '127.0.0.1'
          TCPSocket.open(host, address.ip_port) do
            socket.wait_readable(2).should == socket
            client, = socket.accept
            client.close
          end
        end
        :done
      end
    result.should == :done
    listeners.all?(&:closed?).should == true
  end
end

describe 'Socket' do
  before { @socket = Socket.new(Socket::AF_INET, Socket::SOCK_STREAM) }

  it 'starts in sync mode so TLS wrappers flush writes immediately' do
    @socket.sync.should == true
    @socket.sync = false
    @socket.sync.should == false
  ensure
    @socket.close
  end

  it 'connects to a TCP port and can read/write' do
    @socket.connect(Socket.pack_sockaddr_in(80, '71m.us'))
    @socket.write("GET / HTTP/1.0\r\nHost: 71m.us\r\n\r\n")
    @socket.read.should =~ /this page left intentionally blank/
  end

  it 'accepts connections from multiple threads without error' do
    server = TCPServer.new(0)
    port = server.addr[1]
    threads =
      (1..2).map do |i|
        Thread.new do
          conn = server.accept
          conn.gets.should == "GET / HTTP/1.1\r\n"
          line = conn.gets until line == "\r\n"
          conn.write "HTTP/1.1 200\r\n"
          conn.write "\r\n"
          conn.write "hello from thread #{i}\r\n"
          conn.close
        end
      end

    responses = []
    2.times do
      client = TCPSocket.new('127.0.0.1', port)
      client.write "GET / HTTP/1.1\r\n" \
                     "Host: localhost:#{port}\r\n" \
                     "User-Agent: ruby\r\n" \
                     "\r\n"
      responses << client.read
      client.close
    end

    threads.each(&:join)

    responses.sort.should ==
      ["HTTP/1.1 200\r\n\r\nhello from thread 1\r\n", "HTTP/1.1 200\r\n\r\nhello from thread 2\r\n"]
  end

  it 'does not truncate large writes to the socket' do
    server = TCPServer.new(0)
    port = server.addr[1]

    t =
      Thread.new do
        conn = server.accept
        conn.write('a' * 10_000_000).should == 10_000_000
        conn.close
      end

    client = TCPSocket.new('127.0.0.1', port)
    client.read.size.should == 10_000_000

    t.join
  end

  describe 'Socket.unpack_sockaddr_un' do
    before :each do
      @path = SocketSpecs.socket_path
      @server = UNIXServer.new(@path)
    end

    after :each do
      @server.close if @server
      rm_r @path
    end

    it 'can unpack the result of BasicSocket#getsockname (which is often smaller than sizeof(struct sockaddr_un))' do
      packed = @server.getsockname
      Socket.unpack_sockaddr_un(packed).should == @path
    end
  end
end

platform_is :linux do
  describe 'Abstract UNIX sockets' do
    it 'packs the name without padding and preserves embedded NULs' do
      name = "\0abc\0def".b
      packed = Socket.pack_sockaddr_un(name)
      packed.should == [Socket::AF_UNIX].pack('S') + name
      Socket.unpack_sockaddr_un(packed).should == name
      Addrinfo.unix(name).unix_path.should == name
    end

    it 'uses the full path buffer without reserving a terminator' do
      name = "\0" + 'x' * 107
      Socket.unpack_sockaddr_un(Socket.pack_sockaddr_un(name)).should == name
      -> { Socket.pack_sockaddr_un(name + 'x') }.should raise_error(ArgumentError)
    end

    it 'connects to a named abstract socket' do
      name = "\0natalie-#{Process.pid}\0server"
      server = UNIXServer.new(name)
      client = UNIXSocket.new(name)
      peer = server.accept
      server.path.should == name
      client.peeraddr.last.should == name
      client.write('hello')
      peer.recvfrom(5).first.should == 'hello'
    ensure
      peer&.close
      client&.close
      server&.close
    end
  end
end

describe 'UNIXServer' do
  before :each do
    @path = SocketSpecs.socket_path
    @server = UNIXServer.new(@path)
  end

  after :each do
    @server.close if @server
    rm_r @path
  end

  describe '#inspect' do
    it 'includes the path' do
      @server.inspect.should.include?(@path)
    end
  end
end

describe 'Socket::BasicSocket#getsockname' do
  before :each do
    @path = SocketSpecs.socket_path
    @server = UNIXServer.new(@path)
  end

  after :each do
    @server.close if @server
    rm_r @path
  end

  it 'returns the sockaddr associated with the socket' do
    sockaddr = Socket.unpack_sockaddr_un(@server.getsockname)
    sockaddr.should == @path
  end
end
